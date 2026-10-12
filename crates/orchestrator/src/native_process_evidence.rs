//! Native process observations are retained evidence, never launch/replay authority.
//! PTY output and commands typed into a shell are deliberately not reconstructed.
use crate::{
    execution::CoreSession,
    service::CoordinatorService,
    working_copy::{self, WorkingCopyBinding},
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, NewEvent, ProjectionGuard,
    ProjectionUpdate, Store,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

#[path = "native_process_evidence_access.rs"]
pub(crate) mod access;

const FORMAT: u32 = 1;
const EVENT_KIND: &str = "nativeProcessEvidence";
pub const MAX_OBSERVATIONS: usize = 5;
const MAX_DESCRIPTOR_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeProcessKind {
    PtyShell,
    NamedTask,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeTaskDefinition {
    pub task_id: String,
    pub version: String,
}
/// Constructed by trusted native launch code, not accepted from renderer IPC.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareNativeProcess {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub original_project_revision: u64,
    pub binding: WorkingCopyBinding,
    pub kind: NativeProcessKind,
    pub canonical_cwd: String,
    pub program: String,
    pub args: Vec<String>,
    pub definition: Option<NativeTaskDefinition>,
    pub native_service_session_id: Option<Uuid>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessIntent {
    pub format: u32,
    /// Sanitized descriptor. No environment or original credential bytes retained.
    pub descriptor: PrepareNativeProcess,
    pub process_run_id: Uuid,
    pub project_lifecycle_generation: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub prepared_at_ms: u64,
    /// Digest of original descriptor bytes, distinct from the sanitized display.
    pub original_descriptor_digest: String,
    pub retained_descriptor_digest: String,
    pub descriptor_redacted: bool,
    pub redaction_version: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum NativeProcessSource {
    NativeLauncher,
    NativeWaitid,
    PackagedTaskHost,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum NativeProcessData {
    LaunchIssued,
    SpawnObserved {
        started_at_ms: u64,
    },
    LaunchNotStarted {
        detail: String,
    },
    SpawnFailed {
        detail: String,
    },
    LeaderExited {
        started_at_ms: u64,
        ended_at_ms: u64,
        duration_ms: u64,
        exit_code: Option<u32>,
        signal: Option<String>,
    },
    ObservationUnknown {
        detail: String,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppendNativeProcessObservation {
    pub event_id: Uuid,
    pub project_id: Uuid,
    pub process_run_id: Uuid,
    pub expected_revision: u64,
    pub observed_at_ms: u64,
    pub data: NativeProcessData,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessObservation {
    pub event_id: Uuid,
    pub sequence: u64,
    pub source: NativeProcessSource,
    pub observed_at_ms: u64,
    pub recorded_at_ms: u64,
    pub data: NativeProcessData,
    pub detail_redacted: bool,
    pub output_coverage: String,
    pub descendant_settlement: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessReceipt {
    pub project_id: Uuid,
    pub process_run_id: Uuid,
    pub command_id: Uuid,
    pub event_id: Option<Uuid>,
    pub revision: u64,
    pub project_sequence: u64,
    pub request_digest: String,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunHead {
    intent: NativeProcessIntent,
    receipt: NativeProcessReceipt,
    observations: Vec<NativeProcessObservation>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeProcessHistory {
    pub intent: NativeProcessIntent,
    pub receipt: NativeProcessReceipt,
    pub observations: Vec<NativeProcessObservation>,
    pub live_core_matches: bool,
    /// True after reopen without terminal observation. Never synthesizes an exit.
    pub observation_pending: bool,
    pub phase: String,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NativeProcessBatch {
    pub format: u32,
    pub receipt: NativeProcessReceipt,
    pub intent: Option<NativeProcessIntent>,
    pub observation: Option<NativeProcessObservation>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeProcessPage {
    pub batches: Vec<NativeProcessBatch>,
    pub next_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub has_more: bool,
    pub execution_available: bool,
}

impl CoordinatorService {
    /// Persist intent before obtaining any launch permission. An exact duplicate
    /// is historical acknowledgment only; callers must never launch on duplicate.
    pub fn prepare_native_process(
        &self,
        session: &CoreSession,
        request: &PrepareNativeProcess,
    ) -> Result<NativeProcessBatch> {
        validate_prepare(request)?;
        let digest = digest(request)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, request.project_id)?;
        if let Some(mut batch) = existing(&self.store, request.project_id, request.request_id)? {
            if batch.intent.is_none() || batch.receipt.request_digest != digest {
                return Err(invalid("Process request already names different input."));
            }
            batch.receipt.duplicate = true;
            return Ok(batch);
        }
        self.validate_native_process_launch(session, request)?;
        let project_sequence = index_revision(&self.store, request.project_id)? + 1;
        let process_run_id = Uuid::new_v4();
        let raw = serde_json::to_value(request).map_err(persist)?;
        let retained = codeswitch_storage::redact_value(&raw);
        let intent = NativeProcessIntent {
            format: FORMAT,
            descriptor: serde_json::from_value(retained.clone()).map_err(persist)?,
            process_run_id,
            project_lifecycle_generation: lifecycle.generation,
            core_instance: session.instance(),
            core_generation: session.generation(),
            prepared_at_ms: timestamp_ms()?,
            original_descriptor_digest: digest.clone(),
            retained_descriptor_digest: digest_value(&retained)?,
            descriptor_redacted: raw != retained,
            redaction_version: 1,
        };
        let receipt = NativeProcessReceipt {
            project_id: request.project_id,
            process_run_id,
            command_id: request.request_id,
            event_id: None,
            revision: 1,
            project_sequence,
            request_digest: digest,
            duplicate: false,
            execution_available: false,
        };
        let batch = NativeProcessBatch {
            format: FORMAT,
            receipt: receipt.clone(),
            intent: Some(intent.clone()),
            observation: None,
        };
        let head = RunHead {
            intent,
            receipt,
            observations: vec![],
        };
        commit(
            &self.store,
            &gate,
            &batch,
            &head,
            &[
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: core,
                },
                lifecycle.projection_guard,
                ProjectionGuard {
                    key: crate::service::PROJECTION_KEY.into(),
                    expected_revision: request.original_project_revision,
                },
            ],
        )?;
        Ok(batch)
    }

    /// The entrypoint fixes the source; no renderer-provided source is accepted.
    pub fn append_native_launcher_observation(
        &self,
        session: &CoreSession,
        request: &AppendNativeProcessObservation,
    ) -> Result<NativeProcessReceipt> {
        if matches!(request.data, NativeProcessData::LeaderExited { .. }) {
            return Err(invalid("Leader exit requires a native wait observation."));
        }
        self.append_native_process_observation(
            session,
            request,
            NativeProcessSource::NativeLauncher,
            None,
        )
    }
    /// Called only after native waitid reports the original leader's exit.
    pub fn append_native_waitid_observation(
        &self,
        session: &CoreSession,
        request: &AppendNativeProcessObservation,
    ) -> Result<NativeProcessReceipt> {
        if !matches!(request.data, NativeProcessData::LeaderExited { .. }) {
            return Err(invalid(
                "Native wait evidence requires an observed leader exit.",
            ));
        }
        self.append_native_process_observation(
            session,
            request,
            NativeProcessSource::NativeWaitid,
            None,
        )
    }
    /// Only the native owner of a packaged service supplies this identity. Neither
    /// renderer fields nor task stdout can choose the provenance source.
    pub fn append_packaged_task_observation(
        &self,
        session: &CoreSession,
        service_id: Uuid,
        binding: &WorkingCopyBinding,
        request: &AppendNativeProcessObservation,
    ) -> Result<NativeProcessReceipt> {
        if matches!(request.data, NativeProcessData::LaunchIssued) {
            return Err(invalid("Task host cannot authorize a launch."));
        }
        self.append_native_process_observation(
            session,
            request,
            NativeProcessSource::PackagedTaskHost,
            Some((service_id, binding)),
        )
    }
    fn append_native_process_observation(
        &self,
        session: &CoreSession,
        request: &AppendNativeProcessObservation,
        source: NativeProcessSource,
        host_owner: Option<(Uuid, &WorkingCopyBinding)>,
    ) -> Result<NativeProcessReceipt> {
        validate_observation(request)?;
        let request_digest = digest(&(request, &source))?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        let lifecycle =
            crate::project_lifecycle::active_project_fence(&self.store, request.project_id)?;
        if let Some((service_id, binding)) = host_owner {
            let head = load_run(&self.store, request.project_id, request.process_run_id)?;
            if source != NativeProcessSource::PackagedTaskHost
                || head.intent.descriptor.kind != NativeProcessKind::NamedTask
                || head.intent.descriptor.native_service_session_id != Some(service_id)
                || head.intent.descriptor.binding != *binding
            {
                return Err(invalid(
                    "Task observation belongs to another native service or working copy.",
                ));
            }
        }
        if let Some(mut batch) = existing(&self.store, request.project_id, request.event_id)? {
            if batch.receipt.process_run_id != request.process_run_id
                || batch.receipt.request_digest != request_digest
                || batch.observation.is_none()
            {
                return Err(invalid("Process event already names different input."));
            }
            batch.receipt.duplicate = true;
            return Ok(batch.receipt);
        }
        let mut head = load_run(&self.store, request.project_id, request.process_run_id)?;
        if source == NativeProcessSource::NativeWaitid
            && head.intent.descriptor.kind != NativeProcessKind::PtyShell
        {
            return Err(invalid(
                "Task-host results are not native waitid observations.",
            ));
        }
        if head.intent.project_lifecycle_generation != lifecycle.generation {
            return Err(invalid("The original process project lifecycle changed."));
        }
        if head.intent.core_instance != session.instance()
            || head.intent.core_generation != session.generation()
        {
            return Err(invalid(
                "A reopened process receipt cannot accept a new live observation.",
            ));
        }
        if head.receipt.revision != request.expected_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: head.receipt.revision,
            });
        }
        if head.observations.len() >= MAX_OBSERVATIONS {
            return Err(invalid(
                "Process observation bound reached; retain uncertainty without replay.",
            ));
        }
        transition(&head, &request.data)?;
        let mut guards = vec![
            ProjectionGuard {
                key: crate::execution::KEY.into(),
                expected_revision: core,
            },
            lifecycle.projection_guard,
        ];
        if matches!(request.data, NativeProcessData::LaunchIssued) {
            // The descriptor may be redacted. Only identity/cwd authority is
            // revalidated here; it is never used to reconstruct command bytes.
            let descriptor = &head.intent.descriptor;
            let catalog = self.project_catalog(session)?;
            if catalog.selected_project_id != Some(request.project_id)
                || catalog.project_revision != descriptor.original_project_revision
            {
                return Err(invalid("Selected project changed before process launch."));
            }
            self.verify_working_copy(session, &descriptor.binding)?;
            guards.push(ProjectionGuard {
                key: crate::service::PROJECTION_KEY.into(),
                expected_revision: descriptor.original_project_revision,
            });
        }
        let raw = serde_json::to_value(&request.data).map_err(persist)?;
        let retained = codeswitch_storage::redact_value(&raw);
        let observation = NativeProcessObservation {
            event_id: request.event_id,
            sequence: head.observations.len() as u64 + 1,
            source,
            observed_at_ms: request.observed_at_ms,
            recorded_at_ms: timestamp_ms()?,
            data: serde_json::from_value(retained.clone()).map_err(persist)?,
            detail_redacted: raw != retained,
            output_coverage: "omitted".into(),
            descendant_settlement: "unverified".into(),
        };
        let receipt = NativeProcessReceipt {
            project_id: request.project_id,
            process_run_id: request.process_run_id,
            command_id: request.event_id,
            event_id: Some(request.event_id),
            revision: request.expected_revision + 1,
            project_sequence: index_revision(&self.store, request.project_id)? + 1,
            request_digest,
            duplicate: false,
            execution_available: false,
        };
        let batch = NativeProcessBatch {
            format: FORMAT,
            receipt: receipt.clone(),
            intent: None,
            observation: Some(observation.clone()),
        };
        head.receipt = receipt.clone();
        head.observations.push(observation);
        commit(&self.store, &gate, &batch, &head, &guards)?;
        drop(gate);
        if matches!(
            &request.data,
            NativeProcessData::LeaderExited { .. }
                | NativeProcessData::LaunchNotStarted { .. }
                | NativeProcessData::SpawnFailed { .. }
        ) {
            let pin = crate::learning::LearningNativePin::Process {
                reference: crate::native_process_evidence_query::NativeProcessEvidenceRef {
                    project_id: receipt.project_id,
                    process_run_id: receipt.process_run_id,
                    command_id: receipt.command_id,
                    project_sequence: receipt.project_sequence,
                    revision: receipt.revision,
                    event_id: receipt.event_id,
                    request_digest: receipt.request_digest.clone(),
                },
            };
            // Learning is a secondary, opt-in consumer of already authenticated
            // native evidence. Its failure never rewrites the process receipt.
            if self
                .enqueue_learning_review(session, receipt.project_id, &pin)
                .is_err()
            {
                tracing::warn!("Automatic review enqueue unavailable; original native process evidence retained");
            }
        }
        Ok(receipt)
    }
    fn validate_native_process_launch(
        &self,
        session: &CoreSession,
        request: &PrepareNativeProcess,
    ) -> Result<()> {
        let catalog = self.project_catalog(session)?;
        if catalog.selected_project_id != Some(request.project_id)
            || catalog.project_revision != request.original_project_revision
        {
            return Err(invalid(
                "Selected project changed before process preparation.",
            ));
        }
        let resolved = self.verify_working_copy(session, &request.binding)?;
        if resolved.to_str() != Some(request.canonical_cwd.as_str()) {
            return Err(invalid("Process cwd is not the bound working copy."));
        }
        Ok(())
    }
    /// Historical reads need authenticated project scope, not live filesystem
    /// availability. Reopening this result cannot recreate a process or writer.
    pub fn native_process_history(
        &self,
        session: &CoreSession,
        project: Uuid,
        run: Uuid,
    ) -> Result<NativeProcessHistory> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let access = access::read(self, session, project)?;
        let head = load_run(&self.store, project, run)?;
        access::revalidate(self, session, project, &access)?;
        Ok(history_from_head(session, head))
    }
    /// Observe an original request without reconstructing current launch input.
    /// The bool identifies the original live core/lifecycle only; it is not a grant.
    pub fn inspect_native_process_request(
        &self,
        session: &CoreSession,
        project: Uuid,
        request: Uuid,
    ) -> Result<Option<(NativeProcessHistory, bool)>> {
        if project.is_nil() || request.is_nil() {
            return Err(invalid("Original process request identity is required."));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let access = access::read(self, session, project)?;
        let Some(original) = existing(&self.store, project, request)? else {
            access::revalidate(self, session, project, &access)?;
            return Ok(None);
        };
        let intent = original
            .intent
            .ok_or_else(|| invalid("This request does not identify an original process intent."))?;
        if intent.descriptor.request_id != request || original.receipt.command_id != request {
            return Err(invalid(
                "Original process request identity is inconsistent.",
            ));
        }
        let head = load_run(&self.store, project, original.receipt.process_run_id)?;
        if head.intent.descriptor.request_id != request {
            return Err(invalid("Original process run identity is inconsistent."));
        }
        let live_owner_matches = head.intent.core_instance == session.instance()
            && head.intent.core_generation == session.generation()
            && head.intent.project_lifecycle_generation == access.generation();
        access::revalidate(self, session, project, &access)?;
        Ok(Some((history_from_head(session, head), live_owner_matches)))
    }
    pub fn native_process_evidence_page(
        &self,
        session: &CoreSession,
        project: Uuid,
        after: Option<u64>,
        through: Option<u64>,
        limit: usize,
    ) -> Result<NativeProcessPage> {
        if !(1..=16).contains(&limit) {
            return Err(invalid("Choose one to 16 process evidence batches."));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let access = access::read(self, session, project)?;
        index_revision(&self.store, project)?;
        let page = self
            .store
            .command_ids_page(&index_key(project), after, through, limit)
            .map_err(persist)?;
        let mut batches = vec![];
        let mut next_revision = after;
        for entry in page.entries {
            let original = self
                .store
                .load_command_evidence(&index_key(project), &entry.command_id)
                .map_err(persist)?
                .ok_or_else(|| invalid("Process receipt is unavailable."))?;
            let batch = decode_batch(&self.store, original, project)?;
            if batch.receipt.project_sequence != entry.revision
                || command_key(batch.receipt.command_id) != entry.command_id
            {
                return Err(invalid("Process receipt locator changed."));
            }
            next_revision = Some(entry.revision);
            batches.push(batch);
        }
        access::revalidate(self, session, project, &access)?;
        Ok(NativeProcessPage {
            batches,
            next_revision,
            through_revision: page.through_revision,
            has_more: page.has_more,
            execution_available: false,
        })
    }
}
fn history_from_head(session: &CoreSession, head: RunHead) -> NativeProcessHistory {
    let live_core_matches = head.intent.core_instance == session.instance()
        && head.intent.core_generation == session.generation();
    let observed_phase = phase(head.observations.last().map(|o| &o.data));
    let observation_pending = matches!(
        observed_phase,
        "prepared" | "launchIssued" | "spawnObserved"
    );
    NativeProcessHistory {
        intent: head.intent,
        receipt: head.receipt,
        observations: head.observations,
        live_core_matches,
        observation_pending,
        phase: if observation_pending && !live_core_matches {
            "unknown"
        } else {
            observed_phase
        }
        .into(),
        execution_available: false,
    }
}
fn commit(
    store: &Store,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    batch: &NativeProcessBatch,
    head: &RunHead,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let r = &batch.receipt;
    let mut inventory = CommitInventory::project(&r.project_id.to_string(), 1);
    inventory.companions.insert(
        run_key(r.process_run_id),
        InventoryAttribution::project(r.project_id.to_string()),
    );
    let mut updates = vec![ProjectionUpdate {
        key: run_key(r.process_run_id),
        expected_revision: r.revision - 1,
        value: serde_json::to_value(head).map_err(persist)?,
    }];
    if head.intent.descriptor.kind == NativeProcessKind::NamedTask {
        let binding = &head.intent.descriptor.binding;
        let key = task_blocker_key(binding)?;
        let previous = store.load_projection(&key).map_err(persist)?;
        let revision = if let Some(previous) = previous {
            authenticate_projection(store, &key, r.project_id, previous.revision)?;
            let blocker: TaskBlocker = serde_json::from_value(previous.value).map_err(persist)?;
            if blocker.binding != *binding
                || blocker.project_id != r.project_id
                || (r.revision == 1 && blocker.pending)
                || (r.revision > 1 && blocker.process_run_id != r.process_run_id)
            {
                return Err(invalid("A prior named task has unacknowledged or unknown process evidence. Inspect it before starting another task."));
            }
            previous.revision
        } else if r.revision == 1 {
            0
        } else {
            return Err(invalid("Task delivery fence is unavailable."));
        };
        let pending = !matches!(
            head.observations.last().map(|o| &o.data),
            Some(
                NativeProcessData::LeaderExited { .. }
                    | NativeProcessData::SpawnFailed { .. }
                    | NativeProcessData::LaunchNotStarted { .. }
            )
        );
        updates.push(ProjectionUpdate {
            key: key.clone(),
            expected_revision: revision,
            value: serde_json::to_value(TaskBlocker {
                project_id: r.project_id,
                binding: binding.clone(),
                process_run_id: r.process_run_id,
                pending,
            })
            .map_err(persist)?,
        });
        inventory
            .companions
            .insert(key, InventoryAttribution::project(r.project_id.to_string()));
    }
    store
        .commit_with_inventory_with_dispatch(
            gate,
            &index_key(r.project_id),
            r.project_sequence - 1,
            &command_key(r.command_id),
            &serde_json::to_value(r).map_err(persist)?,
            &[NewEvent::new(
                r.project_id.to_string(),
                EVENT_KIND,
                serde_json::to_value(batch).map_err(persist)?,
            )],
            &updates,
            guards,
            &inventory,
        )
        .map_err(persist)?;
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TaskBlocker {
    project_id: Uuid,
    binding: WorkingCopyBinding,
    process_run_id: Uuid,
    pending: bool,
}
fn task_blocker_key(binding: &WorkingCopyBinding) -> Result<String> {
    Ok(format!(
        "native-process.task-delivery.v1:{}",
        digest(binding)?
    ))
}
fn index_revision(store: &Store, project: Uuid) -> Result<u64> {
    let key = index_key(project);
    match store.load_projection(&key).map_err(persist)? {
        None => Ok(0),
        Some(p) => {
            authenticate_projection(store, &key, project, p.revision)?;
            let r: NativeProcessReceipt = serde_json::from_value(p.value).map_err(persist)?;
            validate_receipt(&r, project)?;
            if r.project_sequence != p.revision || p.revision >= i64::MAX as u64 {
                return Err(invalid("Process index changed or exhausted."));
            }
            Ok(p.revision)
        }
    }
}
fn load_run(store: &Store, project: Uuid, run: Uuid) -> Result<RunHead> {
    let key = run_key(run);
    let p = store
        .load_projection(&key)
        .map_err(persist)?
        .ok_or_else(|| invalid("Process evidence is unavailable."))?;
    authenticate_projection(store, &key, project, p.revision)?;
    let head: RunHead = serde_json::from_value(p.value).map_err(persist)?;
    validate_receipt(&head.receipt, project)?;
    if head.intent.format != FORMAT
        || head.intent.process_run_id != run
        || head.intent.descriptor.project_id != project
        || head.intent.descriptor.binding.project_id != project
        || head.receipt.process_run_id != run
        || head.receipt.revision != p.revision
        || head.observations.len() > MAX_OBSERVATIONS
        || head.observations.len() as u64 + 1 != p.revision
        || digest(&head.intent.descriptor)? != head.intent.retained_descriptor_digest
    {
        return Err(invalid("Process evidence identity is inconsistent."));
    }
    for (i, o) in head.observations.iter().enumerate() {
        if o.sequence != i as u64 + 1
            || o.output_coverage != "omitted"
            || o.descendant_settlement != "unverified"
        {
            return Err(invalid("Process observation is inconsistent."));
        }
    }
    Ok(head)
}
fn authenticate_projection(store: &Store, key: &str, project: Uuid, revision: u64) -> Result<()> {
    if store
        .projection_revision_with_ownership(key)
        .map_err(persist)?
        != Some((revision, InventoryOwnership::project(project.to_string())))
    {
        return Err(invalid("Process evidence ownership is inconsistent."));
    }
    Ok(())
}
fn existing(store: &Store, project: Uuid, command: Uuid) -> Result<Option<NativeProcessBatch>> {
    store
        .load_command_evidence(&index_key(project), &command_key(command))
        .map_err(persist)?
        .map(|e| decode_batch(store, e, project))
        .transpose()
}
/// Query-only authentication of the original immutable command and singleton event.
/// The caller holds this Store's dispatch guard through selection and validation.
/// A current run head cannot substitute for the selected historical receipt.
pub(crate) fn authenticated_query_batch(
    store: &Store,
    project: Uuid,
    command: Uuid,
) -> Result<Option<(NativeProcessBatch, codeswitch_storage::EventRecord)>> {
    let index = index_key(project);
    let key = command_key(command);
    let Some(proof) = store
        .authenticated_command_projection(&index, &key)
        .map_err(persist)?
    else {
        return Ok(None);
    };
    if proof.ownership != InventoryOwnership::project(project.to_string()) {
        return Err(invalid(
            "Original process command ownership is inconsistent.",
        ));
    }
    let original = store
        .load_command_evidence(&index, &key)
        .map_err(persist)?
        .ok_or_else(|| invalid("Original process command evidence is unavailable."))?;
    if proof.projection != original.projection
        || proof.result != original.result
        || original.events.len() != 1
    {
        return Err(invalid(
            "Original process command evidence is inconsistent.",
        ));
    }
    let event = original.events[0].clone();
    if event.sequence == 0
        || original.result.first_sequence != Some(event.sequence)
        || original.result.last_sequence != Some(event.sequence)
    {
        return Err(invalid("Original process event range is inconsistent."));
    }
    // Bound observation arithmetic before the existing decoder and require the
    // original canonical payload, including explicit absent-role nulls.
    let candidate: NativeProcessBatch =
        serde_json::from_value(event.payload.clone()).map_err(persist)?;
    if candidate.observation.as_ref().is_some_and(|observation| {
        observation.sequence == 0
            || observation.sequence > MAX_OBSERVATIONS as u64
            || observation.output_coverage != "omitted"
            || observation.descendant_settlement != "unverified"
            || observation.event_id != command
            || match observation.source {
                NativeProcessSource::NativeLauncher => {
                    matches!(observation.data, NativeProcessData::LeaderExited { .. })
                }
                NativeProcessSource::NativeWaitid => {
                    !matches!(observation.data, NativeProcessData::LeaderExited { .. })
                }
                NativeProcessSource::PackagedTaskHost => {
                    matches!(observation.data, NativeProcessData::LaunchIssued)
                }
            }
    }) || serde_json::to_value(&candidate).map_err(persist)? != event.payload
    {
        return Err(invalid("Original process payload is inconsistent."));
    }
    if let Some(intent) = &candidate.intent {
        if intent.format != FORMAT
            || intent.redaction_version != 1
            || intent.descriptor.binding.project_id != project
            || intent.descriptor.request_id != command
            || digest(&intent.descriptor)? != intent.retained_descriptor_digest
            || intent.original_descriptor_digest != candidate.receipt.request_digest
        {
            return Err(invalid("Original process intent identity is inconsistent."));
        }
    }
    let batch = decode_batch(store, original, project)?;
    if batch.receipt.command_id != command {
        return Err(invalid(
            "Original process command identity is inconsistent.",
        ));
    }
    Ok(Some((batch, event)))
}
fn decode_batch(
    store: &Store,
    original: codeswitch_storage::CommandEvidence,
    project: Uuid,
) -> Result<NativeProcessBatch> {
    let r: NativeProcessReceipt = serde_json::from_value(original.projection).map_err(persist)?;
    validate_receipt(&r, project)?;
    if r.project_sequence != original.result.revision || original.events.len() != 1 {
        return Err(invalid("Process receipt range is inconsistent."));
    }
    let event = &original.events[0];
    if event.project_id != project.to_string()
        || event.kind != EVENT_KIND
        || store.event_ownership(event.sequence).map_err(persist)?
            != Some(InventoryOwnership::project(project.to_string()))
    {
        return Err(invalid("Process event ownership is inconsistent."));
    }
    let batch: NativeProcessBatch =
        serde_json::from_value(event.payload.clone()).map_err(persist)?;
    if batch.format != FORMAT
        || serde_json::to_value(&batch.receipt).map_err(persist)?
            != serde_json::to_value(&r).map_err(persist)?
        || batch.intent.is_some() == batch.observation.is_some()
    {
        return Err(invalid("Process event receipt is inconsistent."));
    }
    if let Some(i) = &batch.intent {
        if i.process_run_id != r.process_run_id
            || i.descriptor.project_id != project
            || r.revision != 1
            || r.event_id.is_some()
        {
            return Err(invalid("Process intent receipt is inconsistent."));
        }
    }
    if let Some(o) = &batch.observation {
        if r.event_id != Some(o.event_id) || o.sequence + 1 != r.revision {
            return Err(invalid("Process observation receipt is inconsistent."));
        }
    }
    Ok(batch)
}
fn validate_receipt(r: &NativeProcessReceipt, project: Uuid) -> Result<()> {
    if project.is_nil()
        || r.project_id != project
        || r.process_run_id.is_nil()
        || r.command_id.is_nil()
        || r.revision == 0
        || r.revision > MAX_OBSERVATIONS as u64 + 1
        || r.project_sequence == 0
        || r.duplicate
        || r.execution_available
        || r.request_digest.len() != 64
    {
        return Err(invalid("Process receipt is inconsistent."));
    }
    Ok(())
}
fn validate_prepare(r: &PrepareNativeProcess) -> Result<()> {
    if r.request_id.is_nil()
        || r.project_id.is_nil()
        || r.binding.project_id != r.project_id
        || r.original_project_revision == 0
        || r.program.is_empty()
        || r.program.contains('\0')
        || r.args.len() > 256
        || r.args.iter().any(|a| a.contains('\0'))
        || !std::path::Path::new(&r.canonical_cwd).is_absolute()
        || serde_json::to_vec(r).map_err(persist)?.len() > MAX_DESCRIPTOR_BYTES
        || r.native_service_session_id.is_some_and(|id| id.is_nil())
    {
        return Err(invalid("Process intent exceeds supported bounds."));
    }
    match r.kind {
        NativeProcessKind::PtyShell
            if r.definition.is_some() || r.native_service_session_id.is_some() =>
        {
            return Err(invalid("PTY intent cannot claim a named task host."))
        }
        NativeProcessKind::NamedTask => {
            let Some(definition) = &r.definition else {
                return Err(invalid("Named task definition is missing."));
            };
            if r.native_service_session_id.is_none()
                || definition.task_id.is_empty()
                || definition.task_id.len() > 1024
                || definition.version.len() != 64
                || !definition.version.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(invalid("Named task provenance exceeds supported bounds."));
            }
        }
        _ => {}
    }
    Ok(())
}
fn validate_observation(r: &AppendNativeProcessObservation) -> Result<()> {
    if r.event_id.is_nil()
        || r.project_id.is_nil()
        || r.process_run_id.is_nil()
        || r.expected_revision == 0
        || r.expected_revision > MAX_OBSERVATIONS as u64
        || r.observed_at_ms == 0
    {
        return Err(invalid("Process observation exceeds supported bounds."));
    }
    match &r.data {
        NativeProcessData::SpawnObserved { started_at_ms } if *started_at_ms == 0 => {
            return Err(invalid("Process start time is missing."))
        }
        NativeProcessData::LeaderExited {
            started_at_ms,
            ended_at_ms,
            exit_code,
            signal,
            ..
        } => {
            // Wall clocks may move backwards; duration is independently monotonic.
            if *started_at_ms == 0
                || *ended_at_ms == 0
                || exit_code.is_some() == signal.is_some()
                || signal
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 128)
            {
                return Err(invalid("Leader exit needs one observed outcome."));
            }
        }
        NativeProcessData::LaunchNotStarted { detail }
        | NativeProcessData::SpawnFailed { detail }
        | NativeProcessData::ObservationUnknown { detail }
            if detail.is_empty() || detail.len() > 4096 =>
        {
            return Err(invalid("Process uncertainty needs a bounded detail."))
        }
        _ => {}
    }
    Ok(())
}
fn transition(head: &RunHead, next: &NativeProcessData) -> Result<()> {
    use NativeProcessData::*;
    let last = head.observations.last().map(|o| &o.data);
    let allowed = matches!(
        (last, next),
        (None, LaunchIssued | LaunchNotStarted { .. })
            | (
                Some(LaunchIssued),
                SpawnObserved { .. }
                    | LaunchNotStarted { .. }
                    | SpawnFailed { .. }
                    | LeaderExited { .. }
                    | ObservationUnknown { .. },
            )
            | (
                Some(SpawnObserved { .. }),
                LeaderExited { .. } | ObservationUnknown { .. }
            )
            | (Some(LeaderExited { .. }), ObservationUnknown { .. })
    );
    if !allowed {
        return Err(invalid(
            "Process observation would replay or contradict its retained state.",
        ));
    }
    if let LeaderExited { started_at_ms, .. } = next {
        if head
            .observations
            .iter()
            .any(|o| matches!(o.data, SpawnObserved{started_at_ms:s} if s != *started_at_ms))
        {
            return Err(invalid("Leader observation changed the original start."));
        }
    }
    Ok(())
}
fn phase(data: Option<&NativeProcessData>) -> &'static str {
    match data {
        None => "prepared",
        Some(NativeProcessData::LaunchIssued) => "launchIssued",
        Some(NativeProcessData::SpawnObserved { .. }) => "spawnObserved",
        Some(NativeProcessData::LaunchNotStarted { .. }) => "launchNotStarted",
        Some(NativeProcessData::SpawnFailed { .. }) => "spawnFailed",
        Some(NativeProcessData::LeaderExited { .. }) => "leaderExited",
        Some(NativeProcessData::ObservationUnknown { .. }) => "unknown",
    }
}
fn index_key(project: Uuid) -> String {
    format!("native-process.index.v1:{project}")
}
fn run_key(run: Uuid) -> String {
    format!("native-process.run.v1:{run}")
}
fn command_key(id: Uuid) -> String {
    format!("native-process.evidence:{id}")
}
fn digest(value: &impl Serialize) -> Result<String> {
    digest_value(&serde_json::to_value(value).map_err(persist)?)
}
fn digest_value(value: &serde_json::Value) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn timestamp_ms() -> Result<u64> {
    u64::try_from(chrono::Utc::now().timestamp_millis()).map_err(persist)
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
#[cfg(test)]
#[path = "native_process_evidence_tests.rs"]
mod tests;
