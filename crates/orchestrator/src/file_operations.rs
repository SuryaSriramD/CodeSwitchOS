//! Durable Explorer requests. Receipts are evidence, never permission to replay
//! a filesystem effect or release a writer reconstructed from saved records.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    service::CoordinatorService,
    working_copy::{self, WorkingCopyBinding},
    Error, Result,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent,
    ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Component, Path};
use uuid::Uuid;

#[path = "file_operation_evidence.rs"]
pub mod evidence;

const MAX_OBSERVATIONS: usize = 3;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum FileEntryOperation {
    CreateFile {
        path: String,
    },
    CreateDirectory {
        path: String,
    },
    Rename {
        path: String,
        destination: String,
        #[serde(rename = "expectedVersion")]
        expected_version: String,
    },
    Trash {
        path: String,
        #[serde(rename = "expectedVersion")]
        expected_version: String,
    },
}
impl FileEntryOperation {
    pub fn path(&self) -> &str {
        match self {
            Self::CreateFile { path }
            | Self::CreateDirectory { path }
            | Self::Rename { path, .. }
            | Self::Trash { path, .. } => path,
        }
    }
    fn destination(&self) -> Option<&str> {
        match self {
            Self::Rename { destination, .. } => Some(destination),
            _ => None,
        }
    }
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEntryRequest {
    pub project_id: Uuid,
    pub original_project_revision: u64,
    pub requested_binding: Option<WorkingCopyBinding>,
    pub command_id: Uuid,
    pub operation: FileEntryOperation,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FileEntryChange {
    pub project_id: Uuid,
    pub command_id: Uuid,
    pub path: String,
    pub destination: Option<String>,
}
/// Constructed only by the trusted synchronous filesystem adapter. No helper
/// process or deferred callback may be launched by this adapter.
pub enum FileEntryOutcome {
    Completed(FileEntryChange),
    Rejected(String),
    Uncertain(String),
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FileEntryPhase {
    Prepared,
    Running,
    Completed,
    Rejected,
    Unknown,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileEntryRecovery {
    pub request: FileEntryRequest,
    pub binding: WorkingCopyBinding,
    pub revision: u64,
    pub phase: FileEntryPhase,
    pub result: Option<FileEntryChange>,
    pub detail: Option<String>,
    pub write_fence_retained: bool,
    pub original_core_matches: bool,
    pub execution_available: bool,
}
/// A live response only. Non-admission is never reconstructed from missing rows.
pub enum FileEntryReply {
    Observed(FileEntryRecovery),
    NotAdmitted {
        request: FileEntryRequest,
        detail: String,
    },
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Record {
    format: u32,
    request_digest: String,
    core_instance: Uuid,
    core_generation: u64,
    lifecycle_generation: u64,
    writer_generation: Option<u64>,
    view: FileEntryRecovery,
}

impl CoordinatorService {
    /// Once admitted, one original native call may execute. Every subsequent
    /// call is read-only, including a duplicate with a lost acknowledgment.
    pub fn perform_file_entry(
        &self,
        session: &CoreSession,
        request: &FileEntryRequest,
        change: impl FnOnce(&Path) -> FileEntryOutcome,
    ) -> Result<FileEntryRecovery> {
        match self.perform_file_entry_reply(session, request, change)? {
            FileEntryReply::Observed(view) => Ok(view),
            FileEntryReply::NotAdmitted { detail, .. } => Err(invalid(&detail)),
        }
    }

    pub fn perform_file_entry_reply(
        &self,
        session: &CoreSession,
        request: &FileEntryRequest,
        change: impl FnOnce(&Path) -> FileEntryOutcome,
    ) -> Result<FileEntryReply> {
        // Not a settlement proof: only exclusion between cooperating original calls.
        let _owner = self
            .store
            .workspace_lifecycle_guard(&request.command_id.to_string())
            .map_err(persist)?;
        let mut unused = false;
        let mut persistence_attempted = false;
        let mut preflight_rejection = false;
        let prepared = (|| -> Result<(Record, bool)> {
            let gate = self.store.dispatch_guard().map_err(persist)?;
            working_copy::check_session(self, session)?;
            if let Some(record) = load(self, request.project_id, request.command_id)? {
                crate::project_lifecycle::active_project_fence(&self.store, request.project_id)?;
                if record.request_digest != digest(request)? {
                    return Err(invalid(
                        "File request identity was reused with different input.",
                    ));
                }
                return Ok((record, false));
            }
            unused = true;
            validate_request(request).inspect_err(|_| preflight_rejection = true)?;
            let lifecycle =
                crate::project_lifecycle::active_project_fence(&self.store, request.project_id)?;
            let catalog = self.project_catalog(session)?;
            if catalog.selected_project_id != Some(request.project_id)
                || catalog.project_revision != request.original_project_revision
            {
                preflight_rejection = true;
                return Err(invalid(
                    "The selected project changed before the file request was admitted.",
                ));
            }
            let resolved = self.resolve_working_copy(
                session,
                request.project_id,
                request
                    .requested_binding
                    .as_ref()
                    .map_or("original", |b| b.working_copy_id.as_str()),
            )?;
            if request
                .requested_binding
                .as_ref()
                .is_some_and(|b| *b != resolved.binding)
            {
                preflight_rejection = true;
                return Err(invalid("The original working copy changed."));
            }
            if let Some(previous) = latest(self, &resolved.binding)? {
                if view(self, session, previous)?.write_fence_retained {
                    preflight_rejection = true;
                    return Err(invalid("An earlier file request needs inspection. It cannot be replayed or replaced."));
                }
            }
            let mut record = Record {
                format: 1,
                request_digest: digest(request)?,
                core_instance: session.instance(),
                core_generation: session.generation(),
                lifecycle_generation: lifecycle.generation,
                writer_generation: None,
                view: FileEntryRecovery {
                    request: request.clone(),
                    binding: resolved.binding,
                    revision: 0,
                    phase: FileEntryPhase::Prepared,
                    result: None,
                    detail: None,
                    write_fence_retained: true,
                    original_core_matches: true,
                    execution_available: false,
                },
            };
            // Once persistence was attempted, an error is ambiguous even if a
            // subsequent read finds nothing. Never emit non-admission afterward.
            persistence_attempted = true;
            commit(self, session, &gate, &mut record)?;
            Ok((record, true))
        })();
        let mut record = match prepared {
            Ok((record, false)) => {
                return view(self, session, record).map(FileEntryReply::Observed)
            }
            Ok((record, true)) => record,
            Err(error) if unused && preflight_rejection && !persistence_attempted => {
                return Ok(FileEntryReply::NotAdmitted {
                    request: request.clone(),
                    detail: safe_detail(&error.to_string()),
                })
            }
            Err(error) => return Err(error),
        };
        // The original intent precedes reservation. A crash in either gap remains
        // an inspectable request; no receipt is ever converted back into a token.
        #[cfg(all(test, unix))]
        crash_campaign::boundary("intent")?;
        let writer = match self.reserve_native_file_writer(
            session,
            &record.view.binding,
            request.command_id,
        ) {
            Ok(writer) => writer,
            Err(error) => {
                let gate = self.store.dispatch_guard().map_err(persist)?;
                let exists = ExecutionAuthority::new(&self.store)
                    .snapshot()?
                    .direct_chat_runs
                    .contains_key(&request.command_id);
                record.view.phase = if exists {
                    FileEntryPhase::Unknown
                } else {
                    FileEntryPhase::Rejected
                };
                record.view.write_fence_retained = exists;
                record.view.detail = Some(safe_detail(&error.to_string()));
                commit(self, session, &gate, &mut record)?;
                return view(self, session, record).map(FileEntryReply::Observed);
            }
        };
        #[cfg(all(test, unix))]
        crash_campaign::boundary("writer_reserved")?;
        let observed =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<bool> {
                let gate = self.store.dispatch_guard().map_err(persist)?;
                working_copy::check_session(self, session)?;
                crate::project_lifecycle::active_project_fence(&self.store, request.project_id)?;
                writer.verify()?;
                let root = self.verify_working_copy(session, &record.view.binding)?;
                record.view.phase = FileEntryPhase::Running;
                record.writer_generation = Some(writer.generation);
                commit(self, session, &gate, &mut record)?;
                #[cfg(all(test, unix))]
                crash_campaign::boundary("running")?;
                let settled = match change(&root) {
                    FileEntryOutcome::Completed(result) => {
                        if result.project_id != request.project_id
                            || result.command_id != request.command_id
                            || result.path != request.operation.path()
                            || result.destination.as_deref() != request.operation.destination()
                        {
                            return Err(invalid(
                                "Native file result did not match its original request.",
                            ));
                        }
                        record.view.phase = FileEntryPhase::Completed;
                        record.view.result = Some(result);
                        true
                    }
                    FileEntryOutcome::Rejected(detail) => {
                        record.view.phase = FileEntryPhase::Rejected;
                        record.view.detail = Some(safe_detail(&detail));
                        true
                    }
                    FileEntryOutcome::Uncertain(detail) => {
                        record.view.phase = FileEntryPhase::Unknown;
                        record.view.detail = Some(safe_detail(&detail));
                        false
                    }
                };
                // Result is durable before writer release or renderer acknowledgment.
                commit(self, session, &gate, &mut record)?;
                #[cfg(all(test, unix))]
                crash_campaign::boundary("result_committed")?;
                Ok(settled)
            }));
        let observed = match observed {
            Ok(observed) => observed,
            Err(panic) => {
                // The dispatch guard has unwound. This live token may only
                // report uncertainty; keeping it human-shareable after a
                // native thread panic would admit unrelated editor writes.
                let _ = self.finish_direct_chat_writer(session, &writer, false);
                std::panic::resume_unwind(panic);
            }
        };
        let settled = match observed {
            Ok(settled) => settled,
            Err(error) => {
                let _ = self.finish_direct_chat_writer(session, &writer, false);
                return Err(error);
            }
        };
        self.finish_direct_chat_writer(session, &writer, settled)?;
        #[cfg(all(test, unix))]
        crash_campaign::boundary("writer_released")?;
        // Release is independently durable in the original writer's receipt.
        // Do not overwrite the latest-copy head after releasing exclusion: a
        // newly admitted request may already have replaced that head.
        view(self, session, record).map(FileEntryReply::Observed)
    }

    /// Original lookup remains valid after navigation/restart; neither a fresh
    /// project revision nor a current filesystem observation changes its outcome.
    pub fn inspect_file_entry(
        &self,
        session: &CoreSession,
        project: Uuid,
        command: Uuid,
    ) -> Result<Option<FileEntryRecovery>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, project)?;
        load(self, project, command)?
            .map(|record| view(self, session, record))
            .transpose()
    }
    pub fn latest_file_entry(
        &self,
        session: &CoreSession,
        binding: &WorkingCopyBinding,
    ) -> Result<Option<FileEntryRecovery>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, binding.project_id)?;
        self.verify_working_copy(session, binding)?;
        latest(self, binding)?
            .map(|record| view(self, session, record))
            .transpose()
    }
}
#[cfg(all(test, unix))]
#[path = "file_operation_crash_tests.rs"]
mod crash_campaign;
fn view(
    service: &CoordinatorService,
    session: &CoreSession,
    mut record: Record,
) -> Result<FileEntryRecovery> {
    record.view.original_core_matches = record.core_instance == session.instance()
        && record.core_generation == session.generation();
    if !record.view.original_core_matches
        && matches!(
            record.view.phase,
            FileEntryPhase::Prepared | FileEntryPhase::Running
        )
    {
        record.view.phase = FileEntryPhase::Unknown;
        record.view.detail = Some("The original native file operation was interrupted. Inspect its paths; matching contents alone cannot release its write fence, and this request will not be replayed.".into());
    }
    if record.view.write_fence_retained
        && matches!(
            record.view.phase,
            FileEntryPhase::Completed | FileEntryPhase::Rejected
        )
    {
        if let Some(generation) = record.writer_generation {
            // Observation only: the original owner already released this exact
            // authenticated reservation. No saved record becomes a new writer.
            if service.native_file_writer_release_observed(
                record.view.request.command_id,
                record.view.request.project_id,
                generation,
                record.core_generation,
            )? {
                record.view.write_fence_retained = false;
            }
        }
    }
    Ok(record.view)
}
fn key(command: Uuid) -> String {
    format!("file.entry.v1.{command}")
}
fn latest_key(binding: &WorkingCopyBinding) -> Result<String> {
    Ok(format!(
        "file.entry.latest.v1.{}.{}",
        binding.project_id,
        digest(binding)?
    ))
}
fn authenticate(
    service: &CoordinatorService,
    key: &str,
    project: Uuid,
    revision: u64,
) -> Result<()> {
    if service
        .store
        .projection_revision_with_ownership(key)
        .map_err(persist)?
        != Some((revision, InventoryOwnership::project(project.to_string())))
    {
        return Err(invalid("File-operation ownership cannot be authenticated."));
    }
    Ok(())
}
fn load(service: &CoordinatorService, project: Uuid, command: Uuid) -> Result<Option<Record>> {
    if project.is_nil() || command.is_nil() {
        return Err(invalid("Original file request identity is required."));
    }
    // At most three immutable observations: prepared, running, outcome.
    // Writer release is authenticated independently and never appends here.
    // The global UUID prefix prevents cross-project reuse from looking unused.
    let ids = service
        .store
        .command_ids_with_prefix(&format!("file-entry:{command}:"), MAX_OBSERVATIONS + 1)
        .map_err(persist)?;
    if ids.len() > MAX_OBSERVATIONS {
        return Err(invalid("File-operation observation limit is inconsistent."));
    }
    let mut original: Option<Record> = None;
    for id in ids {
        let (primary, located_project, located_command, revision) = parse_locator(&id)?;
        if located_project != project || located_command != command {
            return Err(invalid("File request identity belongs to another project."));
        }
        let record = original_record(service, &primary, &id, project)?;
        if record.view.request.command_id != command
            || record.view.revision != revision
            || latest_key(&record.view.binding)? != primary
        {
            return Err(invalid(
                "File request locator does not match its authenticated evidence.",
            ));
        }
        if let Some(previous) = &original {
            if revision != previous.view.revision + 1
                || record.request_digest != previous.request_digest
                || record.view.binding != previous.view.binding
            {
                return Err(invalid("File-operation observations are inconsistent."));
            }
        } else if revision != 1 {
            return Err(invalid("Original file intent is missing."));
        }
        original = Some(record);
    }
    let projection = service
        .store
        .load_projection(&key(command))
        .map_err(persist)?;
    match (original, projection) {
        (None, None) => {
            if service.native_file_original_retained(command)? {
                return Err(invalid("The original native file owner is retained but its file evidence is missing; recovery is required and this request cannot be declared unused."));
            }
            Ok(None)
        },
        (Some(record), Some(projection)) => {
            authenticate(service, &key(command), project, projection.revision)?;
            if projection.revision != record.view.revision || projection.value != serde_json::to_value(&record).map_err(persist)? { return Err(invalid("File-operation head is missing or rolled back; the original request will not execute again.")); }
            Ok(Some(record))
        }
        _ => Err(invalid("File-operation head or immutable evidence is missing; the original request will not execute again.")),
    }
}
fn latest(service: &CoordinatorService, binding: &WorkingCopyBinding) -> Result<Option<Record>> {
    let key = latest_key(binding)?;
    let latest = service.store.latest_command_id(&key).map_err(persist)?;
    let projection = service.store.load_projection(&key).map_err(persist)?;
    let (id, projection) =
        match (latest, projection) {
            (None, None) => return Ok(None),
            (Some(id), Some(projection)) => (id, projection),
            _ => return Err(invalid(
                "The latest file recovery record is missing; new file changes remain unavailable.",
            )),
        };
    authenticate(service, &key, binding.project_id, projection.revision)?;
    let proof = service
        .store
        .authenticated_command_projection(&key, &id)
        .map_err(persist)?
        .ok_or_else(|| invalid("Original file recovery proof is missing."))?;
    if proof.result.revision != projection.revision || proof.projection != projection.value {
        return Err(invalid("The latest file recovery record was rolled back."));
    }
    let original = original_record(service, &key, &id, binding.project_id)?;
    let record = load(
        service,
        binding.project_id,
        original.view.request.command_id,
    )?
    .ok_or_else(|| invalid("Original file request is missing."))?;
    if record.view.binding != *binding {
        return Err(invalid("File recovery binding changed."));
    }
    Ok(Some(record))
}
fn parse_locator(id: &str) -> Result<(String, Uuid, Uuid, u64)> {
    let fields: Vec<_> = id.split(':').collect();
    if fields.len() != 5
        || fields[0] != "file-entry"
        || fields[3].len() != 64
        || !fields[3]
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err(invalid("File request locator is invalid."));
    }
    let command = Uuid::parse_str(fields[1]).map_err(persist)?;
    let project = Uuid::parse_str(fields[2]).map_err(persist)?;
    let revision = fields[4].parse::<u64>().map_err(persist)?;
    if !(1..=MAX_OBSERVATIONS as u64).contains(&revision) || command.is_nil() || project.is_nil() {
        return Err(invalid("File request locator revision is invalid."));
    }
    Ok((
        format!("file.entry.latest.v1.{project}.{}", fields[3]),
        project,
        command,
        revision,
    ))
}
fn original_record(
    service: &CoordinatorService,
    primary: &str,
    id: &str,
    project: Uuid,
) -> Result<Record> {
    let proof = service
        .store
        .authenticated_command_projection(primary, id)
        .map_err(persist)?
        .ok_or_else(|| invalid("Original file command is missing."))?;
    if proof.ownership != InventoryOwnership::project(project.to_string()) {
        return Err(invalid("Original file command belongs to another project."));
    }
    let record: Record = serde_json::from_value(proof.projection).map_err(persist)?;
    let (located, located_project, command, revision) = parse_locator(id)?;
    if record.format != 1
        || located != primary
        || located_project != project
        || record.view.request.project_id != project
        || record.view.binding.project_id != project
        || record.view.request.command_id != command
        || record.view.revision != revision
        || record.view.execution_available
        || record.request_digest != digest(&record.view.request)?
        || latest_key(&record.view.binding)? != primary
    {
        return Err(invalid("Original file evidence is inconsistent."));
    }
    Ok(record)
}
fn commit(
    service: &CoordinatorService,
    session: &CoreSession,
    gate: &DispatchGuard<'_>,
    record: &mut Record,
) -> Result<()> {
    let core = working_copy::check_session(service, session)?;
    let project = record.view.request.project_id;
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    if lifecycle.generation != record.lifecycle_generation
        || record.core_instance != session.instance()
        || record.core_generation != session.generation()
    {
        return Err(invalid("File-operation authority changed."));
    }
    let latest_key = latest_key(&record.view.binding)?;
    let previous = service
        .store
        .load_projection(&latest_key)
        .map_err(persist)?;
    let immutable = service
        .store
        .latest_command_id(&latest_key)
        .map_err(persist)?;
    match (&previous, immutable) {
        (Some(previous), Some(id)) => {
            authenticate(service, &latest_key, project, previous.revision)?;
            let proof = service
                .store
                .authenticated_command_projection(&latest_key, &id)
                .map_err(persist)?
                .ok_or_else(|| invalid("Original file head proof is missing."))?;
            if proof.ownership != InventoryOwnership::project(project.to_string())
                || proof.result.revision != previous.revision
                || proof.projection != previous.value
            {
                return Err(invalid("File-operation head changed before persistence."));
            }
            if record.view.revision > 0 {
                let prior: Record = serde_json::from_value(proof.projection).map_err(persist)?;
                if prior.view.request.command_id != record.view.request.command_id
                    || prior.view.revision != record.view.revision
                    || prior.request_digest != record.request_digest
                    || prior.view.binding != record.view.binding
                    || prior.core_instance != record.core_instance
                    || prior.core_generation != record.core_generation
                {
                    return Err(invalid("Original file-operation head changed."));
                }
            }
        }
        (None, None) if record.view.revision == 0 => {}
        _ => {
            return Err(invalid(
                "File-operation history is missing; no effect will be replayed.",
            ))
        }
    }
    let mut next = record.clone();
    next.view.revision += 1;
    if next.view.revision > MAX_OBSERVATIONS as u64 {
        return Err(invalid("File-operation observation limit is exhausted."));
    }
    let mut inventory = CommitInventory::project(&project.to_string(), 1);
    inventory.companions.insert(
        key(record.view.request.command_id),
        InventoryAttribution::project(project.to_string()),
    );
    service.store.commit_with_inventory_with_dispatch(
        gate, &latest_key, previous.map_or(0, |p| p.revision),
        &format!("file-entry:{}:{}:{}:{}", record.view.request.command_id, project, digest(&record.view.binding)?, next.view.revision),
        &serde_json::to_value(&next).map_err(persist)?,
        &[NewEvent::new(project.to_string(), "fileEntryOperation", serde_json::json!({"commandId":record.view.request.command_id,"revision":next.view.revision,"phase":next.view.phase,"writeFenceRetained":next.view.write_fence_retained}))],
        &[ProjectionUpdate { key: key(record.view.request.command_id), expected_revision: record.view.revision, value: serde_json::to_value(&next).map_err(persist)? }],
        &[ProjectionGuard { key: crate::execution::KEY.into(), expected_revision: core }, lifecycle.projection_guard], &inventory,
    ).map_err(persist)?;
    *record = next;
    Ok(())
}
fn validate_request(request: &FileEntryRequest) -> Result<()> {
    if request.project_id.is_nil()
        || request.command_id.is_nil()
        || request
            .requested_binding
            .as_ref()
            .is_some_and(|b| b.project_id != request.project_id)
    {
        return Err(invalid("File request scope is invalid."));
    }
    for path in std::iter::once(request.operation.path()).chain(request.operation.destination()) {
        if path.is_empty()
            || path.len() > 4096
            || path.contains('\0')
            || Path::new(path)
                .components()
                .any(|p| !matches!(p, Component::Normal(name) if name != ".git"))
        {
            return Err(invalid(
                "Use a relative project path without parent traversal or Git internals.",
            ));
        }
    }
    match &request.operation {
        FileEntryOperation::Rename {
            expected_version, ..
        }
        | FileEntryOperation::Trash {
            expected_version, ..
        } if expected_version.is_empty() || expected_version.len() > 128 => {
            return Err(invalid("Original file version is required."))
        }
        _ => {}
    }
    Ok(())
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
fn safe_detail(detail: &str) -> String {
    codeswitch_storage::redact_text(detail)
        .chars()
        .take(2048)
        .collect()
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn invalid(message: &str) -> Error {
    Error::Permission(message.into())
}

#[cfg(test)]
#[path = "file_operations_tests.rs"]
mod tests;
