//! Bounded explicitly selected checkpoint export. Frozen project-owned inline
//! pages are original evidence copies, never restored execution capabilities.
use super::{state::*, types::*, ArchiveExportPrepared};
use crate::{
    execution::CoreSession, project_lifecycle::active_project_fence, service::CoordinatorService,
    working_copy, Result,
};
use codeswitch_storage::{
    ordinary_archive::{ArchiveConversationView, ArchiveDomainView, ArchiveRecordRead},
    BlobStore, DispatchGuard, InventoryOwnership, ProjectionUpdate,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    time::{Duration, Instant},
};
use uuid::Uuid;

pub const SELECTED_FORMAT: &str = "codeswitchos.project-evidence.v4";
pub const MAX_SELECTED_CHECKPOINTS: usize = 16;
pub const MAX_SELECTED_CHECKPOINT_BYTES: usize = 1024 * 1024;
const MAX_ENVELOPE: usize = 512 * 1024;
const MAX_READ_BYTES: usize = 32 * 1024 * 1024;
const PAGE_FORMAT: u32 = 1;
const CODEC: &str = "codeswitchos.continuation-checkpoint.evidence.v1";
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointSelector {
    pub conversation_id: Uuid,
    pub checkpoint_command_id: Uuid,
    pub expected_digest: String,
    /// Optional observed source equality for a search/exact-read selection.
    /// This is a freshness constraint, never authority; absent preserves old bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sources: Option<super::checkpoint_sources::ArchiveExportCheckpointSources>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointRequest {
    pub request_id: Uuid,
    pub expected_revision: u64,
    pub project_id: Uuid,
    pub expected_lifecycle_generation: u64,
    pub checkpoints: Vec<ArchiveExportCheckpointSelector>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointSelection {
    pub preview_operation_id: Uuid,
    pub codec: String,
    pub count: u32,
    pub selectors: Vec<ArchiveExportCheckpointSelector>,
    pub normalized_bytes: u64,
    pub digest: String,
    pub max_selected: u32,
    pub max_normalized_bytes: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCheckpointProgress {
    pub after_index: u32,
    pub normalized_bytes: u64,
    pub digest: String,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SourceBinding {
    epoch: Uuid,
    lifecycle_revision: u64,
    header_revision: u64,
    header_record: serde_json::Value,
    header_sha256: String,
    header_bytes: usize,
    handoff: Option<HandoffBinding>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HandoffBinding {
    id: Uuid,
    revision: u64,
    record: serde_json::Value,
    sha256: String,
    bytes: usize,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Page {
    format: u32,
    preview_operation_id: Uuid,
    project_id: Uuid,
    index: u32,
    selector: ArchiveExportCheckpointSelector,
    source: SourceBinding,
    normalized: String,
}
/// Portable observation only. Its position is a selected-source index, not an
/// event sequence or a claim that every project checkpoint was discovered.
pub struct ArchiveExportCheckpointRow {
    pub index: u32,
    pub project_id: Uuid,
    pub selector: ArchiveExportCheckpointSelector,
    pub source_digest: String,
    pub normalized: Vec<u8>,
}
fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn page_key(preview: Uuid, index: u32) -> String {
    format!("ordinary-chat.export-selection.v1:{preview}:{index:02}")
}
fn source(
    header: &ArchiveConversationView,
    domain: Option<&ArchiveDomainView>,
) -> Result<SourceBinding> {
    Ok(SourceBinding {
        epoch: header.epoch,
        lifecycle_revision: header.lifecycle_revision,
        header_revision: header.revision,
        header_record: serde_json::to_value(&header.record).map_err(persist)?,
        header_sha256: sha(&header.body),
        header_bytes: header.body.len(),
        handoff: domain
            .map(|value| -> Result<HandoffBinding> {
                Ok(HandoffBinding {
                    id: value.record.id,
                    revision: value.revision,
                    record: serde_json::to_value(&value.record).map_err(persist)?,
                    sha256: sha(&value.body),
                    bytes: value.body.len(),
                })
            })
            .transpose()?,
    })
}
fn charge_read(total: &mut usize, source: &SourceBinding) -> Result<()> {
    *total = total
        .checked_add(source.header_bytes)
        .and_then(|n| n.checked_add(source.handoff.as_ref().map_or(0, |v| v.bytes)))
        .and_then(|n| n.checked_add(serde_json::to_vec(source).ok()?.len()))
        .filter(|n| *n <= MAX_READ_BYTES)
        .ok_or_else(|| invalid("Selected checkpoint sources exceed their combined read budget."))?;
    Ok(())
}
fn deadline(start: Instant) -> Result<()> {
    if start.elapsed() >= Duration::from_secs(5) {
        Err(invalid(
            "Selected checkpoint preparation exceeded its deadline; no selection was published.",
        ))
    } else {
        Ok(())
    }
}
pub(super) fn initial_progress() -> ArchiveExportCheckpointProgress {
    ArchiveExportCheckpointProgress {
        after_index: 0,
        normalized_bytes: 0,
        digest: sha(b"CodeSwitchOS/export-selected-checkpoints/v1\0"),
    }
}
fn advance(progress: &mut ArchiveExportCheckpointProgress, page: &Page) -> Result<()> {
    advance_part(
        progress,
        page.index,
        &page.selector,
        &digest(&page.source)?,
        page.normalized.as_bytes(),
    )
}
pub(super) fn advance_row(
    progress: &mut ArchiveExportCheckpointProgress,
    row: &ArchiveExportCheckpointRow,
) -> Result<()> {
    advance_part(
        progress,
        row.index,
        &row.selector,
        &row.source_digest,
        &row.normalized,
    )
}
fn advance_part(
    progress: &mut ArchiveExportCheckpointProgress,
    index: u32,
    selector: &ArchiveExportCheckpointSelector,
    source_digest: &str,
    bytes: &[u8],
) -> Result<()> {
    if index != progress.after_index {
        return Err(invalid("Selected checkpoint order changed."));
    }
    let mut chain = Sha256::new();
    chain.update(b"CodeSwitchOS/export-selected-checkpoint/v1\0");
    chain.update(progress.digest.as_bytes());
    chain.update(serde_json::to_vec(&(index, selector, source_digest)).map_err(persist)?);
    chain.update((bytes.len() as u64).to_be_bytes());
    chain.update(bytes);
    progress.digest = format!("{:x}", chain.finalize());
    progress.after_index = progress
        .after_index
        .checked_add(1)
        .ok_or_else(|| invalid("Selected checkpoint count exhausted."))?;
    progress.normalized_bytes = progress
        .normalized_bytes
        .checked_add(bytes.len() as u64)
        .filter(|n| *n <= MAX_SELECTED_CHECKPOINT_BYTES as u64)
        .ok_or_else(|| {
            invalid("Selected checkpoint output exceeds 1 MiB; select fewer checkpoints.")
        })?;
    Ok(())
}
fn validate_normalized(
    project: Uuid,
    selected: &ArchiveExportCheckpointSelector,
    source: &SourceBinding,
    bytes: &[u8],
) -> Result<()> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(persist)?;
    if value["schema"] != CODEC
        || value["projectId"] != project.to_string()
        || value["conversationId"] != selected.conversation_id.to_string()
        || value["checkpointCommandId"] != selected.checkpoint_command_id.to_string()
        || value["contentSha256"] != selected.expected_digest
        || value["headerSource"]["canonicalBodySha256"] != source.header_sha256
        || value["executionAvailable"] != false
        || value["rawProviderEvidenceAvailable"] != false
    {
        return Err(invalid(
            "Native checkpoint projection does not match its exact selected source.",
        ));
    }
    Ok(())
}
pub(super) fn validate_selection(value: &ArchiveExportCheckpointSelection) -> Result<()> {
    if value.preview_operation_id.is_nil()
        || value.codec != CODEC
        || value.count == 0
        || value.count > MAX_SELECTED_CHECKPOINTS as u32
        || value.selectors.len() != value.count as usize
        || value.selectors.iter().any(|s| {
            s.conversation_id.is_nil()
                || s.checkpoint_command_id.is_nil()
                || !valid_hash(&s.expected_digest)
                || s.expected_sources.as_ref().is_some_and(|v| !v.valid())
        })
        || value
            .selectors
            .iter()
            .map(|s| s.conversation_id)
            .collect::<BTreeSet<_>>()
            .len()
            != value.selectors.len()
        || value.normalized_bytes == 0
        || value.normalized_bytes > MAX_SELECTED_CHECKPOINT_BYTES as u64
        || !valid_hash(&value.digest)
        || value.max_selected != MAX_SELECTED_CHECKPOINTS as u32
        || value.max_normalized_bytes != MAX_SELECTED_CHECKPOINT_BYTES as u64
    {
        return Err(invalid(
            "Original selected checkpoint commitment is invalid.",
        ));
    }
    Ok(())
}
pub(super) fn validate_progress(record: &Record, progress: &ArchiveExportProgress) -> Result<()> {
    match (&record.checkpoints, &progress.checkpoints) {
        (None, None) if record.format != 4 => Ok(()),
        (Some(selection), Some(value)) if record.format == 4 => {
            validate_selection(selection)?;
            if value.after_index > selection.count
                || value.normalized_bytes > selection.normalized_bytes
                || !valid_hash(&value.digest)
                || (value.after_index == 0 && value != &initial_progress())
                || (value.after_index == selection.count
                    && (value.digest != selection.digest
                        || value.normalized_bytes != selection.normalized_bytes))
            {
                return Err(invalid(
                    "Selected checkpoint progress does not match the original selection.",
                ));
            }
            Ok(())
        }
        _ => Err(invalid("The export source kind changed.")),
    }
}
impl CoordinatorService {
    /// Actual native DTO callbacks, never renderer-supplied bytes. The original
    /// parent and all inline pages are one commit; no BlobStore write occurs.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_checkpoint_export_preview(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &ArchiveExportCheckpointRequest,
        locate: impl Fn(
            &ArchiveExportCheckpointSelector,
            &ArchiveConversationView,
        ) -> Result<Option<Uuid>>,
        project: impl Fn(
            &ArchiveExportCheckpointSelector,
            &ArchiveConversationView,
            Option<&ArchiveDomainView>,
        ) -> Result<Vec<u8>>,
    ) -> Result<ArchiveExportPrepared> {
        validate_create(
            request.request_id,
            request.expected_revision,
            request.project_id,
        )?;
        if request.checkpoints.is_empty() || request.checkpoints.len() > MAX_SELECTED_CHECKPOINTS {
            return Err(invalid("Choose between one and 16 exact checkpoints."));
        }
        let mut identities = BTreeSet::new();
        for selected in &request.checkpoints {
            if selected.conversation_id.is_nil()
                || selected.checkpoint_command_id.is_nil()
                || !valid_hash(&selected.expected_digest)
                || selected
                    .expected_sources
                    .as_ref()
                    .is_some_and(|v| !v.valid())
                || !identities.insert(selected.conversation_id)
            {
                return Err(invalid(
                    "The selected checkpoint identities are invalid or repeated.",
                ));
            }
        }
        let requested_digest = digest(&("selectedCheckpointExportV4", request))?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        if let Some(record) = load(self, request.request_id)? {
            return duplicate(self, session, record, &requested_digest);
        }
        let start = Instant::now();
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let lifecycle = active_project_fence(&self.store, request.project_id)?;
        if lifecycle.generation != request.expected_lifecycle_generation {
            return Err(invalid("The selected project lifecycle changed."));
        }
        let through = self.store.event_sequence_watermark().map_err(persist)?;
        let mut pages = Vec::new();
        let mut selected_progress = initial_progress();
        let mut read_bytes = 0;
        for (index, selected) in request.checkpoints.iter().enumerate() {
            deadline(start)?;
            let captured = self.ordinary_history_checkpoint_with_dispatch(
                &gate,
                session,
                blobs,
                request.project_id,
                selected.conversation_id,
                |header| locate(selected, header),
                |header, domain| {
                    if let Some(expected) = &selected.expected_sources {
                        expected.require_matches(header, domain)?;
                    }
                    let bytes = project(selected, header, domain)?;
                    if bytes.is_empty() || bytes.len() > MAX_ENVELOPE {
                        return Err(invalid(
                            "Selected checkpoint normalization exceeds its bound.",
                        ));
                    }
                    codeswitch_storage::screen_bytes(&bytes).map_err(persist)?;
                    let normalized = String::from_utf8(bytes).map_err(persist)?;
                    Ok((source(header, domain)?, normalized))
                },
            )?;
            let ArchiveRecordRead::Present((binding, normalized)) = captured else {
                return Err(invalid(
                    "An exact selected checkpoint requires recovery; no selection was published.",
                ));
            };
            charge_read(&mut read_bytes, &binding)?;
            validate_normalized(
                request.project_id,
                selected,
                &binding,
                normalized.as_bytes(),
            )?;
            let page = Page {
                format: PAGE_FORMAT,
                preview_operation_id: request.request_id,
                project_id: request.project_id,
                index: index as u32,
                selector: selected.clone(),
                source: binding,
                normalized,
            };
            advance(&mut selected_progress, &page)?;
            if serde_json::to_vec(&page).map_err(persist)?.len() > MAX_SELECTED_CHECKPOINT_BYTES {
                return Err(invalid(
                    "The frozen checkpoint page exceeds its exact-source read bound.",
                ));
            }
            pages.push(page);
        }
        // Revalidate earlier sources after the final projection callback. Even
        // deliberate out-of-band source loss cannot publish a partial mixture.
        for page in &pages {
            deadline(start)?;
            let current = self.ordinary_history_checkpoint_with_dispatch(
                &gate,
                session,
                blobs,
                request.project_id,
                page.selector.conversation_id,
                |_| Ok(page.source.handoff.as_ref().map(|v| v.id)),
                source,
            )?;
            let ArchiveRecordRead::Present(current) = current else {
                return Err(invalid(
                    "Selected checkpoint sources changed before publication.",
                ));
            };
            charge_read(&mut read_bytes, &current)?;
            if current != page.source {
                return Err(invalid(
                    "Selected checkpoint sources changed before publication.",
                ));
            }
        }
        let selection = ArchiveExportCheckpointSelection {
            preview_operation_id: request.request_id,
            codec: CODEC.into(),
            count: selected_progress.after_index,
            selectors: request.checkpoints.clone(),
            normalized_bytes: selected_progress.normalized_bytes,
            digest: selected_progress.digest,
            max_selected: MAX_SELECTED_CHECKPOINTS as u32,
            max_normalized_bytes: MAX_SELECTED_CHECKPOINT_BYTES as u64,
        };
        validate_selection(&selection)?;
        let (mut coverage, mut omissions) = coverage();
        for item in &mut coverage {
            if item.domain == "otherProjectDomains" {
                item.reason = "Active memory selections and controls, unselected checkpoints, imported collections, editor saves, repository contents, credentials and executable grants are omitted.".into();
            }
        }
        coverage.push(ArchiveExportCoverage{domain:"selectedContinuationCheckpoints".into(),status:"selected".into(),reason:"Only the explicitly selected checkpoints, frozen as exact normalized observations. No project-wide checkpoint completeness is asserted. At most 16 selections and 1 MiB normalized bytes.".into()});
        omissions.push("Active learned memory selections remain unavailable without exact authenticated original provenance. Staged memory proposals retain their separate event evidence; no promotion/current selection is inferred.".into());
        omissions.push("Unselected checkpoints, original header/Handoff bodies, repository snapshots and runtime/account credentials are not included. Selected normalized copies remain project-owned retained export content.".into());
        let record = Record {
            format: 4,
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
            coverage,
            omissions,
            checkpoints: Some(selection),
            memory: None,
            selection: None,
            file_name: None,
            destination: None,
            final_seal_intent: None,
            action_digest: None,
        };
        let updates = pages
            .into_iter()
            .map(|page| {
                Ok(ProjectionUpdate {
                    key: page_key(request.request_id, page.index),
                    expected_revision: 0,
                    value: serde_json::to_value(page).map_err(persist)?,
                })
            })
            .collect::<Result<Vec<_>>>()?;
        deadline(start)?;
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
/// Authenticate exact original preview+P/Q+inventory+page for every source;
/// never read current conversation text during Save or original retry.
pub(super) fn rows(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    record: &Record,
) -> Result<Vec<ArchiveExportCheckpointRow>> {
    let selection = record
        .checkpoints
        .as_ref()
        .ok_or_else(|| invalid("Selected export sources are missing."))?;
    validate_selection(selection)?;
    let mut progress = initial_progress();
    let mut rows = Vec::new();
    for index in 0..selection.count {
        let proof = service
            .store
            .authenticated_projection_from_original_primary(
                gate,
                &key(selection.preview_operation_id),
                &create_command(selection.preview_operation_id),
                &page_key(selection.preview_operation_id, index),
            )
            .map_err(persist)?;
        if proof.original().ownership != InventoryOwnership::project(record.project_id.to_string())
            || proof.original().result.revision != 1
            || proof.ownership() != &InventoryOwnership::project(record.project_id.to_string())
            || proof.projection().revision != 1
        {
            return Err(invalid("Original selected export ownership changed."));
        }
        let original: Record =
            serde_json::from_value(proof.original().projection.clone()).map_err(persist)?;
        if original.format != 4
            || original.kind != ArchiveExportKind::Preview
            || original.operation_id != selection.preview_operation_id
            || original.project_id != record.project_id
            || original.lifecycle_generation != record.lifecycle_generation
            || original.checkpoints.as_ref() != Some(selection)
        {
            return Err(invalid("The selected export parent changed."));
        }
        let page: Page =
            serde_json::from_value(proof.projection().value.clone()).map_err(persist)?;
        if page.format != PAGE_FORMAT
            || page.preview_operation_id != selection.preview_operation_id
            || page.project_id != record.project_id
            || page.index != index
            || selection.selectors.get(index as usize) != Some(&page.selector)
            || page.normalized.is_empty()
            || page.normalized.len() > MAX_ENVELOPE
        {
            return Err(invalid("The selected export page changed."));
        }
        codeswitch_storage::screen_bytes(page.normalized.as_bytes()).map_err(persist)?;
        validate_normalized(
            record.project_id,
            &page.selector,
            &page.source,
            page.normalized.as_bytes(),
        )?;
        advance(&mut progress, &page)?;
        rows.push(ArchiveExportCheckpointRow {
            index,
            project_id: record.project_id,
            selector: page.selector,
            source_digest: digest(&page.source)?,
            normalized: page.normalized.into_bytes(),
        });
    }
    if progress.after_index != selection.count
        || progress.normalized_bytes != selection.normalized_bytes
        || progress.digest != selection.digest
    {
        return Err(invalid("The selected export page set changed."));
    }
    Ok(rows)
}
