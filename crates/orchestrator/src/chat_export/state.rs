use super::types::*;
use crate::{
    execution::CoreSession, project_lifecycle::*, service::CoordinatorService, working_copy, Error,
    Result,
};
use codeswitch_storage::{
    CommitInventory, DispatchGuard, InventoryAttribution, InventoryOwnership, NewEvent,
    ProjectionGuard, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(super) const FORMAT: &str = "codeswitchos.ordinary-history.v1";
pub(super) const PROJECT_FORMAT_V2: &str = "codeswitchos.project-evidence.v2";
pub(super) const PROJECT_FORMAT: &str = "codeswitchos.project-evidence.v3";
pub(super) fn portable_format(version: u32) -> Result<&'static str> {
    match version {
        1 => Ok(FORMAT),
        2 => Ok(PROJECT_FORMAT_V2),
        3 => Ok(PROJECT_FORMAT),
        4 => Ok(super::checkpoints::SELECTED_FORMAT),
        5 => Ok(super::memory::SELECTED_FORMAT),
        _ => Err(invalid("Unsupported export version.")),
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Owner {
    pub id: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    pub format: u32,
    pub operation_id: Uuid,
    pub revision: u64,
    pub creation_digest: String,
    pub owner: Owner,
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub kind: ArchiveExportKind,
    pub state: ArchiveExportPhase,
    pub through_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<super::checkpoints::ArchiveExportCheckpointSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<super::memory::ArchiveExportMemorySelection>,
    pub coverage: Vec<ArchiveExportCoverage>,
    pub omissions: Vec<String>,
    pub selection: Option<ArchiveExportPreviewSeal>,
    pub file_name: Option<String>,
    // Native-only path/identity description is an audit, never restoration authority.
    pub destination: Option<serde_json::Value>,
    pub final_seal_intent: Option<ArchiveExportSaveSeal>,
    pub action_digest: Option<String>,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Progress {
    pub format: u32,
    pub operation_id: Uuid,
    pub owner_id: Uuid,
    pub complete: bool,
    pub view: ArchiveExportProgress,
}

/// Native-only once-issued worker. Restored records or renderer inputs cannot
/// construct a worker or cause preview/save work to be replayed.
pub struct ArchiveExportWork {
    pub(super) operation_id: Uuid,
    pub(super) owner_id: Uuid,
    pub(super) project_id: Uuid,
    pub(super) core_instance: Uuid,
    pub(super) core_generation: u64,
}
impl ArchiveExportWork {
    pub fn operation_id(&self) -> Uuid {
        self.operation_id
    }
    pub fn project_id(&self) -> Uuid {
        self.project_id
    }
}
pub struct ArchiveExportPrepared {
    pub operation: ArchiveExportOperation,
    pub work: Option<ArchiveExportWork>,
}
/// A short native effect fence. Hold only around a bounded write or final seal;
/// never around a chooser, worker wait, or whole-project traversal.
pub struct ArchiveExportEffectGuard<'a> {
    _gate: DispatchGuard<'a>,
}

impl CoordinatorService {
    pub fn chat_export_context(
        &self,
        session: &CoreSession,
        request: &ArchiveExportContextRequest,
    ) -> Result<ArchiveExportContext> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        if request.project_id.is_nil()
            || !self
                .project_catalog(session)?
                .projects
                .iter()
                .any(|project| project.id == request.project_id.to_string())
        {
            return Err(invalid("The export project is not registered."));
        }
        let lifecycle = project_lifecycle_snapshot(&self.store, request.project_id)?;
        let (domain_coverage, omissions) = coverage();
        Ok(ArchiveExportContext {
            project_id: request.project_id,
            lifecycle_generation: lifecycle.generation,
            available: lifecycle.state == ProjectLifecycleState::Active,
            domain_coverage,
            omissions,
            execution_available: false,
        })
    }

    /// Live bounded discovery. UUID ordering is not insertion ordering: refresh
    /// with no cursor to see operations inserted behind a previous range cursor.
    /// Inspecting a recovered operation never recreates its native worker.
    pub fn list_chat_exports(
        &self,
        session: &CoreSession,
        request: &ArchiveExportListRequest,
    ) -> Result<ArchiveExportList> {
        if request.project_id.is_nil()
            || !(1..=16).contains(&request.limit)
            || request.after_operation_id.is_some() && request.through_operation_id.is_none()
        {
            return Err(invalid(
                "Choose a project and between one and 16 export operations.",
            ));
        }
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        let lifecycle = project_lifecycle_snapshot(&self.store, request.project_id)?;
        let prefix = listing_prefix(request.project_id);
        let after = request
            .after_operation_id
            .map(|id| listing_key(request.project_id, id));
        let through = request
            .through_operation_id
            .map(|id| listing_key(request.project_id, id));
        let page = self
            .store
            .projection_keys_page(&prefix, after.as_deref(), through.as_deref(), request.limit)
            .map_err(persist)?;
        let mut operations = vec![];
        let mut next = request.after_operation_id;
        for key in page.keys {
            let id = key
                .strip_prefix(&prefix)
                .ok_or_else(|| invalid("Export listing identity changed."))?
                .parse::<Uuid>()
                .map_err(persist)?;
            if self
                .store
                .projection_revision_with_ownership(&key)
                .map_err(persist)?
                != Some((
                    1,
                    InventoryOwnership::project(request.project_id.to_string()),
                ))
            {
                return Err(invalid("Export listing attribution is inconsistent."));
            }
            let index = self
                .store
                .load_projection(&key)
                .map_err(persist)?
                .ok_or_else(|| invalid("Export listing disappeared."))?;
            let record = load(self, id)?
                .ok_or_else(|| invalid("The original listed export intent is unavailable."))?;
            if record.project_id != request.project_id
                || index.value
                    != json!({"format":1,"projectId":record.project_id,"operationId":id,"creationDigest":record.creation_digest})
            {
                return Err(invalid("The original listed export selection changed."));
            }
            let progress = load_progress(self, &record)?;
            operations.push(observed_view(&record, progress.view, session));
            next = Some(id);
        }
        let upper = page
            .upper_bound
            .map(|key| {
                key.strip_prefix(&prefix)
                    .ok_or_else(|| invalid("Export listing boundary changed."))?
                    .parse::<Uuid>()
                    .map_err(persist)
            })
            .transpose()?;
        Ok(ArchiveExportList {
            project_id: request.project_id,
            lifecycle_generation: lifecycle.generation,
            operations,
            next_operation_id: next,
            through_operation_id: upper,
            has_more: page.has_more,
            execution_available: false,
        })
    }
    pub fn prepare_chat_export_preview(
        &self,
        session: &CoreSession,
        request: &ArchiveExportPreviewRequest,
    ) -> Result<ArchiveExportPrepared> {
        validate_create(
            request.request_id,
            request.expected_revision,
            request.project_id,
        )?;
        let requested_digest = digest(request)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        if let Some(record) = load(self, request.request_id)? {
            return duplicate(self, session, record, &requested_digest);
        }
        let lifecycle = active_project_fence(&self.store, request.project_id)?;
        if lifecycle.generation != request.expected_lifecycle_generation {
            return Err(invalid("The selected project lifecycle changed."));
        }
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|project| project.id == request.project_id.to_string())
        {
            return Err(invalid("The export project is not registered."));
        }
        let through = self.store.event_sequence_watermark().map_err(persist)?;
        let (coverage, omissions) = coverage();
        let record = Record {
            format: 3,
            operation_id: request.request_id,
            revision: 1,
            creation_digest: requested_digest,
            owner: Owner {
                id: Uuid::new_v4(),
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            project_id: request.project_id,
            lifecycle_generation: lifecycle.generation,
            kind: ArchiveExportKind::Preview,
            state: ArchiveExportPhase::Preparing,
            through_sequence: through,
            checkpoints: None,
            memory: None,
            coverage,
            omissions,
            selection: None,
            file_name: None,
            destination: None,
            final_seal_intent: None,
            action_digest: None,
        };
        create(self, &gate, core, lifecycle.projection_guard, record)
    }

    pub fn prepare_chat_export_save_with_blobs(
        &self,
        session: &CoreSession,
        blobs: &codeswitch_storage::BlobStore,
        request: &ArchiveExportSaveRequest,
    ) -> Result<ArchiveExportPrepared> {
        self.prepare_chat_export_save_inner(session, Some(blobs), request)
    }
    pub fn prepare_chat_export_save(
        &self,
        session: &CoreSession,
        request: &ArchiveExportSaveRequest,
    ) -> Result<ArchiveExportPrepared> {
        self.prepare_chat_export_save_inner(session, None, request)
    }
    fn prepare_chat_export_save_inner(
        &self,
        session: &CoreSession,
        blobs: Option<&codeswitch_storage::BlobStore>,
        request: &ArchiveExportSaveRequest,
    ) -> Result<ArchiveExportPrepared> {
        validate_create(
            request.request_id,
            request.expected_revision,
            request.project_id,
        )?;
        if request.preview_operation_id.is_nil()
            || request.expected_preview_revision == 0
            || !valid_hash(&request.preview_digest)
        {
            return Err(invalid("A completed original preview is required."));
        }
        let requested_digest = digest(request)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        if let Some(record) = load(self, request.request_id)? {
            return duplicate(self, session, record, &requested_digest);
        }
        let lifecycle = active_project_fence(&self.store, request.project_id)?;
        if lifecycle.generation != request.expected_lifecycle_generation {
            return Err(invalid("The selected project lifecycle changed."));
        }
        let preview = load(self, request.preview_operation_id)?
            .ok_or_else(|| invalid("The original completed preview is unavailable."))?;
        let ArchiveExportPhase::Ready { seal } = &preview.state else {
            return Err(invalid("Only a completed preview can enable Save."));
        };
        validate_seal(seal)?;
        if preview.kind != ArchiveExportKind::Preview
            || preview.revision != request.expected_preview_revision
            || preview.project_id != request.project_id
            || preview.lifecycle_generation != lifecycle.generation
            || seal.preview_digest != request.preview_digest
        {
            return Err(invalid("The exact preview or project selection changed."));
        }
        let progress = load_progress(self, &preview)?;
        if !progress.complete
            || progress.view.totals != seal.totals
            || progress.view.evidence_digest != seal.evidence_digest
        {
            return Err(invalid("The completed preview proof is inconsistent."));
        }
        if preview.format == 4 {
            let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
            super::checkpoints::rows(self, &gate, &preview)?;
            budget.check().map_err(persist)?;
        }
        if preview.format == 5 {
            let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
            super::memory::recheck(
                self,
                &gate,
                session,
                blobs.ok_or_else(|| invalid("Memory export requires its actual source reader."))?,
                &preview,
                &budget,
            )?;
        }
        let record = Record {
            format: preview.format,
            operation_id: request.request_id,
            revision: 1,
            creation_digest: requested_digest,
            owner: Owner {
                id: Uuid::new_v4(),
                core_instance: session.instance(),
                core_generation: session.generation(),
            },
            project_id: request.project_id,
            lifecycle_generation: lifecycle.generation,
            kind: ArchiveExportKind::Save,
            state: ArchiveExportPhase::ChoosingDestination,
            through_sequence: seal.through_sequence,
            checkpoints: seal.checkpoints.clone(),
            memory: seal.memory.clone(),
            coverage: seal.domain_coverage.clone(),
            omissions: seal.omissions.clone(),
            selection: Some(seal.as_ref().clone()),
            file_name: None,
            destination: None,
            final_seal_intent: None,
            action_digest: None,
        };
        // Intent is durable before a chooser is opened or any output is created.
        create(self, &gate, core, lifecycle.projection_guard, record)
    }

    pub fn inspect_chat_export(
        &self,
        session: &CoreSession,
        request: &ArchiveExportInspectRequest,
    ) -> Result<Option<ArchiveExportOperation>> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        working_copy::check_session(self, session)?;
        let Some(record) = load(self, request.operation_id)? else {
            return Ok(None);
        };
        if record.project_id != request.project_id {
            return Err(invalid("The export belongs to another project."));
        }
        let progress = load_progress(self, &record)?;
        Ok(Some(observed_view(&record, progress.view, session)))
    }

    pub fn cancel_chat_export(
        &self,
        session: &CoreSession,
        request: &ArchiveExportCancelRequest,
    ) -> Result<ArchiveExportOperation> {
        if request.request_id.is_nil()
            || request.operation_id.is_nil()
            || request.project_id.is_nil()
            || request.expected_revision == 0
        {
            return Err(invalid("An exact export cancellation is required."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        let command = format!(
            "chat-export-cancel:{}:{}",
            request.operation_id, request.request_id
        );
        let action = digest(request)?;
        let mut record = load(self, request.operation_id)?
            .ok_or_else(|| invalid("The export operation is unavailable."))?;
        if record.project_id != request.project_id {
            return Err(invalid("The export belongs to another project."));
        }
        if let Some(original) = self
            .store
            .authenticated_command_projection(&key(record.operation_id), &command)
            .map_err(persist)?
        {
            if original.ownership != InventoryOwnership::project(record.project_id.to_string())
                || original.result.revision > record.revision
            {
                return Err(invalid("The original cancellation receipt changed."));
            }
            let prior: Record = serde_json::from_value(original.projection).map_err(persist)?;
            if prior.action_digest.as_deref() != Some(&action) {
                return Err(invalid(
                    "This cancellation request already names different input.",
                ));
            }
            return Ok(view(&record, load_progress(self, &record)?.view));
        }
        if record.revision != request.expected_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: record.revision,
            });
        }
        let lifecycle = project_lifecycle_snapshot(&self.store, record.project_id)?;
        if lifecycle.generation != record.lifecycle_generation {
            return Err(invalid(
                "The original export lifecycle changed; inspect its interrupted outcome.",
            ));
        }
        let mut progress = load_progress(self, &record)?;
        if matches!(
            record.state,
            ArchiveExportPhase::Saved { .. }
                | ArchiveExportPhase::Cancelled { .. }
                | ArchiveExportPhase::Failed { .. }
                | ArchiveExportPhase::Interrupted { .. }
        ) {
            // Even a settled no-op binds its exact cancellation request. A
            // later reuse of the request ID cannot silently name other input.
            record.action_digest = Some(action);
            progress.view.revision = progress
                .view
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Export progress revision exhausted."))?;
            update_control(
                self,
                &gate,
                core,
                lifecycle.projection_guard,
                &mut record,
                &command,
                Some(&progress),
            )?;
            return Ok(view(&record, load_progress(self, &record)?.view));
        }
        record.state = if record.owner.core_instance != session.instance()
            || record.owner.core_generation != session.generation()
        {
            ArchiveExportPhase::Interrupted {
                reason: "The original native export owner is unavailable. No output was replayed."
                    .into(),
                partial: record.destination.is_some(),
            }
        } else if record.kind == ArchiveExportKind::Preview
            && matches!(record.state, ArchiveExportPhase::Ready { .. })
        {
            ArchiveExportPhase::Cancelled { partial: false }
        } else {
            ArchiveExportPhase::CancelRequested
        };
        record.action_digest = Some(action);
        let terminal_progress = if in_progress(&record.state) {
            None
        } else {
            progress.view.revision = progress
                .view
                .revision
                .checked_add(1)
                .ok_or_else(|| invalid("Export progress revision exhausted."))?;
            Some(&progress)
        };
        update_control(
            self,
            &gate,
            core,
            lifecycle.projection_guard,
            &mut record,
            &command,
            terminal_progress,
        )?;
        Ok(view(&record, load_progress(self, &record)?.view))
    }

    pub fn lock_chat_export_effect<'a>(
        &'a self,
        session: &CoreSession,
        work: &ArchiveExportWork,
    ) -> Result<ArchiveExportEffectGuard<'a>> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (record, _, _, _) = checked_work(self, session, work)?;
        if record.kind != ArchiveExportKind::Save
            || record.state != ArchiveExportPhase::Writing
            || record.final_seal_intent.is_some()
        {
            return Err(invalid("The original export output owner is not writable."));
        }
        Ok(ArchiveExportEffectGuard { _gate: gate })
    }
}

pub(super) fn checked_work(
    service: &CoordinatorService,
    session: &CoreSession,
    work: &ArchiveExportWork,
) -> Result<(Record, Progress, u64, ProjectionGuard)> {
    let core = working_copy::check_session(service, session)?;
    let record = load(service, work.operation_id)?
        .ok_or_else(|| invalid("The original export operation is unavailable."))?;
    if record.owner.id != work.owner_id
        || record.project_id != work.project_id
        || record.owner.core_instance != work.core_instance
        || record.owner.core_generation != work.core_generation
        || work.core_instance != session.instance()
        || work.core_generation != session.generation()
        || !matches!(
            record.state,
            ArchiveExportPhase::Preparing
                | ArchiveExportPhase::ChoosingDestination
                | ArchiveExportPhase::Writing
        )
    {
        return Err(invalid(
            "The original export owner has stopped, changed, or is unavailable.",
        ));
    }
    let lifecycle = active_project_fence(&service.store, record.project_id)?;
    if lifecycle.generation != record.lifecycle_generation {
        return Err(invalid("The export project lifecycle changed."));
    }
    let progress = load_progress(service, &record)?;
    Ok((record, progress, core, lifecycle.projection_guard))
}
pub(super) fn load(service: &CoordinatorService, id: Uuid) -> Result<Option<Record>> {
    if id.is_nil() {
        return Err(invalid("The export operation identity is missing."));
    }
    let latest = service
        .store
        .authenticated_latest_projection(&key(id))
        .map_err(persist)?;
    let first = service
        .store
        .authenticated_command_projection(&key(id), &create_command(id))
        .map_err(persist)?;
    let (latest, original) = match (latest, first) {
        (None, None) => return Ok(None),
        (Some(latest), Some(original)) => (latest, original),
        _ => {
            return Err(invalid(
                "The original export intent or latest control is missing.",
            ))
        }
    };
    let ownership = latest.ownership;
    let head = codeswitch_storage::Projection {
        value: latest.projection,
        revision: latest.result.revision,
    };
    let record: Record = serde_json::from_value(head.value).map_err(persist)?;
    if ![1, 2, 3, 4, 5].contains(&record.format)
        || record.operation_id != id
        || record.revision != head.revision
        || record.project_id.is_nil()
        || !valid_hash(&record.creation_digest)
        || record.owner.id.is_nil()
        || record.owner.core_instance.is_nil()
        || record.through_sequence > i64::MAX as u64
    {
        return Err(invalid("Export metadata is inconsistent."));
    }
    if ownership != InventoryOwnership::project(record.project_id.to_string())
        || original.ownership != ownership
        || original.result.revision != 1
    {
        return Err(invalid(
            "Export ownership or original revision is inconsistent.",
        ));
    }
    let first: Record = serde_json::from_value(original.projection).map_err(persist)?;
    if first.format != record.format
        || first.operation_id != id
        || first.creation_digest != record.creation_digest
        || first.project_id != record.project_id
        || first.lifecycle_generation != record.lifecycle_generation
        || digest(&first.owner)? != digest(&record.owner)?
        || first.kind != record.kind
        || first.checkpoints != record.checkpoints
        || first.memory != record.memory
        || first.through_sequence != record.through_sequence
        || first.coverage != record.coverage
        || first.omissions != record.omissions
        || first.selection != record.selection
    {
        return Err(invalid("The original export selection changed."));
    }
    match (&record.checkpoints, record.format) {
        (Some(selection), 4) => super::checkpoints::validate_selection(selection)?,
        (None, 1..=3 | 5) => {}
        _ => return Err(invalid("The original selected checkpoint format changed.")),
    }
    super::memory::validate_record(&record)?;
    let expected_format = portable_format(record.format)?;
    for seal in record.selection.iter().chain(match &record.state {
        ArchiveExportPhase::Ready { seal } => Some(seal.as_ref()),
        _ => None,
    }) {
        validate_seal(seal)?;
        if seal.format != expected_format
            || seal.checkpoints != record.checkpoints
            || seal.memory != record.memory
        {
            return Err(invalid("The original export format changed."));
        }
    }
    Ok(Some(record))
}
pub(super) fn load_progress(service: &CoordinatorService, record: &Record) -> Result<Progress> {
    let key = progress_key(record.operation_id);
    let head = service
        .store
        .load_projection(&key)
        .map_err(persist)?
        .ok_or_else(|| invalid("Export progress is unavailable."))?;
    if service
        .store
        .projection_revision_with_ownership(&key)
        .map_err(persist)?
        != Some((
            head.revision,
            InventoryOwnership::project(record.project_id.to_string()),
        ))
    {
        return Err(invalid("Export progress ownership is inconsistent."));
    }
    let progress: Progress = serde_json::from_value(head.value).map_err(persist)?;
    if progress.format != 1
        || progress.operation_id != record.operation_id
        || progress.owner_id != record.owner.id
        || progress.view.revision != head.revision
        || progress.view.after_sequence > record.through_sequence
        || !valid_hash(&progress.view.evidence_digest)
    {
        return Err(invalid("Export progress is inconsistent."));
    }
    super::checkpoints::validate_progress(record, &progress.view)?;
    super::memory::validate_progress(record, &progress.view)?;
    if progress.complete
        && !super::memory::complete(record.memory.as_ref(), progress.view.memory.as_ref())
    {
        return Err(invalid("Original memory completion changed."));
    }
    if progress.complete
        && record.checkpoints.as_ref().is_some_and(|s| {
            progress
                .view
                .checkpoints
                .as_ref()
                .is_none_or(|p| p.after_index != s.count)
        })
    {
        return Err(invalid(
            "Original selected checkpoint completion is inconsistent.",
        ));
    }
    if in_progress(&record.state) {
        let maintenance = format!(
            "ordinary-chat.export-progress-receipt.v1:{}",
            record.operation_id
        );
        match service
            .store
            .authenticated_latest_projection(&maintenance)
            .map_err(persist)?
        {
            Some(latest) => {
                if latest.ownership != InventoryOwnership::project(record.project_id.to_string())
                    || latest.projection
                        != json!({"format":1,"operationId":record.operation_id,"progressRevision":progress.view.revision,"progressSha256":digest(&progress)?})
                {
                    return Err(invalid("Original export progress receipt changed."));
                }
                let bound = service
                    .store
                    .authenticated_projection_from_latest_primary(&maintenance, &key)
                    .map_err(persist)?;
                if bound.projection().revision != head.revision
                    || bound.projection().value != json!(progress)
                {
                    return Err(invalid("Original export progress anchor changed."));
                }
            }
            None => {
                // No successful chunk receipt exists: only the complete exact
                // initial companion from the immutable create input is valid.
                if progress.complete
                    || progress.view.revision != 1
                    || progress.view.after_sequence != 0
                    || progress.view.totals != ArchiveExportTotals::default()
                    || progress.view.evidence_digest != initial_digest(record)?
                    || progress.view.written_bytes != 0
                    || progress.view.part_count != 0
                    || progress.view.retained_blob_files != 0
                    || progress.view.memory
                        != record
                            .memory
                            .as_ref()
                            .map(|_| super::memory::initial_progress())
                    || progress.view.checkpoints
                        != record
                            .checkpoints
                            .as_ref()
                            .map(|_| super::checkpoints::initial_progress())
                {
                    return Err(invalid("Original initial export progress changed."));
                }
            }
        }
    } else {
        let bound = service
            .store
            .authenticated_projection_from_latest_primary(&self::key(record.operation_id), &key)
            .map_err(persist)?;
        if bound.projection().revision != head.revision
            || bound.projection().value != json!(progress)
        {
            return Err(invalid("Original terminal export progress changed."));
        }
    }
    Ok(progress)
}
pub(super) fn create(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: u64,
    lifecycle: ProjectionGuard,
    record: Record,
) -> Result<ArchiveExportPrepared> {
    create_with_pages(service, gate, core, lifecycle, record, vec![])
}
pub(super) fn create_with_pages(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: u64,
    lifecycle: ProjectionGuard,
    record: Record,
    mut pages: Vec<ProjectionUpdate>,
) -> Result<ArchiveExportPrepared> {
    let progress = Progress {
        format: 1,
        operation_id: record.operation_id,
        owner_id: record.owner.id,
        complete: false,
        view: ArchiveExportProgress {
            revision: 1,
            after_sequence: 0,
            memory: record
                .memory
                .as_ref()
                .map(|_| super::memory::initial_progress()),
            checkpoints: record
                .checkpoints
                .as_ref()
                .map(|_| super::checkpoints::initial_progress()),
            totals: ArchiveExportTotals::default(),
            evidence_digest: initial_digest(&record)?,
            written_bytes: 0,
            part_count: 0,
            retained_blob_files: 0,
        },
    };
    let mut inventory = CommitInventory::project(&record.project_id.to_string(), 0);
    inventory.companions.insert(
        progress_key(record.operation_id),
        InventoryAttribution::project(record.project_id.to_string()),
    );
    inventory.companions.insert(
        listing_key(record.project_id, record.operation_id),
        InventoryAttribution::project(record.project_id.to_string()),
    );
    for page in &pages {
        if page.expected_revision != 0
            || inventory
                .companions
                .insert(
                    page.key.clone(),
                    InventoryAttribution::project(record.project_id.to_string()),
                )
                .is_some()
        {
            return Err(invalid("Selected checkpoint page identities changed."));
        }
    }
    pages.extend([ProjectionUpdate {
        key: progress_key(record.operation_id), expected_revision: 0, value: json!(progress),
    }, ProjectionUpdate {
        key: listing_key(record.project_id, record.operation_id), expected_revision: 0,
        value: json!({"format":1,"projectId":record.project_id,"operationId":record.operation_id,"creationDigest":record.creation_digest}),
    }]);
    service
        .store
        .commit_with_inventory_with_dispatch(
            gate,
            &key(record.operation_id),
            0,
            &create_command(record.operation_id),
            &json!(record),
            &[],
            &pages,
            &[
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: core,
                },
                lifecycle,
            ],
            &inventory,
        )
        .map_err(persist)?;
    let work = ArchiveExportWork {
        operation_id: record.operation_id,
        owner_id: record.owner.id,
        project_id: record.project_id,
        core_instance: record.owner.core_instance,
        core_generation: record.owner.core_generation,
    };
    Ok(ArchiveExportPrepared {
        operation: view(&record, progress.view),
        work: Some(work),
    })
}
pub(super) fn duplicate(
    service: &CoordinatorService,
    session: &CoreSession,
    record: Record,
    requested_digest: &str,
) -> Result<ArchiveExportPrepared> {
    if record.creation_digest != requested_digest {
        return Err(invalid(
            "This export request already names different input.",
        ));
    }
    Ok(ArchiveExportPrepared {
        operation: observed_view(&record, load_progress(service, &record)?.view, session),
        work: None,
    })
}
pub(super) fn view(record: &Record, progress: ArchiveExportProgress) -> ArchiveExportOperation {
    ArchiveExportOperation {
        operation_id: record.operation_id,
        control_revision: record.revision,
        project_id: record.project_id,
        lifecycle_generation: record.lifecycle_generation,
        operation_kind: record.kind,
        checkpoints: record.checkpoints.clone(),
        memory: record.memory.clone(),
        state: record.state.clone(),
        watermark: record.through_sequence,
        progress,
        domain_coverage: record.coverage.clone(),
        omissions: record.omissions.clone(),
        file_name: record.file_name.clone(),
        execution_available: false,
    }
}
pub(super) fn update_control(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    core: u64,
    lifecycle: ProjectionGuard,
    record: &mut Record,
    command: &str,
    progress: Option<&Progress>,
) -> Result<()> {
    let previous = record.revision;
    record.revision = previous
        .checked_add(1)
        .ok_or_else(|| invalid("Export revision exhausted."))?;
    let mut inventory = CommitInventory::project(&record.project_id.to_string(), 1);
    let mut updates = vec![];
    if let Some(progress) = progress {
        inventory.companions.insert(
            progress_key(record.operation_id),
            InventoryAttribution::project(record.project_id.to_string()),
        );
        updates.push(ProjectionUpdate {
            key: progress_key(record.operation_id),
            expected_revision: progress.view.revision - 1,
            value: json!(progress),
        });
    }
    service.store.commit_with_inventory_with_dispatch(gate,&key(record.operation_id),previous,command,&json!(record),&[NewEvent::new(record.project_id.to_string(),"ordinaryHistoryExportControl",json!({"format":1,"operationId":record.operation_id,"controlRevision":record.revision,"kind":record.kind,"state":record.state,"executionAvailable":false}))],&updates,&[ProjectionGuard{key:crate::execution::KEY.into(),expected_revision:core},lifecycle],&inventory).map_err(persist)?;
    Ok(())
}
pub(super) fn initial_digest(record: &Record) -> Result<String> {
    if record.format == 5 {
        return digest(
            &json!({"format":portable_format(5)?,"projectId":record.project_id,"lifecycleGeneration":record.lifecycle_generation,"throughSequence":record.through_sequence,"domainCoverage":record.coverage,"omissions":record.omissions,"memory":record.memory}),
        );
    }
    if record.format == 4 {
        return digest(
            &json!({"format":portable_format(record.format)?,"projectId":record.project_id,"lifecycleGeneration":record.lifecycle_generation,"throughSequence":record.through_sequence,"domainCoverage":record.coverage,"omissions":record.omissions,"checkpoints":record.checkpoints}),
        );
    }
    digest(
        &json!({"format":portable_format(record.format)?,"projectId":record.project_id,"lifecycleGeneration":record.lifecycle_generation,"throughSequence":record.through_sequence,"domainCoverage":record.coverage,"omissions":record.omissions}),
    )
}
pub(super) fn validate_seal(seal: &ArchiveExportPreviewSeal) -> Result<()> {
    if ![
        FORMAT,
        PROJECT_FORMAT_V2,
        PROJECT_FORMAT,
        super::checkpoints::SELECTED_FORMAT,
        super::memory::SELECTED_FORMAT,
    ]
    .contains(&seal.format.as_str())
        || seal.project_id.is_nil()
        || !valid_hash(&seal.evidence_digest)
        || !valid_hash(&seal.preview_digest)
    {
        return Err(invalid("The completed preview seal is invalid."));
    }
    match (&seal.checkpoints, seal.format.as_str()) {
        (Some(selection), super::checkpoints::SELECTED_FORMAT) => {
            super::checkpoints::validate_selection(selection)?
        }
        (None, FORMAT | PROJECT_FORMAT_V2 | PROJECT_FORMAT | super::memory::SELECTED_FORMAT) => {}
        _ => return Err(invalid("The selected checkpoint seal changed format.")),
    }
    match (&seal.memory, seal.format.as_str()) {
        (Some(s), super::memory::SELECTED_FORMAT) => super::memory::validate_selection(s)?,
        (
            None,
            FORMAT | PROJECT_FORMAT_V2 | PROJECT_FORMAT | super::checkpoints::SELECTED_FORMAT,
        ) => {}
        _ => return Err(invalid("Memory selection format changed.")),
    }
    let mut unsigned = seal.clone();
    unsigned.preview_digest.clear();
    if digest(&unsigned)? != seal.preview_digest {
        return Err(invalid("The completed preview digest changed."));
    }
    Ok(())
}
pub(super) fn coverage() -> (Vec<ArchiveExportCoverage>, Vec<String>) {
    (vec![
        ArchiveExportCoverage { domain:"ordinaryCanonicalHistory".into(), status:"selected".into(), reason:"Authenticated canonical ordinary-chat events through the fixed event boundary, including recovered journal snapshots.".into() },
        ArchiveExportCoverage { domain:"nativeFileOperation".into(), status:"selected".into(), reason:"Original native Explorer intent, start and result observations with authenticated project ownership.".into() },
        ArchiveExportCoverage { domain:"nativeCheckObservation".into(), status:"selected".into(), reason:"Original single-check native observations, frozen definitions/runtime identities and retained output references.".into() },
        ArchiveExportCoverage { domain:"nativeProcessObservation".into(), status:"selected".into(), reason:"Original native terminal/task launch and leader observations; no reconstructed shell transcripts.".into() },
        ArchiveExportCoverage { domain:"stagedLearningProposal".into(), status:"selected".into(), reason:"Original versioned user-staged memory and Skill proposals, authenticated candidate bodies when available, original source references and explicit omissions; no promotion or active-selection claim.".into() },
        ArchiveExportCoverage { domain:"otherProjectDomains".into(), status:"notIncluded".into(), reason:"Active memory selections and controls, checkpoints outside canonical chat, imported collections, editor saves, repository contents, credentials and executable grants are omitted.".into() },
    ], vec![
        "Only schema-1 events with authenticated exclusive project attribution in the selected domains are included. Missing/ambiguous legacy ownership, shared events and unsupported event versions are omitted; available candidates must authenticate against their original commands.".into(),
        "Raw provider bytes are included only when originally retained as permitted redacted evidence. Native observations include explicit content/output omissions and do not assert current file state or descendant settlement.".into(),
        "The fixed watermark excludes later events. Recovered journal snapshots retain their original omissions; unavailable evidence is never reconstructed.".into(),
        "This bundle grants no execution authority. Separately saved exports and backups remain outside project erasure.".into(),
    ])
}
pub(super) fn validate_create(id: Uuid, revision: u64, project: Uuid) -> Result<()> {
    if id.is_nil() || project.is_nil() || revision != 0 {
        Err(invalid(
            "A new export requires an exact request ID, project and revision zero.",
        ))
    } else {
        Ok(())
    }
}
fn in_progress(state: &ArchiveExportPhase) -> bool {
    matches!(
        state,
        ArchiveExportPhase::Preparing
            | ArchiveExportPhase::ChoosingDestination
            | ArchiveExportPhase::Writing
            | ArchiveExportPhase::CancelRequested
    )
}
pub(super) fn key(id: Uuid) -> String {
    format!("ordinary-chat.export.v1:{id}")
}
pub(super) fn progress_key(id: Uuid) -> String {
    format!("ordinary-chat.export-progress.v1:{id}")
}
pub(super) fn create_command(id: Uuid) -> String {
    format!("chat-export-create:{id}")
}
pub(super) fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persist)?)
    ))
}
pub(super) fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
pub(super) fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
pub(super) fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

fn listing_prefix(project: Uuid) -> String {
    format!("ordinary-chat.export-list.v1:{project}:")
}
fn listing_key(project: Uuid, id: Uuid) -> String {
    format!("{}{id}", listing_prefix(project))
}
fn observed_view(
    record: &Record,
    progress: ArchiveExportProgress,
    session: &CoreSession,
) -> ArchiveExportOperation {
    let mut operation = view(record, progress);
    if in_progress(&record.state)
        && (record.owner.core_instance != session.instance()
            || record.owner.core_generation != session.generation())
    {
        operation.state = ArchiveExportPhase::Interrupted {
            reason: "The original native export owner is unavailable. Its output is not replayed."
                .into(),
            partial: record.destination.is_some(),
        };
    }
    operation
}
