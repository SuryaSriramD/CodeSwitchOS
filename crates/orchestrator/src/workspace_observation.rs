//! Durable, evidence-only observations of edited managed workspaces. No observation
//! proves quiescence, releases an old writer, or creates executable authority.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    managed_workspace::{
        observation_preflight, verify_observation_scope_current, WorkspaceObservationAccess,
    },
    workspace_lifecycle::{
        LifecycleKind, LifecyclePermit, LifecycleRequest, LifecycleTarget, WorkspaceAllocation,
        WorkspaceLifecycleService,
    },
    Error, Result,
};
use codeswitch_storage::{
    BlobRef, BlobStore, CommitInventory, InventoryAttribution, InventoryResource, NewEvent,
    ProjectionGuard, Store,
};
use codeswitch_workspace::{observe_edited_tree, EditedTreeLimits, VolumeOperationOptions};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io::Write;
use uuid::Uuid;

pub const MAX_OBSERVATION_BYTES: usize = 16 * 1024 * 1024;
const MAX_INLINE_BYTES: usize = 64 * 1024;
// An unchanged bounded StoredObservation plus this private fixed-size envelope.
const MAX_EXPECTED_BYTES: usize = MAX_INLINE_BYTES + 256;

/// Trusted core request only. A renderer cannot supply an actor or observation.
#[derive(Debug, Clone, Serialize)]
pub struct ObservationCommand {
    pub command_id: String,
    pub workspace_id: Uuid,
    pub expected_revision: u64,
    pub expected_lifecycle_revision: u64,
}

/// Historical provenance. These serializable records are not capabilities.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ObservationBinding {
    pub observation_id: Uuid,
    pub revision: u64,
    pub allocation: WorkspaceAllocation,
    pub capture_revision: u64,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub execution_revision: u64,
    pub last_writer_generation: u64,
    pub lifecycle_revision: u64,
    pub lifecycle_operation_id: Uuid,
    pub workspace_guards: [ProjectionGuard; 3],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceObservationRecord {
    pub version: u32,
    pub binding: ObservationBinding,
    /// Canonical JSON digest of the observer's complete output, including its own digest.
    pub tree_digest: String,
    pub evidence: BlobRef,
    pub working_file_count: usize,
    pub working_raw_bytes: u64,
    pub changed_path_count: usize,
    pub conflicted_path_count: usize,
    pub head_changed: bool,
    /// Always false. Evidence never qualifies a runtime or restores a writer.
    pub execution_available: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservationReceipt {
    pub record: WorkspaceObservationRecord,
    pub duplicate: bool,
}

pub enum ObservationPreparation<'a> {
    Committed(Box<ObservationReceipt>),
    Prepared(Box<PreparedWorkspaceObservation<'a>>),
}

/// Keep this sealed value after an uncertain commit. Retrying it cannot reread
/// workspace contents. Losing it leaves the durable read-only intent fenced.
pub struct PreparedWorkspaceObservation<'a> {
    store: &'a Store,
    core: CoreSession,
    command: ObservationCommand,
    stored: StoredObservation,
    intent_digest: String,
    fence_guards: Vec<ProjectionGuard>,
    guards: Vec<ProjectionGuard>,
    permit: LifecyclePermit<'a>,
}
impl PreparedWorkspaceObservation<'_> {
    pub fn record(&self) -> &WorkspaceObservationRecord {
        &self.stored.record
    }
}

/// Authenticated detailed facts; only this module can construct the wrapper.
pub struct AuthenticatedWorkspaceObservation {
    record: WorkspaceObservationRecord,
    tree: Value,
}
impl AuthenticatedWorkspaceObservation {
    pub fn record(&self) -> &WorkspaceObservationRecord {
        &self.record
    }
    pub fn tree(&self) -> &Value {
        &self.tree
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredObservation {
    record: WorkspaceObservationRecord,
    request_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ObservationIntent {
    version: u32,
    binding: ObservationBinding,
    request_digest: String,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Evidence {
    version: u32,
    binding: ObservationBinding,
    tree: Value,
}

/// Expected bytes, not proof of physical publication or a resumable owner.
/// This immutable row precedes blob IO so interruption never hides a new ref.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpectedEvidence<'a> {
    version: u32,
    intent_digest: &'a str,
    observation: &'a StoredObservation,
}

pub struct WorkspaceObservationService<'a> {
    store: &'a Store,
}
impl crate::service::CoordinatorService {
    pub fn workspace_observations(&self) -> WorkspaceObservationService<'_> {
        WorkspaceObservationService::new(&self.store)
    }
}

impl<'a> WorkspaceObservationService<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    /// Metadata only. Authenticating the detailed facts requires record.open().
    pub fn record(&self, workspace_id: Uuid) -> Result<Option<WorkspaceObservationRecord>> {
        let Some(projection) = self
            .store
            .load_projection(&key(workspace_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored = decode_stored(projection.value.clone())?;
        if stored.record.binding.revision != projection.revision
            || stored.record.binding.allocation.binding.workspace_id != workspace_id
        {
            return Err(integrity());
        }
        let evidence = self
            .store
            .load_command_evidence(
                &key(workspace_id),
                &format!("observe-commit-{}", stored.record.binding.observation_id),
            )
            .map_err(persistence)?
            .ok_or_else(integrity)?;
        if evidence.projection != projection.value
            || evidence.result.revision != projection.revision
            || evidence.events.len() != 1
            || evidence.events[0].kind != "workspaceEditedObserved"
            || evidence.events[0].project_id != stored.record.binding.allocation.binding.project_id
            || evidence.events[0].payload != value(&stored.record)?
        {
            return Err(integrity());
        }
        Ok(Some(stored.record))
    }

    /// Exact committed history, including after restart. Does not select, settle,
    /// observe, or recreate authority. The command must match its original fields.
    pub fn receipt(&self, command: &ObservationCommand) -> Result<Option<ObservationReceipt>> {
        validate_command(command)?;
        let Some(evidence) = self
            .store
            .load_command_evidence(&key(command.workspace_id), &commit_id(command))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored = decode_stored(evidence.projection)?;
        if stored.request_digest != digest(command)?
            || stored.record.binding.observation_id != observation_id(command)
            || stored.record.binding.allocation.binding.workspace_id != command.workspace_id
            || stored.record.binding.revision != command.expected_revision + 1
            || evidence.result.revision != stored.record.binding.revision
            || evidence.events.len() != 1
            || evidence.events[0].kind != "workspaceEditedObserved"
            || evidence.events[0].project_id != stored.record.binding.allocation.binding.project_id
            || evidence.events[0].payload != value(&stored.record)?
        {
            return Err(integrity());
        }
        Ok(Some(ObservationReceipt {
            record: stored.record,
            duplicate: true,
        }))
    }

    /// Installs a durable read-only lifecycle fence and command intent before
    /// archive/tree IO. No SQL dispatch gate is held during native preflight,
    /// archive authentication, descriptor-based observation or blob IO.
    pub fn prepare(
        &self,
        session: &CoreSession,
        command: &ObservationCommand,
        workspace: &dyn WorkspaceObservationAccess,
        blobs: &BlobStore,
        options: &VolumeOperationOptions,
    ) -> Result<ObservationPreparation<'a>> {
        validate_command(command)?;
        self.current_core(session)?;
        check_namespace(self.store, command, workspace)?;
        if let Some(receipt) = self.receipt(command)? {
            return Ok(ObservationPreparation::Committed(Box::new(receipt)));
        }
        // A durable intent forbids silent recapture under an old command, even
        // if no blob was published before the old process/staged owner died.
        if self
            .store
            .load_projection(&intent_key(command))
            .map_err(persistence)?
            .is_some()
        {
            return Err(Error::InvalidState("Observation staging was interrupted; reconcile the read-only lifecycle intent before a new observation command".into()));
        }
        check_revision(
            command.expected_revision,
            self.fresh_record(command.workspace_id)?
                .map_or(0, |r| r.binding.revision),
        )?;
        let lifecycle = WorkspaceLifecycleService::new(self.store);
        let state = lifecycle.snapshot()?;
        check_revision(command.expected_lifecycle_revision, state.revision)?;
        let allocation = state
            .allocations
            .get(&command.workspace_id)
            .cloned()
            .ok_or_else(|| denied("Workspace allocation is not registered"))?;
        match_allocation(workspace, &allocation)?;
        let repository_input =
            crate::worker_repository_input::authenticate(self.store, &allocation, None)?;
        let capture = &repository_input.capture;
        let preflight = observation_preflight(workspace, options)?;
        let mut permit = lifecycle.begin(
            session,
            &LifecycleRequest {
                command_id: format!("observe-fence-{}", observation_id(command)),
                expected_revision: command.expected_lifecycle_revision,
                target: LifecycleTarget::Workspace {
                    workspace_id: command.workspace_id,
                },
                kind: LifecycleKind::ObserveWorkspace,
                operation_digest: digest(command)?,
            },
        )?;
        permit.start_observation()?;
        let (binding, intent_digest, fence_guards, guards) = {
            let gate = self.store.dispatch_guard().map_err(persistence)?;
            let execution = self.current_core(session)?;
            check_revision(
                command.expected_revision,
                self.fresh_record(command.workspace_id)?
                    .map_or(0, |r| r.binding.revision),
            )?;
            verify_observation_scope_current(
                workspace,
                &preflight,
                self.store,
                &allocation.binding,
                &allocation.workspace_scope,
                options,
            )?;
            let current = lifecycle.snapshot()?;
            if current
                .allocations
                .get(&command.workspace_id)
                .map(value)
                .transpose()?
                != Some(value(&allocation)?)
            {
                return Err(integrity());
            }
            allocation.volume_scope.verify()?;
            let fence_guards = permit.observation_guards()?;
            let mut guards = fence_guards.clone();
            guards.extend(workspace.projection_guards());
            guards.extend(repository_input.guards.clone());
            guards.push(ProjectionGuard {
                key: format!("workspace.capture.v1.{}", capture.capture_id),
                expected_revision: capture.revision,
            });
            let guards = crate::worker_repository_input::unique_guards(guards)?;
            let binding = ObservationBinding {
                observation_id: observation_id(command),
                revision: command.expected_revision + 1,
                allocation,
                capture_revision: capture.revision,
                core_instance: session.instance(),
                core_generation: session.generation(),
                execution_revision: execution.revision,
                last_writer_generation: execution.last_writer_generation,
                lifecycle_revision: current.revision,
                lifecycle_operation_id: permit.operation_id(),
                workspace_guards: workspace.projection_guards(),
            };
            let intent = ObservationIntent {
                version: 1,
                binding: binding.clone(),
                request_digest: digest(command)?,
            };
            let intent_value = bounded_value(&intent, MAX_INLINE_BYTES)?;
            let intent_digest = digest(&intent)?;
            let inventory = original_inventory(self.store, &binding, None)?;
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &intent_key(command),
                    0,
                    &format!("observe-intent-{}", binding.observation_id),
                    &intent_value,
                    &[NewEvent::new(
                        &binding.allocation.binding.project_id,
                        "workspaceObservationIntent",
                        intent_value.clone(),
                    )],
                    &[],
                    &guards,
                    &inventory,
                )
                .map_err(persistence)?;
            (binding, intent_digest, fence_guards, guards)
        };
        let snapshot = repository_input.open(self.store, blobs, &options.cancellation, &|| {
            if options.cancellation.is_cancelled() {
                Err(denied("Observation stopped"))
            } else {
                Ok(())
            }
        })?;
        let baseline = workspace
            .snapshot()
            .repository
            .as_ref()
            .ok_or_else(integrity)?;
        let observation = observe_edited_tree(
            &snapshot,
            baseline,
            workspace.directory_fd(),
            EditedTreeLimits::default(),
        )
        .map_err(workspace_error)?;
        let tree = serde_json::from_slice(&bounded_json(&observation, MAX_OBSERVATION_BYTES)?)
            .map_err(persistence)?;
        let tree_digest = digest(&tree)?;
        let evidence = Evidence {
            version: 1,
            binding: binding.clone(),
            tree,
        };
        let bytes = bounded_json(&evidence, MAX_OBSERVATION_BYTES)?;
        let reference = BlobRef {
            hash: format!("{:x}", Sha256::digest(&bytes)),
            size: bytes.len() as u64,
        };
        let details = observation.record();
        let record = WorkspaceObservationRecord {
            version: 1,
            binding,
            tree_digest,
            evidence: reference,
            working_file_count: details.working_file_count,
            working_raw_bytes: details.working_raw_bytes,
            changed_path_count: details
                .paths
                .iter()
                .filter(|p| {
                    p.baseline_changed
                        || p.staged != codeswitch_workspace::PathChange::Unchanged
                        || p.unstaged != codeswitch_workspace::PathChange::Unchanged
                })
                .count(),
            conflicted_path_count: details.paths.iter().filter(|p| p.conflicted).count(),
            head_changed: details.head_changed,
            execution_available: false,
        };
        let stored = StoredObservation {
            record,
            request_digest: digest(command)?,
        };
        bounded_json(&stored, MAX_INLINE_BYTES)?;
        // Persist the exact expected reference before any encrypted blob write.
        // A failure leaves the original intent fenced, not a reconstructed stage.
        {
            let stage_preflight = observation_preflight(workspace, options)?;
            let gate = self.store.dispatch_guard().map_err(persistence)?;
            self.current_core(session)?;
            let binding = &stored.record.binding;
            match_allocation(workspace, &binding.allocation)?;
            verify_observation_scope_current(
                workspace,
                &stage_preflight,
                self.store,
                &binding.allocation.binding,
                &binding.allocation.workspace_scope,
                options,
            )?;
            binding.allocation.volume_scope.verify()?;
            if workspace.projection_guards() != binding.workspace_guards {
                return Err(denied("Workspace records changed before evidence staging"));
            }
            check_revision(
                command.expected_revision,
                self.fresh_record(command.workspace_id)?
                    .map_or(0, |r| r.binding.revision),
            )?;
            if permit.observation_guards()? != fence_guards {
                return Err(denied("Observation fence changed before evidence staging"));
            }
            let mut stage_guards = guards.clone();
            stage_guards.push(authenticate_intent(
                self.store,
                command,
                &stored.record.binding,
                &intent_digest,
            )?);
            let inventory = original_inventory(
                self.store,
                &stored.record.binding,
                Some(&stored.record.evidence),
            )?;
            let expected = expected_value(&stored, &intent_digest)?;
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &evidence_key(command),
                    0,
                    &evidence_id(command),
                    &expected,
                    &[NewEvent::new(
                        &stored.record.binding.allocation.binding.project_id,
                        "workspaceObservationEvidenceExpected",
                        expected.clone(),
                    )],
                    &[],
                    &stage_guards,
                    &inventory,
                )
                .map_err(persistence)?;
        }
        let published = blobs.put(&bytes).map_err(persistence)?;
        if published != stored.record.evidence {
            return Err(integrity());
        }
        // Reopen before returning the original sealed prepared value. Expected
        // metadata alone neither claims publication nor supplies this owner.
        stored.record.open(blobs)?;
        Ok(ObservationPreparation::Prepared(Box::new(
            PreparedWorkspaceObservation {
                store: self.store,
                core: session.clone(),
                command: command.clone(),
                stored,
                intent_digest,
                fence_guards,
                guards,
                permit,
            },
        )))
    }

    /// Persist exactly the prepared facts. The caller retains `prepared` after
    /// errors. Current native preflight runs before the gate; only local identity
    /// and durable guards run under it. No blob/tree IO occurs during commit.
    pub fn commit(
        &self,
        session: &CoreSession,
        prepared: &PreparedWorkspaceObservation<'_>,
        workspace: &dyn WorkspaceObservationAccess,
        options: &VolumeOperationOptions,
    ) -> Result<ObservationReceipt> {
        self.current_core(session)?;
        if !std::ptr::eq(self.store, prepared.store)
            || session.instance() != prepared.core.instance()
            || session.generation() != prepared.core.generation()
        {
            return Err(denied(
                "Observation belongs to another Store or core generation",
            ));
        }
        if let Some(receipt) = self.receipt(&prepared.command)? {
            if value(&receipt.record)? != value(&prepared.stored.record)? {
                return Err(integrity());
            }
            prepared
                .permit
                .finish_observation(&prepared.stored.record.tree_digest)?;
            return Ok(receipt);
        }
        check_namespace(self.store, &prepared.command, workspace)?;
        let preflight = observation_preflight(workspace, options)?;
        let result = {
            let gate = self.store.dispatch_guard().map_err(persistence)?;
            self.current_core(session)?;
            if let Some(receipt) = self.receipt(&prepared.command)? {
                if value(&receipt.record)? != value(&prepared.stored.record)? {
                    return Err(integrity());
                }
                receipt
            } else {
                let binding = &prepared.stored.record.binding;
                check_revision(
                    prepared.command.expected_revision,
                    self.fresh_record(prepared.command.workspace_id)?
                        .map_or(0, |r| r.binding.revision),
                )?;
                match_allocation(workspace, &binding.allocation)?;
                verify_observation_scope_current(
                    workspace,
                    &preflight,
                    self.store,
                    &binding.allocation.binding,
                    &binding.allocation.workspace_scope,
                    options,
                )?;
                binding.allocation.volume_scope.verify()?;
                if workspace.projection_guards() != binding.workspace_guards {
                    return Err(denied("Workspace records changed after observation"));
                }
                let intent_guard = authenticate_intent(
                    self.store,
                    &prepared.command,
                    binding,
                    &prepared.intent_digest,
                )?;
                // In particular, a competing writer or lifecycle command may
                // not be hidden by refreshing the revisions in a retry.
                if prepared.permit.observation_guards()? != prepared.fence_guards {
                    return Err(denied("Observation fence changed after staging"));
                }
                let mut guards = prepared.guards.clone();
                guards.push(intent_guard);
                guards.push(authenticate_expected(
                    self.store,
                    &prepared.command,
                    &prepared.stored,
                    &prepared.intent_digest,
                )?);
                let inventory = original_inventory(
                    self.store,
                    binding,
                    Some(&prepared.stored.record.evidence),
                )?;
                let stored_value = bounded_value(&prepared.stored, MAX_INLINE_BYTES)?;
                self.store
                    .commit_with_inventory_with_dispatch(
                        &gate,
                        &key(prepared.command.workspace_id),
                        prepared.command.expected_revision,
                        &commit_id(&prepared.command),
                        &stored_value,
                        &[NewEvent::new(
                            &binding.allocation.binding.project_id,
                            "workspaceEditedObserved",
                            value(&prepared.stored.record)?,
                        )],
                        &[],
                        &guards,
                        &inventory,
                    )
                    .map_err(persistence)?;
                ObservationReceipt {
                    record: prepared.stored.record.clone(),
                    duplicate: false,
                }
            }
        };
        // A failure here preserves the already committed receipt and the fence.
        // Exact same-stage retry settles only this read-only operation.
        prepared
            .permit
            .finish_observation(&prepared.stored.record.tree_digest)?;
        Ok(result)
    }

    // Fresh writes must not extend an older authentic head while later immutable
    // receipts exist. Historical exact receipt lookup intentionally stays separate.
    fn fresh_record(&self, workspace: Uuid) -> Result<Option<WorkspaceObservationRecord>> {
        let record = self.record(workspace)?;
        #[cfg(test)]
        let record = inventory_head_tests::sample(record);
        let latest = self
            .store
            .latest_command_id(&key(workspace))
            .map_err(persistence)?;
        let expected = record
            .as_ref()
            .map(|r| format!("observe-commit-{}", r.binding.observation_id));
        if latest != expected {
            return Err(integrity());
        }
        Ok(record)
    }

    fn current_core(&self, session: &CoreSession) -> Result<crate::execution::ExecutionSnapshot> {
        let state = ExecutionAuthority::new(self.store).snapshot()?;
        if state.core_instance != Some(session.instance())
            || state.core_generation != session.generation()
        {
            return Err(denied("Observation core was superseded"));
        }
        Ok(state)
    }
}

impl WorkspaceObservationRecord {
    pub fn open(&self, blobs: &BlobStore) -> Result<AuthenticatedWorkspaceObservation> {
        validate_record(self)?;
        let bytes = blobs.get(&self.evidence).map_err(persistence)?;
        let evidence: Evidence = serde_json::from_slice(&bytes).map_err(persistence)?;
        if evidence.version != 1
            || value(&evidence.binding)? != value(&self.binding)?
            || digest(&evidence.tree)? != self.tree_digest
        {
            return Err(integrity());
        }
        let tree = &evidence.tree["record"];
        if tree["snapshotId"] != self.binding.allocation.snapshot_id
            || tree["captureDigest"] != self.binding.allocation.capture_digest
            || tree["root"] != value(&self.binding.allocation.workspace_scope.canonical_path)?
            || tree["workingFileCount"] != self.working_file_count
            || tree["workingRawBytes"] != self.working_raw_bytes
            || tree["headChanged"] != self.head_changed
            || tree["rootIdentity"]["device"]
                != self.binding.allocation.workspace_scope.identity.device
            || tree["rootIdentity"]["inode"]
                != self.binding.allocation.workspace_scope.identity.inode
            || tree["rootIdentity"]["createdNs"]
                != self.binding.allocation.workspace_scope.identity.created_ns
        {
            return Err(integrity());
        }
        let paths = tree["paths"].as_array().ok_or_else(integrity)?;
        if paths.len() > EditedTreeLimits::default().max_files
            || paths.iter().filter(|p| p["conflicted"] == true).count()
                != self.conflicted_path_count
            || paths
                .iter()
                .filter(|p| {
                    p["baselineChanged"] == true
                        || p["staged"] != "unchanged"
                        || p["unstaged"] != "unchanged"
                })
                .count()
                != self.changed_path_count
        {
            return Err(integrity());
        }
        Ok(AuthenticatedWorkspaceObservation {
            record: self.clone(),
            tree: evidence.tree,
        })
    }
}

/// Called only for a new write under the existing dispatch gate. Original
/// capture/input provenance supplies the project; visible selection is irrelevant.
fn original_inventory(
    store: &Store,
    binding: &ObservationBinding,
    evidence: Option<&BlobRef>,
) -> Result<CommitInventory> {
    let input = crate::worker_repository_input::authenticate(store, &binding.allocation, None)?;
    if input.capture.revision != binding.capture_revision
        || input.capture.capture_id != binding.allocation.capture_id
        || input.capture.project_id.to_string() != binding.allocation.binding.project_id
    {
        return Err(integrity());
    }
    let mut attribution = InventoryAttribution::project(input.capture.project_id.to_string());
    if let Some(reference) = evidence {
        if !is_hash(&reference.hash)
            || reference.size == 0
            || reference.size > MAX_OBSERVATION_BYTES as u64
        {
            return Err(integrity());
        }
        attribution
            .resources
            .push(InventoryResource::blob(reference));
    }
    Ok(CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        companions: Default::default(),
        events: vec![attribution],
    })
}

fn expected_value(stored: &StoredObservation, intent_digest: &str) -> Result<Value> {
    validate_record(&stored.record)?;
    if !is_hash(intent_digest) || !is_hash(&stored.request_digest) {
        return Err(integrity());
    }
    bounded_json(stored, MAX_INLINE_BYTES)?;
    bounded_value(
        &ExpectedEvidence {
            version: 1,
            intent_digest,
            observation: stored,
        },
        MAX_EXPECTED_BYTES,
    )
}

fn authenticate_intent(
    store: &Store,
    command: &ObservationCommand,
    binding: &ObservationBinding,
    expected_digest: &str,
) -> Result<ProjectionGuard> {
    let intent = ObservationIntent {
        version: 1,
        binding: binding.clone(),
        request_digest: digest(command)?,
    };
    if digest(&intent)? != expected_digest || binding.observation_id != observation_id(command) {
        return Err(integrity());
    }
    authenticate_immutable_row(
        store,
        &intent_key(command),
        &format!("observe-intent-{}", binding.observation_id),
        &bounded_value(&intent, MAX_INLINE_BYTES)?,
        &binding.allocation.binding.project_id,
        "workspaceObservationIntent",
    )
}

fn authenticate_expected(
    store: &Store,
    command: &ObservationCommand,
    stored: &StoredObservation,
    intent_digest: &str,
) -> Result<ProjectionGuard> {
    authenticate_immutable_row(
        store,
        &evidence_key(command),
        &evidence_id(command),
        &expected_value(stored, intent_digest)?,
        &stored.record.binding.allocation.binding.project_id,
        "workspaceObservationEvidenceExpected",
    )
}

fn authenticate_immutable_row(
    store: &Store,
    key: &str,
    command: &str,
    expected: &Value,
    project: &str,
    kind: &str,
) -> Result<ProjectionGuard> {
    let row = store
        .load_projection(key)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    let receipt = store
        .load_command_evidence(key, command)
        .map_err(persistence)?
        .ok_or_else(integrity)?;
    if row.revision != 1
        || row.value != *expected
        || receipt.projection != *expected
        || receipt.result.revision != 1
        || store
            .latest_command_id(key)
            .map_err(persistence)?
            .as_deref()
            != Some(command)
        || receipt.events.len() != 1
        || receipt.events[0].project_id != project
        || receipt.events[0].kind != kind
        || receipt.events[0].payload != *expected
    {
        return Err(integrity());
    }
    Ok(ProjectionGuard {
        key: key.into(),
        expected_revision: 1,
    })
}

fn match_allocation(
    workspace: &dyn WorkspaceObservationAccess,
    allocation: &WorkspaceAllocation,
) -> Result<()> {
    if workspace.binding() != &allocation.binding
        || workspace.volume_id() != allocation.volume_id
        || workspace.volume_uuid() != allocation.volume_uuid
        || workspace.snapshot_id() != allocation.snapshot_id
        || workspace.capture_digest() != allocation.capture_digest
        || workspace.root() != allocation.workspace_scope.canonical_path
        || workspace.volume_root() != allocation.volume_scope.canonical_path
    {
        return Err(denied(
            "Live workspace does not match the registered capture allocation",
        ));
    }
    Ok(())
}
fn check_namespace(
    store: &Store,
    command: &ObservationCommand,
    workspace: &dyn WorkspaceObservationAccess,
) -> Result<()> {
    if !workspace.belongs_to_store(store)
        || workspace.binding().workspace_id != command.workspace_id
    {
        return Err(denied(
            "Observation requires the exact held managed workspace and Store",
        ));
    }
    Ok(())
}
fn decode_stored(value: Value) -> Result<StoredObservation> {
    bounded_json(&value, MAX_INLINE_BYTES)?;
    let stored: StoredObservation = serde_json::from_value(value).map_err(persistence)?;
    validate_record(&stored.record)?;
    if !is_hash(&stored.request_digest) {
        return Err(integrity());
    }
    Ok(stored)
}
fn validate_record(record: &WorkspaceObservationRecord) -> Result<()> {
    bounded_json(record, MAX_INLINE_BYTES)?;
    let binding = &record.binding;
    if record.version != 1
        || record.execution_available
        || binding.revision == 0
        || binding.observation_id.is_nil()
        || binding.core_instance.is_nil()
        || binding.core_generation == 0
        || binding.lifecycle_operation_id.is_nil()
        || binding.capture_revision != 1
        || binding.allocation.binding.workspace_id.is_nil()
        || binding.allocation.capture_id.is_nil()
        || binding.allocation.volume_id.is_nil()
        || binding.allocation.volume_uuid.is_empty()
        || !is_hash(&binding.allocation.capture_digest)
        || !is_hash(&binding.allocation.snapshot_id)
        || !is_hash(&record.tree_digest)
        || !is_hash(&record.evidence.hash)
        || record.evidence.size == 0
        || record.evidence.size > MAX_OBSERVATION_BYTES as u64
        || record.working_file_count > EditedTreeLimits::default().max_files
        || record.working_raw_bytes > EditedTreeLimits::default().max_total_bytes
        || record.changed_path_count > EditedTreeLimits::default().max_files
        || record.conflicted_path_count > record.changed_path_count
    {
        return Err(integrity());
    }
    Ok(())
}
fn validate_command(command: &ObservationCommand) -> Result<()> {
    if command.workspace_id.is_nil()
        || command.expected_revision == u64::MAX
        || command.expected_lifecycle_revision == u64::MAX
        || command.command_id.is_empty()
        || command.command_id.len() > 128
        || !command
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(Error::InvalidInput("Invalid observation request".into()));
    }
    Ok(())
}
fn observation_id(command: &ObservationCommand) -> Uuid {
    let hash = Sha256::digest(format!(
        "CodeSwitchOS/workspace-observation/v1/{}/{}",
        command.workspace_id, command.command_id
    ));
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&hash[..16]);
    Uuid::from_bytes(bytes)
}
fn key(id: Uuid) -> String {
    format!("workspace.observation.v1.{id}")
}
fn intent_key(command: &ObservationCommand) -> String {
    format!(
        "workspace.observation-intent.v1.{}",
        observation_id(command)
    )
}
fn evidence_key(command: &ObservationCommand) -> String {
    format!(
        "workspace.observation-evidence.v1.{}",
        observation_id(command)
    )
}
fn evidence_id(command: &ObservationCommand) -> String {
    format!("observe-evidence-{}", observation_id(command))
}
fn commit_id(command: &ObservationCommand) -> String {
    format!("observe-commit-{}", observation_id(command))
}
fn value(value: &impl Serialize) -> Result<Value> {
    serde_json::to_value(value).map_err(persistence)
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn bounded_value(value: &impl Serialize, maximum: usize) -> Result<Value> {
    serde_json::from_slice(&bounded_json(value, maximum)?).map_err(persistence)
}
fn bounded_json(value: &impl Serialize, maximum: usize) -> Result<Vec<u8>> {
    struct Bounded {
        bytes: Vec<u8>,
        maximum: usize,
    }
    impl Write for Bounded {
        fn write(&mut self, input: &[u8]) -> std::io::Result<usize> {
            if input.len() > self.maximum.saturating_sub(self.bytes.len()) {
                return Err(std::io::Error::other("Observation size limit"));
            }
            self.bytes.extend_from_slice(input);
            Ok(input.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Bounded {
        bytes: Vec::new(),
        maximum,
    };
    serde_json::to_writer(&mut writer, value)
        .map_err(|_| Error::InvalidInput("Observation exceeds bounded encoding limits".into()))?;
    codeswitch_storage::screen_bytes(&writer.bytes).map_err(persistence)?;
    Ok(writer.bytes)
}
fn is_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn check_revision(expected: u64, actual: u64) -> Result<()> {
    if expected != actual {
        Err(Error::StaleRevision { expected, actual })
    } else {
        Ok(())
    }
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn integrity() -> Error {
    Error::Persistence("Workspace observation evidence is inconsistent".into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn workspace_error(_: codeswitch_workspace::Error) -> Error {
    Error::InvalidState("Managed workspace contents could not be safely observed".into())
}

#[cfg(test)]
mod inventory_head_tests {
    use super::*;
    use std::cell::RefCell;
    thread_local! {
        static SAMPLE: RefCell<Option<Option<WorkspaceObservationRecord>>> = const { RefCell::new(None) };
    }
    pub(super) fn sample(
        actual: Option<WorkspaceObservationRecord>,
    ) -> Option<WorkspaceObservationRecord> {
        SAMPLE.with_borrow(|s| s.clone().unwrap_or(actual))
    }
    struct OldSample;
    impl OldSample {
        fn new(record: Option<WorkspaceObservationRecord>) -> Self {
            SAMPLE.with_borrow_mut(|s| {
                assert!(s.is_none());
                *s = Some(record);
            });
            Self
        }
    }
    impl Drop for OldSample {
        fn drop(&mut self) {
            SAMPLE.with_borrow_mut(|s| *s = None);
        }
    }

    fn append(
        store: &Store,
        path: &std::path::Path,
        workspace: Uuid,
        revision: u64,
    ) -> (ObservationCommand, WorkspaceObservationRecord) {
        // Metadata-only authentication oracle: actual encrypted receipts and
        // events, not a native observation, physical blob or executable owner.
        let command = ObservationCommand {
            command_id: format!("head-{revision}"),
            workspace_id: workspace,
            expected_revision: revision - 1,
            expected_lifecycle_revision: 1,
        };
        let scope = crate::execution::PhysicalScope::observe(path).unwrap();
        let record = WorkspaceObservationRecord {
            version: 1,
            binding: ObservationBinding {
                observation_id: observation_id(&command),
                revision,
                allocation: WorkspaceAllocation {
                    binding: crate::managed_workspace::WorkspaceBinding {
                        workspace_id: workspace,
                        project_id: Uuid::new_v4().to_string(),
                        assignment_id: None,
                        kind: crate::managed_workspace::WorkspaceKind::Worker,
                    },
                    capture_id: Uuid::new_v4(),
                    volume_id: Uuid::new_v4(),
                    volume_uuid: Uuid::new_v4().to_string(),
                    snapshot_id: "a".repeat(64),
                    capture_digest: "b".repeat(64),
                    workspace_scope: scope.clone(),
                    volume_scope: scope,
                },
                capture_revision: 1,
                core_instance: Uuid::new_v4(),
                core_generation: 1,
                execution_revision: 1,
                last_writer_generation: 0,
                lifecycle_revision: 1,
                lifecycle_operation_id: Uuid::new_v4(),
                workspace_guards: std::array::from_fn(|n| ProjectionGuard {
                    key: format!("head-fixture-{n}"),
                    expected_revision: 1,
                }),
            },
            tree_digest: "c".repeat(64),
            evidence: BlobRef {
                hash: "d".repeat(64),
                size: 1,
            },
            working_file_count: 0,
            working_raw_bytes: 0,
            changed_path_count: 0,
            conflicted_path_count: 0,
            head_changed: false,
            execution_available: false,
        };
        let stored = serde_json::json!({"record":record,"requestDigest":digest(&command).unwrap()});
        store
            .commit(
                &key(workspace),
                revision - 1,
                &commit_id(&command),
                &stored,
                &[NewEvent::new(
                    &record.binding.allocation.binding.project_id,
                    "workspaceEditedObserved",
                    value(&record).unwrap(),
                )],
            )
            .unwrap();
        (command, record)
    }

    #[test]
    fn older_authentic_head_sample_cannot_override_later_immutable_receipt() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().join("head.db"), &[27; 32]).unwrap();
        let workspace = Uuid::new_v4();
        let (old_command, old) = append(&store, temp.path(), workspace, 1);
        let service = WorkspaceObservationService::new(&store);
        assert_eq!(
            value(&service.fresh_record(workspace).unwrap().unwrap()).unwrap(),
            value(&old).unwrap()
        );
        let (_, current) = append(&store, temp.path(), workspace, 2);
        {
            // Only the sampled current record is substituted. Both actual later
            // command/event receipts remain present in the encrypted database.
            let _sample = OldSample::new(Some(old.clone()));
            assert!(service.fresh_record(workspace).is_err());
            assert_eq!(
                value(&service.receipt(&old_command).unwrap().unwrap().record).unwrap(),
                value(&old).unwrap()
            );
        }
        assert_eq!(
            value(&service.fresh_record(workspace).unwrap().unwrap()).unwrap(),
            value(&current).unwrap()
        );
    }

    #[test]
    fn missing_current_head_sample_with_immutable_history_rejects_fresh_write() {
        let temp = tempfile::tempdir().unwrap();
        let store = Store::open(temp.path().join("head.db"), &[28; 32]).unwrap();
        let workspace = Uuid::new_v4();
        let (command, _) = append(&store, temp.path(), workspace, 1);
        let _sample = OldSample::new(None);
        let service = WorkspaceObservationService::new(&store);
        assert!(service.fresh_record(workspace).is_err());
        assert!(service.receipt(&command).unwrap().is_some());
    }
}
