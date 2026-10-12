//! Explicit, bounded memory observations. Frozen pages are portable evidence;
//! neither an exported selection nor its receipt can restore a native owner.
use super::{state::*, types::*, ArchiveExportPrepared};
use crate::{
    execution::CoreSession, learning_evaluation::context, project_lifecycle::active_project_fence,
    service::CoordinatorService, working_copy, Result,
};
use codeswitch_storage::{
    BlobStore, DispatchGuard, InventoryOwnership, NativeMemoryCandidate, NativeNamespaceCurrent,
    NativeNamespaceSelection, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, VecDeque};
use uuid::Uuid;

pub const SELECTED_FORMAT: &str = "codeswitchos.project-evidence.v5";
const CODEC: &str = "codeswitchos.learning-memory.evidence.v1";
const MAX_CONTROLS: usize = 16;
const MAX_BYTES: u64 = 1024 * 1024;
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportMemorySelector {
    pub proposal: Uuid,
    pub original: Uuid,
    pub revision: u64,
    pub candidate: NativeMemoryCandidate,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportMemoryRequest {
    pub request_id: Uuid,
    pub expected_revision: u64,
    pub project_id: Uuid,
    pub expected_lifecycle_generation: u64,
    pub active_selection_revision: Option<u64>,
    pub controls: Vec<ArchiveExportMemorySelector>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportMemorySelection {
    pub preview_operation_id: Uuid,
    pub codec: String,
    pub count: u32,
    pub active_selection_revision: Option<u64>,
    pub controls: Vec<ArchiveExportMemorySelector>,
    pub normalized_bytes: u64,
    pub digest: String,
    pub max_selected: u32,
    pub max_normalized_bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportMemoryProgress {
    pub after_index: u32,
    pub normalized_bytes: u64,
    pub digest: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum Source {
    Active {
        selection_revision: u64,
    },
    HistoricalControl {
        selected: ArchiveExportMemorySelector,
        current_revision: u64,
        current_digest: String,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    format: u32,
    preview_operation_id: Uuid,
    project_id: Uuid,
    lifecycle_revision: u64,
    index: u32,
    source: Source,
    normalized: String,
}
pub struct ArchiveExportMemoryRow {
    pub index: u32,
    pub project_id: Uuid,
    pub source_digest: String,
    pub normalized: Vec<u8>,
}
fn page_key(id: Uuid, index: u32) -> String {
    format!("ordinary-chat.export-memory-selection.v1:{id}:{index:02}")
}
fn selectors(
    project: Uuid,
    active: Option<u64>,
    controls: &[ArchiveExportMemorySelector],
) -> Result<()> {
    let mut seen = BTreeSet::new();
    if active == Some(0) || active.is_none() && controls.is_empty() || controls.len() > MAX_CONTROLS
    {
        return Err(invalid(
            "Select an exact active revision or between one and sixteen control versions.",
        ));
    }
    for s in controls {
        if s.proposal.is_nil()
            || s.original.is_nil()
            || s.original.get_version_num() != 4
            || s.revision == 0
            || s.candidate.project_id != project
            || s.candidate.proposal_id != s.proposal
            || s.candidate.version == 0
            || !valid_hash(&s.candidate.candidate_digest)
            || !seen.insert((s.proposal, s.revision))
        {
            return Err(invalid(
                "The selected memory identities are invalid or repeated.",
            ));
        }
    }
    Ok(())
}
pub(super) fn initial_progress() -> ArchiveExportMemoryProgress {
    ArchiveExportMemoryProgress {
        after_index: 0,
        normalized_bytes: 0,
        digest: format!("{:x}", Sha256::digest(b"CodeSwitchOS/export-memory/v1\0")),
    }
}
pub(super) fn advance_row(
    p: &mut ArchiveExportMemoryProgress,
    row: &ArchiveExportMemoryRow,
) -> Result<()> {
    if p.after_index != row.index || row.normalized.is_empty() {
        return Err(invalid("Memory selection order changed."));
    }
    p.normalized_bytes = p
        .normalized_bytes
        .checked_add(row.normalized.len() as u64)
        .filter(|n| *n <= MAX_BYTES)
        .ok_or_else(|| invalid("Memory export exceeds its combined 1 MiB limit."))?;
    let mut h = Sha256::new();
    h.update(b"CodeSwitchOS/export-memory-row/v1\0");
    h.update(p.digest.as_bytes());
    h.update(row.index.to_be_bytes());
    h.update(row.source_digest.as_bytes());
    h.update((row.normalized.len() as u64).to_be_bytes());
    h.update(&row.normalized);
    p.digest = format!("{:x}", h.finalize());
    p.after_index += 1;
    Ok(())
}
pub(super) fn validate_selection(s: &ArchiveExportMemorySelection) -> Result<()> {
    let project = s
        .controls
        .first()
        .map(|v| v.candidate.project_id)
        .unwrap_or(Uuid::nil());
    selectors(project, s.active_selection_revision, &s.controls)?;
    if s.preview_operation_id.is_nil()
        || s.codec != CODEC
        || s.count != s.controls.len() as u32 + u32::from(s.active_selection_revision.is_some())
        || s.count == 0
        || s.count > 17
        || s.max_selected != 17
        || s.max_normalized_bytes != MAX_BYTES
        || s.normalized_bytes == 0
        || s.normalized_bytes > MAX_BYTES
        || !valid_hash(&s.digest)
    {
        return Err(invalid("Original memory selection is invalid."));
    }
    Ok(())
}
pub(super) fn validate_record(record: &Record) -> Result<()> {
    match &record.memory {
        Some(s) if record.format == 5 => {
            validate_selection(s)?;
            selectors(record.project_id, s.active_selection_revision, &s.controls)
        }
        None if record.format != 5 => Ok(()),
        _ => Err(invalid("Memory export format changed.")),
    }
}
pub(super) fn complete(
    s: Option<&ArchiveExportMemorySelection>,
    p: Option<&ArchiveExportMemoryProgress>,
) -> bool {
    match (s, p) {
        (None, None) => true,
        (Some(s), Some(p)) => {
            p.after_index == s.count
                && p.normalized_bytes == s.normalized_bytes
                && p.digest == s.digest
        }
        _ => false,
    }
}
pub(super) fn validate_progress(record: &Record, p: &ArchiveExportProgress) -> Result<()> {
    match (&record.memory, &p.memory) {
        (None, None) if record.format != 5 => Ok(()),
        (Some(s), Some(p)) if record.format == 5 => {
            validate_selection(s)?;
            if p.after_index > s.count
                || p.normalized_bytes > s.normalized_bytes
                || !valid_hash(&p.digest)
                || p.after_index == 0 && p != &initial_progress()
                || p.after_index == s.count && !complete(Some(s), Some(p))
            {
                return Err(invalid("Memory export progress changed."));
            }
            Ok(())
        }
        _ => Err(invalid("Memory export progress kind changed.")),
    }
}
fn current_control(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    proposal: Uuid,
) -> Result<(u64, String)> {
    let current = service
        .store
        .read_native_namespace_current_with_dispatch(
            gate,
            NativeNamespaceSelection::LearningMemoryControl { project, proposal },
        )
        .map_err(persist)?
        .ok_or_else(|| invalid("Current control provenance is unavailable."))?;
    Ok((current.revision, digest(&current.value)?))
}
fn normalized(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
    source: &Source,
    budget: &codeswitch_storage::EvidenceReadBudget<'_, '_>,
) -> Result<String> {
    let value = match source {
        Source::Active { selection_revision } => {
            let prepared =
                context::export_active_snapshot(service, gate, session, project, blobs, budget)?;
            if prepared.manifest().selection_revision != Some(*selection_revision) {
                return Err(invalid(
                    "The selected active learning revision changed or is unavailable.",
                ));
            }
            json!({"schema":CODEC,"projectId":project,"kind":"activeLearningSelection","manifest":prepared.manifest(),"includedContext":prepared.text(),"executionAvailable":false,"omissions":["This is the exact included learning text and source manifest, not a complete memory catalogue or an execution grant."]})
        }
        Source::HistoricalControl {
            selected,
            current_revision,
            current_digest,
        } => {
            let current = current_control(service, gate, project, selected.proposal)?;
            if current != (*current_revision, current_digest.clone()) {
                return Err(invalid("Memory controls changed since the preview."));
            }
            let record = service
                .store
                .read_learning_memory_control_original_with_dispatch(
                    gate,
                    project,
                    selected.proposal,
                    selected.original,
                )
                .map_err(persist)?
                .ok_or_else(|| invalid("The original selected memory control is unavailable."))?;
            let version = service
                .store
                .read_learning_memory_control_version_with_dispatch(
                    gate,
                    project,
                    selected.proposal,
                    selected.revision,
                )
                .map_err(persist)?;
            if record != version
                || record.revision != selected.revision
                || record.candidate != selected.candidate
            {
                return Err(invalid("The exact historical memory control changed."));
            }
            crate::learning::memory::authenticate_export_stage(service, gate, &record)?;
            json!({"schema":CODEC,"projectId":project,"kind":"historicalMemoryControl","record":record,"observedCurrentRevision":current_revision,"observedCurrentDigest":current_digest,"executionAvailable":false,"omissions":["This selected historical restriction does not assert that the item is active or currently included. Candidate text and supporting blobs are omitted; their authenticated original references are retained."]})
        }
    };
    let bytes = serde_json::to_vec(&value).map_err(persist)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("Selected memory output exceeds 1 MiB."));
    }
    codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
    String::from_utf8(bytes).map_err(persist)
}
fn row(page: &Page) -> Result<ArchiveExportMemoryRow> {
    Ok(ArchiveExportMemoryRow {
        index: page.index,
        project_id: page.project_id,
        source_digest: digest(&(page.lifecycle_revision, &page.source))?,
        normalized: page.normalized.as_bytes().to_vec(),
    })
}
impl CoordinatorService {
    pub fn prepare_memory_export_preview(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &ArchiveExportMemoryRequest,
    ) -> Result<ArchiveExportPrepared> {
        validate_create(
            request.request_id,
            request.expected_revision,
            request.project_id,
        )?;
        selectors(
            request.project_id,
            request.active_selection_revision,
            &request.controls,
        )?;
        let requested_digest = digest(&("selectedMemoryExportV5", request))?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        if let Some(record) = load(self, request.request_id)? {
            return duplicate(self, session, record, &requested_digest);
        }
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = active_project_fence(&self.store, request.project_id)?;
        if lifecycle.generation != request.expected_lifecycle_generation
            || !self
                .project_catalog(session)?
                .projects
                .iter()
                .any(|p| p.id == request.project_id.to_string())
        {
            return Err(invalid("Selected memory project or lifecycle changed."));
        }
        let mut sources = vec![];
        if let Some(revision) = request.active_selection_revision {
            sources.push(Source::Active {
                selection_revision: revision,
            });
        }
        for selected in &request.controls {
            let (current_revision, current_digest) =
                current_control(self, &gate, request.project_id, selected.proposal)?;
            sources.push(Source::HistoricalControl {
                selected: selected.clone(),
                current_revision,
                current_digest,
            });
        }
        let mut pages = vec![];
        let mut progress = initial_progress();
        for (index, source) in sources.into_iter().enumerate() {
            budget.check().map_err(persist)?;
            let normalized = normalized(
                self,
                &gate,
                session,
                blobs,
                request.project_id,
                &source,
                &budget,
            )?;
            let page = Page {
                format: 1,
                preview_operation_id: request.request_id,
                project_id: request.project_id,
                lifecycle_revision: lifecycle.projection_guard.expected_revision,
                index: index as u32,
                source,
                normalized,
            };
            advance_row(&mut progress, &row(&page)?)?;
            pages.push(page);
        }
        // Same-held-gate source reread also observes external source revocation/loss.
        for page in &pages {
            budget.check().map_err(persist)?;
            if normalized(
                self,
                &gate,
                session,
                blobs,
                request.project_id,
                &page.source,
                &budget,
            )? != page.normalized
            {
                return Err(invalid(
                    "Memory sources changed before preview publication.",
                ));
            }
        }
        let selection = ArchiveExportMemorySelection {
            preview_operation_id: request.request_id,
            codec: CODEC.into(),
            count: progress.after_index,
            active_selection_revision: request.active_selection_revision,
            controls: request.controls.clone(),
            normalized_bytes: progress.normalized_bytes,
            digest: progress.digest,
            max_selected: 17,
            max_normalized_bytes: MAX_BYTES,
        };
        validate_selection(&selection)?;
        let (mut coverage, mut omissions) = coverage();
        coverage.retain(|v| v.domain != "otherProjectDomains");
        coverage.push(ArchiveExportCoverage{domain:"selectedLearningMemory".into(),status:"selected".into(),reason:"One explicitly selected active revision and/or up to sixteen historical control versions; exact original lineage and explicit omissions, at most 1 MiB normalized evidence.".into()});
        omissions.push("Unselected memory controls, candidate bodies of historical controls, unselected checkpoints, repository contents and credentials are omitted. Exported active context is a historical observation and cannot restore inference or promotion authority.".into());
        let record = Record {
            format: 5,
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
            through_sequence: self.store.event_sequence_watermark().map_err(persist)?,
            checkpoints: None,
            memory: Some(selection),
            coverage,
            omissions,
            selection: None,
            file_name: None,
            destination: None,
            final_seal_intent: None,
            action_digest: None,
        };
        let updates = pages
            .into_iter()
            .map(|p| {
                Ok(ProjectionUpdate {
                    key: page_key(request.request_id, p.index),
                    expected_revision: 0,
                    value: serde_json::to_value(p).map_err(persist)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        budget.check().map_err(persist)?;
        drop(budget);
        create_with_pages(
            self,
            &gate,
            core,
            lifecycle.projection_guard,
            record,
            updates,
        )
    }
}
fn pages(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &Record,
) -> Result<Vec<Page>> {
    validate_record(record)?;
    let s = record
        .memory
        .as_ref()
        .ok_or_else(|| invalid("Memory selection unavailable."))?;
    let mut out = vec![];
    let mut progress = initial_progress();
    for index in 0..s.count {
        let proof = service
            .store
            .authenticated_projection_from_original_primary(
                gate,
                &key(s.preview_operation_id),
                &create_command(s.preview_operation_id),
                &page_key(s.preview_operation_id, index),
            )
            .map_err(persist)?;
        let parent: Record =
            serde_json::from_value(proof.original().projection.clone()).map_err(persist)?;
        if proof.original().ownership != InventoryOwnership::project(record.project_id.to_string())
            || proof.ownership() != &proof.original().ownership
            || proof.original().result.revision != 1
            || proof.projection().revision != 1
            || parent.format != 5
            || parent.kind != ArchiveExportKind::Preview
            || parent.operation_id != s.preview_operation_id
            || parent.project_id != record.project_id
            || parent.lifecycle_generation != record.lifecycle_generation
            || parent.memory.as_ref() != Some(s)
        {
            return Err(invalid(
                "Original memory export parent or ownership changed.",
            ));
        }
        let page: Page =
            serde_json::from_value(proof.projection().value.clone()).map_err(persist)?;
        let source_matches = match &page.source {
            Source::Active { selection_revision } => {
                index == 0 && s.active_selection_revision == Some(*selection_revision)
            }
            Source::HistoricalControl {
                selected,
                current_revision,
                current_digest,
            } => {
                index
                    .checked_sub(u32::from(s.active_selection_revision.is_some()))
                    .and_then(|i| s.controls.get(i as usize))
                    == Some(selected)
                    && *current_revision > 0
                    && valid_hash(current_digest)
            }
        };
        if page.format != 1
            || page.project_id != record.project_id
            || page.preview_operation_id != s.preview_operation_id
            || page.index != index
            || !source_matches
            || page.normalized.is_empty()
            || page.normalized.len() as u64 > MAX_BYTES
        {
            return Err(invalid("Original memory export page changed."));
        }
        codeswitch_storage::screen_bytes(page.normalized.as_bytes()).map_err(persist)?;
        let value: serde_json::Value = serde_json::from_str(&page.normalized).map_err(persist)?;
        if value["schema"] != CODEC
            || value["projectId"] != record.project_id.to_string()
            || value["executionAvailable"] != false
        {
            return Err(invalid("Original memory export envelope changed."));
        }
        advance_row(&mut progress, &row(&page)?)?;
        out.push(page);
    }
    if !complete(Some(s), Some(&progress)) {
        return Err(invalid("Original memory page set changed."));
    }
    Ok(out)
}
pub(super) fn rows(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &Record,
) -> Result<Vec<ArchiveExportMemoryRow>> {
    pages(service, gate, record)?.iter().map(row).collect()
}
pub(super) fn recheck(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    record: &Record,
    budget: &codeswitch_storage::EvidenceReadBudget<'_, '_>,
) -> Result<()> {
    let lifecycle = active_project_fence(&service.store, record.project_id)?;
    for page in pages(service, gate, record)? {
        budget.check().map_err(persist)?;
        if lifecycle.generation != record.lifecycle_generation
            || lifecycle.projection_guard.expected_revision != page.lifecycle_revision
            || normalized(
                service,
                gate,
                session,
                blobs,
                record.project_id,
                &page.source,
                budget,
            )? != page.normalized
        {
            return Err(invalid(
                "Memory selection or source changed; create a fresh preview.",
            ));
        }
    }
    budget.check().map_err(persist)
}

/// A transient bounded metadata owner. No serialized progress can recreate it.
pub struct ArchiveMemoryExportInspection {
    project: Uuid,
    instance: Uuid,
    generation: u64,
    core: u64,
    context: Option<crate::learning_evaluation::LearningContextInspection>,
    pending: VecDeque<NativeNamespaceSelection>,
    current: Option<NativeNamespaceCurrent>,
    failed: bool,
    expand_active: bool,
}
impl ArchiveMemoryExportInspection {
    pub fn complete(&self) -> bool {
        !self.failed
            && !self.expand_active
            && self.context.as_ref().is_none_or(|v| v.complete())
            && self.pending.is_empty()
            && self.current.as_ref().is_none_or(|v| v.progress().complete)
    }
}
impl CoordinatorService {
    pub fn prepare_memory_export_preview_inspection(
        &self,
        session: &CoreSession,
        request: &ArchiveExportMemoryRequest,
    ) -> Result<Option<ArchiveMemoryExportInspection>> {
        {
            let _gate = self.store.dispatch_guard().map_err(persist)?;
            working_copy::check_session(self, session)?;
            if load(self, request.request_id)?.is_some() {
                return Ok(None);
            }
        }
        self.prepare_memory_export_inspection(
            session,
            request.project_id,
            request.active_selection_revision,
            &request.controls,
        )
        .map(Some)
    }
    pub fn prepare_memory_export_inspection(
        &self,
        session: &CoreSession,
        project: Uuid,
        active: Option<u64>,
        controls: &[ArchiveExportMemorySelector],
    ) -> Result<ArchiveMemoryExportInspection> {
        selectors(project, active, controls)?;
        let core = working_copy::check_session(self, session)?;
        let context = active
            .map(|_| self.prepare_learning_context_inspection(session, project))
            .transpose()?;
        Ok(ArchiveMemoryExportInspection {
            project,
            instance: session.instance(),
            generation: session.generation(),
            core,
            context,
            pending: active
                .map(|_| NativeNamespaceSelection::LearningEvaluation { project })
                .into_iter()
                .chain(
                    controls
                        .iter()
                        .map(|s| s.proposal)
                        .collect::<BTreeSet<_>>()
                        .into_iter()
                        .map(|proposal| NativeNamespaceSelection::LearningMemoryControl {
                            project,
                            proposal,
                        }),
                )
                .collect(),
            current: None,
            failed: false,
            expand_active: active.is_some(),
        })
    }
    pub fn prepare_memory_export_save_inspection(
        &self,
        session: &CoreSession,
        request: &ArchiveExportSaveRequest,
    ) -> Result<Option<ArchiveMemoryExportInspection>> {
        let selected = {
            let _gate = self.store.dispatch_guard().map_err(persist)?;
            working_copy::check_session(self, session)?;
            if load(self, request.request_id)?.is_some() {
                return Ok(None);
            }
            let preview = load(self, request.preview_operation_id)?
                .ok_or_else(|| invalid("Original preview unavailable."))?;
            if preview.project_id != request.project_id {
                return Err(invalid("Export project changed."));
            }
            preview.memory
        };
        selected
            .map(|s| {
                self.prepare_memory_export_inspection(
                    session,
                    request.project_id,
                    s.active_selection_revision,
                    &s.controls,
                )
            })
            .transpose()
    }
    pub fn advance_memory_export_inspection(
        &self,
        session: &CoreSession,
        owner: &mut ArchiveMemoryExportInspection,
    ) -> Result<bool> {
        if owner.failed || owner.complete() {
            return Err(invalid(
                "Original memory export inspection is no longer pending.",
            ));
        }
        let result = (|| {
            if working_copy::check_session(self, session)? != owner.core
                || session.instance() != owner.instance
                || session.generation() != owner.generation
            {
                return Err(invalid("Memory export source changed."));
            }
            if let Some(c) = owner.context.as_mut().filter(|v| !v.complete()) {
                self.advance_learning_context_inspection(session, c)?;
                return Ok(false);
            }
            let gate = self.store.dispatch_guard().map_err(persist)?;
            active_project_fence(&self.store, owner.project)?;
            if let Some(c) = owner.current.as_mut().filter(|v| !v.progress().complete()) {
                self.store
                    .advance_native_namespace_current_with_dispatch(&gate, c)
                    .map_err(persist)?;
                return Ok(false);
            }
            if owner.pending.is_empty() && owner.expand_active {
                let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
                let ids = context::export_active_proposals(self, &gate, owner.project)?;
                budget.check().map_err(persist)?;
                owner.pending.extend(ids.into_iter().map(|proposal| {
                    NativeNamespaceSelection::LearningProposal {
                        project: owner.project,
                        proposal,
                    }
                }));
                owner.expand_active = false;
                return Ok(false);
            }
            if let Some(selected) = owner.pending.pop_front() {
                owner.current = Some(
                    self.store
                        .prepare_native_namespace_current_with_dispatch(&gate, selected)
                        .map_err(persist)?
                        .ok_or_else(|| invalid("Selected memory control is unavailable."))?,
                );
            }
            Ok(owner.complete())
        })();
        if result.is_err() {
            owner.failed = true;
        }
        result
    }
}
