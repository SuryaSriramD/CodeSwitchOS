use super::{domains, state::*, types::*, ArchiveExportSource, ArchiveExportWork};
use crate::{
    chat_evidence::{ChatEvidenceData, RawChatEvidence, EVENT_KIND},
    execution::CoreSession,
    service::CoordinatorService,
    Result,
};
use codeswitch_storage::{
    BlobStore, CommitInventory, InventoryAttribution, ProjectionGuard, ProjectionUpdate,
};
use serde_json::json;
use sha2::{Digest, Sha256};
use uuid::Uuid;

// Canonical append input is limited to1MiB. Bounds below constrain one chunk,
// never the total event count or project history size.
const ROW_LIMIT: usize = 8;
const ROW_BYTES: usize = 2 * 1024 * 1024;
pub struct ArchiveExportRow {
    pub sequence: u64,
    pub source: ArchiveExportSource,
    /// Exact portable normalized JSON; append one newline when writing JSONL.
    pub normalized: Vec<u8>,
    /// Exact retained, authenticated redacted blob bytes, never reconstructed wire.
    pub raw: Option<Vec<u8>>,
}
pub struct ArchiveExportChunk {
    pub rows: Vec<ArchiveExportRow>,
    pub checkpoints: Vec<super::checkpoints::ArchiveExportCheckpointRow>,
    pub memory: Vec<super::memory::ArchiveExportMemoryRow>,
    pub final_chunk: bool,
    operation_id: Uuid,
    owner_id: Uuid,
    control_revision: u64,
    previous_progress: u64,
    next: Progress,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct ArchiveExportWriteProgress {
    pub written_bytes: u64,
    pub part_count: u64,
    pub retained_blob_files: u64,
}
impl CoordinatorService {
    /// Reads one bounded authenticated chunk under the original native owner.
    /// A caller must acknowledge it only after its preview scan or output writes
    /// complete. Dropping a chunk cannot advance the durable cursor.
    pub fn read_chat_export_chunk(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        work: &ArchiveExportWork,
    ) -> Result<ArchiveExportChunk> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(persist)?;
        let (record, progress, _, _) = checked_work(self, session, work)?;
        if !matches!(
            record.state,
            ArchiveExportPhase::Preparing | ArchiveExportPhase::Writing
        ) || progress.complete
        {
            return Err(invalid("The export scan is not active."));
        }
        if record.format == 5 && progress.view.after_sequence == record.through_sequence {
            super::memory::recheck(self, &gate, session, blobs, &record, &budget)?;
            let chunk = memory_chunk(self, &gate, record, progress)?;
            budget.check().map_err(persist)?;
            return Ok(chunk);
        }
        if record.format == 4 && progress.view.after_sequence == record.through_sequence {
            let chunk = selected_chunk(self, &gate, record, progress)?;
            budget.check().map_err(persist)?;
            return Ok(chunk);
        }
        let page = if record.format == 1 {
            self.store.project_events_page(
                &record.project_id.to_string(),
                EVENT_KIND,
                progress.view.after_sequence,
                record.through_sequence,
                ROW_LIMIT,
            )
        } else if record.format >= 3 {
            self.store.project_evidence_events_page_v3(
                &record.project_id.to_string(),
                progress.view.after_sequence,
                record.through_sequence,
                ROW_LIMIT,
            )
        } else {
            self.store.project_evidence_events_page(
                &record.project_id.to_string(),
                progress.view.after_sequence,
                record.through_sequence,
                ROW_LIMIT,
            )
        }
        .map_err(persist)?;
        let mut next = progress.clone();
        next.view.revision = progress
            .view
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Export progress revision exhausted."))?;
        let mut rows = vec![];
        for row in page.events {
            budget.check().map_err(persist)?;
            let exported = domains::read(
                self,
                record.project_id,
                record.lifecycle_generation,
                row,
                blobs,
            )?;
            let raw_kind = match &exported.source {
                ArchiveExportSource::Ordinary(event) => Some(&event.raw),
                ArchiveExportSource::Native { .. } => None,
            };
            match raw_kind {
                Some(RawChatEvidence::Captured { .. }) => {
                    next.view.totals.captured_raw_references =
                        add(next.view.totals.captured_raw_references, 1)?;
                    next.view.totals.referenced_raw_bytes = add(
                        next.view.totals.referenced_raw_bytes,
                        exported
                            .raw
                            .as_ref()
                            .ok_or_else(|| invalid("Original raw export bytes are missing."))?
                            .len() as u64,
                    )?;
                }
                Some(RawChatEvidence::Unavailable { .. }) => {
                    next.view.totals.unavailable_raw = add(next.view.totals.unavailable_raw, 1)?
                }
                _ => next.view.totals.omitted_raw = add(next.view.totals.omitted_raw, 1)?,
            }
            let normalized = &exported.normalized;
            let raw = &exported.raw;
            if normalized
                .len()
                .checked_add(raw.as_ref().map_or(0, Vec::len))
                .is_none_or(|bytes| bytes > ROW_BYTES)
            {
                return Err(invalid(
                    "The normalized event exceeds its canonical export bound.",
                ));
            }
            codeswitch_storage::screen_bytes(normalized).map_err(persist)?;
            next.view.totals.events = add(next.view.totals.events, 1)?;
            next.view.totals.normalized_bytes = add(
                next.view.totals.normalized_bytes,
                normalized.len() as u64 + 1,
            )?;
            if matches!(&exported.source, ArchiveExportSource::Ordinary(event) if matches!(&event.data, ChatEvidenceData::HistoricalSnapshot { .. }))
            {
                next.view.totals.recovered_historical_events =
                    add(next.view.totals.recovered_historical_events, 1)?;
            }
            let mut chain = Sha256::new();
            chain.update(next.view.evidence_digest.as_bytes());
            chain.update((normalized.len() as u64 + 1).to_be_bytes());
            chain.update(normalized);
            chain.update(b"\n");
            next.view.evidence_digest = format!("{:x}", chain.finalize());
            next.view.after_sequence = exported.sequence;
            rows.push(exported);
        }
        next.view.after_sequence = page.next_sequence;
        next.complete = !page.has_more && record.checkpoints.is_none() && record.memory.is_none();
        if !page.has_more {
            next.view.after_sequence = record.through_sequence;
        }
        budget.check().map_err(persist)?;
        Ok(ArchiveExportChunk {
            rows,
            checkpoints: vec![],
            memory: vec![],
            final_chunk: next.complete,
            operation_id: record.operation_id,
            owner_id: record.owner.id,
            control_revision: record.revision,
            previous_progress: progress.view.revision,
            next,
        })
    }

    pub fn acknowledge_chat_export_chunk(
        &self,
        session: &CoreSession,
        work: &ArchiveExportWork,
        mut chunk: ArchiveExportChunk,
        written: ArchiveExportWriteProgress,
    ) -> Result<ArchiveExportOperation> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (mut record, previous, core, lifecycle) = checked_work(self, session, work)?;
        if chunk.operation_id != record.operation_id
            || chunk.owner_id != record.owner.id
            || chunk.control_revision != record.revision
            || chunk.previous_progress != previous.view.revision
        {
            return Err(invalid(
                "The original export chunk changed or was already acknowledged.",
            ));
        }
        super::checkpoints::validate_progress(&record, &chunk.next.view)?;
        super::memory::validate_progress(&record, &chunk.next.view)?;
        if chunk.next.complete
            && !super::memory::complete(record.memory.as_ref(), chunk.next.view.memory.as_ref())
        {
            return Err(invalid("Memory selection scan is incomplete."));
        }
        if chunk.next.complete
            && record.checkpoints.as_ref().is_some_and(|s| {
                chunk
                    .next
                    .view
                    .checkpoints
                    .as_ref()
                    .is_none_or(|p| p.after_index != s.count)
            })
        {
            return Err(invalid("Selected checkpoint scan is incomplete."));
        }
        if record.kind == ArchiveExportKind::Preview {
            if written.written_bytes != 0
                || written.part_count != 0
                || written.retained_blob_files != 0
            {
                return Err(invalid("A preview cannot claim filesystem output."));
            }
        } else {
            if written.written_bytes < previous.view.written_bytes
                || written.part_count < previous.view.part_count
                || written.retained_blob_files < previous.view.retained_blob_files
            {
                return Err(invalid(
                    "The native export output counters moved backwards.",
                ));
            }
            chunk.next.view.written_bytes = written.written_bytes;
            chunk.next.view.part_count = written.part_count;
            chunk.next.view.retained_blob_files = written.retained_blob_files;
        }
        if record.kind == ArchiveExportKind::Preview && chunk.next.complete {
            let mut seal = ArchiveExportPreviewSeal {
                format: portable_format(record.format)?.into(),
                project_id: record.project_id,
                lifecycle_generation: record.lifecycle_generation,
                through_sequence: record.through_sequence,
                totals: chunk.next.view.totals.clone(),
                evidence_digest: chunk.next.view.evidence_digest.clone(),
                preview_digest: String::new(),
                checkpoints: record.checkpoints.clone(),
                memory: record.memory.clone(),
                domain_coverage: record.coverage.clone(),
                omissions: record.omissions.clone(),
            };
            seal.preview_digest = digest(&seal)?;
            record.state = ArchiveExportPhase::Ready {
                seal: Box::new(seal),
            };
            let command = format!(
                "chat-export-ready:{}:{}",
                record.operation_id,
                record.revision + 1
            );
            update_control(
                self,
                &gate,
                core,
                lifecycle,
                &mut record,
                &command,
                Some(&chunk.next),
            )?;
        } else {
            let maintenance = format!(
                "ordinary-chat.export-progress-receipt.v1:{}",
                record.operation_id
            );
            let revision = self
                .store
                .projection_revision(&maintenance)
                .map_err(persist)?
                .unwrap_or(0);
            let mut inventory = CommitInventory::project(&record.project_id.to_string(), 0);
            inventory.companions.insert(
                progress_key(record.operation_id),
                InventoryAttribution::project(record.project_id.to_string()),
            );
            self.store.commit_with_inventory_with_dispatch(&gate,&maintenance,revision,&format!("chat-export-progress:{}:{}",record.operation_id,chunk.next.view.revision),&json!({"format":1,"operationId":record.operation_id,"progressRevision":chunk.next.view.revision,"progressSha256":digest(&chunk.next)?}),&[],&[ProjectionUpdate{key:progress_key(record.operation_id),expected_revision:previous.view.revision,value:json!(chunk.next)}],&[ProjectionGuard{key:key(record.operation_id),expected_revision:record.revision},ProjectionGuard{key:crate::execution::KEY.into(),expected_revision:core},lifecycle],&inventory).map_err(persist)?;
        }
        Ok(view(&record, chunk.next.view))
    }
}
fn add(value: u64, amount: u64) -> Result<u64> {
    value
        .checked_add(amount)
        .ok_or_else(|| invalid("Export counters exhausted."))
}

fn selected_chunk(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    record: Record,
    previous: Progress,
) -> Result<ArchiveExportChunk> {
    let selection = record
        .checkpoints
        .as_ref()
        .ok_or_else(|| invalid("Selected sources are missing."))?;
    let mut next = previous.clone();
    next.view.revision = next
        .view
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("Export progress exhausted."))?;
    let progress = next
        .view
        .checkpoints
        .as_mut()
        .ok_or_else(|| invalid("Selected source progress is missing."))?;
    let rows = super::checkpoints::rows(service, gate, &record)?;
    let selected = rows
        .into_iter()
        .skip(progress.after_index as usize)
        .take(ROW_LIMIT)
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(invalid(
            "The original selected checkpoint scan is already complete.",
        ));
    }
    for row in &selected {
        super::checkpoints::advance_row(progress, row)?;
    }
    next.complete = progress.after_index == selection.count;
    super::checkpoints::validate_progress(&record, &next.view)?;
    Ok(ArchiveExportChunk {
        rows: vec![],
        checkpoints: selected,
        memory: vec![],
        final_chunk: next.complete,
        operation_id: record.operation_id,
        owner_id: record.owner.id,
        control_revision: record.revision,
        previous_progress: previous.view.revision,
        next,
    })
}

fn memory_chunk(
    service: &CoordinatorService,
    gate: &codeswitch_storage::DispatchGuard<'_>,
    record: Record,
    previous: Progress,
) -> Result<ArchiveExportChunk> {
    let selection = record
        .memory
        .as_ref()
        .ok_or_else(|| invalid("Selected sources are missing."))?;
    let mut next = previous.clone();
    next.view.revision = next
        .view
        .revision
        .checked_add(1)
        .ok_or_else(|| invalid("Export progress exhausted."))?;
    let progress = next
        .view
        .memory
        .as_mut()
        .ok_or_else(|| invalid("Selected source progress is missing."))?;
    let rows = super::memory::rows(service, gate, &record)?;
    let selected = rows
        .into_iter()
        .skip(progress.after_index as usize)
        .take(ROW_LIMIT)
        .collect::<Vec<_>>();
    if selected.is_empty() {
        return Err(invalid(
            "The original selected checkpoint scan is already complete.",
        ));
    }
    for row in &selected {
        super::memory::advance_row(progress, row)?;
    }
    next.complete = progress.after_index == selection.count;
    super::memory::validate_progress(&record, &next.view)?;
    Ok(ArchiveExportChunk {
        rows: vec![],
        checkpoints: vec![],
        memory: selected,
        final_chunk: next.complete,
        operation_id: record.operation_id,
        owner_id: record.owner.id,
        control_revision: record.revision,
        previous_progress: previous.view.revision,
        next,
    })
}
