use super::{state::*, types::*, ArchiveExportWork, ArchiveExportWriteProgress};
use crate::{
    execution::CoreSession, project_lifecycle::project_lifecycle_snapshot,
    service::CoordinatorService, working_copy, Result,
};
use serde_json::Value;

/// Native observation only; neither enum nor worker is an IPC request.
pub enum ArchiveExportEnd {
    Cancelled,
    Failed(String),
    Interrupted(String),
}
impl CoordinatorService {
    /// Record native chooser selection before creating an output directory/file.
    /// `destination` is private audit metadata, never a restored filesystem grant.
    pub fn select_chat_export_destination(
        &self,
        session: &CoreSession,
        work: &ArchiveExportWork,
        file_name: &str,
        destination: Value,
    ) -> Result<ArchiveExportOperation> {
        if file_name.is_empty()
            || file_name.len() > 256
            || file_name.contains(['/', '\\'])
            || file_name.chars().any(char::is_control)
            || serde_json::to_vec(&destination).map_err(persist)?.len() > 8192
        {
            return Err(invalid("The native export destination is invalid."));
        }
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (mut record, progress, core, lifecycle) = checked_work(self, session, work)?;
        if record.kind != ArchiveExportKind::Save
            || record.state != ArchiveExportPhase::ChoosingDestination
            || record.destination.is_some()
        {
            return Err(invalid("The original export chooser is no longer active."));
        }
        record.file_name = Some(file_name.into());
        record.destination = Some(destination);
        record.state = ArchiveExportPhase::Writing;
        let command = format!(
            "chat-export-destination:{}:{}",
            record.operation_id,
            record.revision + 1
        );
        update_control(self, &gate, core, lifecycle, &mut record, &command, None)?;
        Ok(view(&record, progress.view))
    }

    /// Complete a native worker after it has stopped producing bytes. This only
    /// records metadata and is permitted during deletion; no source is reloaded.
    pub fn finish_chat_export_work(
        &self,
        session: &CoreSession,
        work: &ArchiveExportWork,
        end: ArchiveExportEnd,
        partial: bool,
        written: ArchiveExportWriteProgress,
    ) -> Result<ArchiveExportOperation> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let core = working_copy::check_session(self, session)?;
        let mut record = load(self, work.operation_id)?
            .ok_or_else(|| invalid("The export intent is unavailable."))?;
        if record.owner.id != work.owner_id
            || record.project_id != work.project_id
            || record.owner.core_instance != session.instance()
            || record.owner.core_generation != session.generation()
        {
            return Err(invalid("The original export owner changed."));
        }
        let mut progress = load_progress(self, &record)?;
        if matches!(
            record.state,
            ArchiveExportPhase::Ready { .. }
                | ArchiveExportPhase::Saved { .. }
                | ArchiveExportPhase::Cancelled { .. }
                | ArchiveExportPhase::Failed { .. }
                | ArchiveExportPhase::Interrupted { .. }
        ) {
            return Ok(view(&record, progress.view));
        }
        let lifecycle = project_lifecycle_snapshot(&self.store, record.project_id)?;
        if written.written_bytes < progress.view.written_bytes
            || written.part_count < progress.view.part_count
            || written.retained_blob_files < progress.view.retained_blob_files
        {
            return Err(invalid("Export outcome counters moved backwards."));
        }
        progress.view.revision = progress
            .view
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Export progress revision exhausted."))?;
        progress.view.written_bytes = written.written_bytes;
        progress.view.part_count = written.part_count;
        progress.view.retained_blob_files = written.retained_blob_files;
        record.state = if record.state == ArchiveExportPhase::CancelRequested {
            ArchiveExportPhase::Cancelled { partial }
        } else {
            match end {
                ArchiveExportEnd::Cancelled => ArchiveExportPhase::Cancelled { partial },
                ArchiveExportEnd::Failed(reason) => ArchiveExportPhase::Failed {
                    reason: safe_reason(&reason),
                    partial,
                },
                ArchiveExportEnd::Interrupted(reason) => ArchiveExportPhase::Interrupted {
                    reason: safe_reason(&reason),
                    partial,
                },
            }
        };
        let command = format!(
            "chat-export-end:{}:{}",
            record.operation_id,
            record.revision + 1
        );
        update_control(
            self,
            &gate,
            core,
            lifecycle.projection_guard,
            &mut record,
            &command,
            Some(&progress),
        )?;
        Ok(view(&record, progress.view))
    }

    /// Writes the small final manifest last, while the original lifecycle and
    /// native owner are fenced. All large parts must already be written and
    /// verified. The effect is invoked once, after a durable exact seal intent.
    pub fn seal_chat_export(
        &self,
        session: &CoreSession,
        work: &ArchiveExportWork,
        seal: ArchiveExportSaveSeal,
        effect: impl FnOnce() -> Result<()>,
    ) -> Result<ArchiveExportOperation> {
        let gate = self.store.dispatch_guard().map_err(persist)?;
        let (mut record, mut progress, core, lifecycle) = checked_work(self, session, work)?;
        let selection = record
            .selection
            .as_ref()
            .ok_or_else(|| invalid("The original export preview is unavailable."))?;
        validate_seal(selection)?;
        if record.kind != ArchiveExportKind::Save
            || record.state != ArchiveExportPhase::Writing
            || !progress.complete
            || progress.view.totals != selection.totals
            || progress.view.evidence_digest != selection.evidence_digest
            || match (&selection.checkpoints, &progress.view.checkpoints) {
                (Some(expected), Some(actual)) => {
                    actual.after_index != expected.count
                        || actual.normalized_bytes != expected.normalized_bytes
                        || actual.digest != expected.digest
                }
                (None, None) => false,
                _ => true,
            }
            || !super::memory::complete(selection.memory.as_ref(), progress.view.memory.as_ref())
            || seal.preview_digest != selection.preview_digest
            || record.file_name.as_deref() != Some(&seal.file_name)
            || !valid_hash(&seal.manifest_sha256)
            || seal.manifest_bytes == 0
            || seal.manifest_bytes > 65536
            || seal.written_bytes < progress.view.written_bytes
            || seal.part_count < progress.view.part_count
            || seal.retained_blob_files < progress.view.retained_blob_files
            || seal.retained_blob_files > selection.totals.captured_raw_references
            || record.final_seal_intent.is_some()
        {
            return Err(invalid(
                "The exact completed export is not ready for a final seal.",
            ));
        }
        record.final_seal_intent = Some(seal.clone());
        let intent = format!(
            "chat-export-seal-intent:{}:{}",
            record.operation_id,
            record.revision + 1
        );
        update_control(
            self,
            &gate,
            core,
            lifecycle.clone(),
            &mut record,
            &intent,
            None,
        )?;
        // A failure leaves the original intent inspectable. Retrying its public
        // request never reissues this effect or creates another output.
        effect()?;
        progress.view.revision = progress
            .view
            .revision
            .checked_add(1)
            .ok_or_else(|| invalid("Export progress revision exhausted."))?;
        progress.view.written_bytes = seal.written_bytes;
        progress.view.part_count = seal.part_count;
        progress.view.retained_blob_files = seal.retained_blob_files;
        record.state = ArchiveExportPhase::Saved { seal };
        let command = format!(
            "chat-export-saved:{}:{}",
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
            Some(&progress),
        )?;
        Ok(view(&record, progress.view))
    }

    pub fn chat_export_selection(
        &self,
        session: &CoreSession,
        work: &ArchiveExportWork,
    ) -> Result<ArchiveExportPreviewSeal> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let (record, _, _, _) = checked_work(self, session, work)?;
        let seal = record
            .selection
            .ok_or_else(|| invalid("This export has no completed selected preview."))?;
        validate_seal(&seal)?;
        Ok(seal)
    }
}
fn safe_reason(value: &str) -> String {
    codeswitch_storage::redact_text(value)
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(2048)
        .collect()
}
