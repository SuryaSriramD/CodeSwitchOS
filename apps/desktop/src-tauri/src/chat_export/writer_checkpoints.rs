//! Selected observations have their own index and never acquire event IDs.
use super::*;

impl BundleWriter {
    pub(super) fn write_checkpoint_rows(
        &mut self,
        rows: &[ArchiveExportCheckpointRow],
        fence: &mut Fence<'_>,
    ) -> Result<()> {
        if rows.is_empty() || rows.len() > 8 {
            return Err("Selected checkpoint chunk exceeds its bound.".into());
        }
        let mut count = self.checkpoint_count;
        let mut normalized_bytes = self.checkpoint_bytes;
        let mut checkpoints = Vec::new();
        let mut objects = Vec::new();
        let next_chunk = add(self.chunks, 1)?;
        let suffix = format!("{next_chunk:016}");
        let name = format!("checkpoints-{suffix}.jsonl");
        // Validate and encode this complete bounded chunk before its first write.
        for row in rows {
            if row.index != count || row.normalized.is_empty() || row.normalized.len() > 512 * 1024
            {
                return Err("Selected checkpoint order or size changed.".into());
            }
            count = count
                .checked_add(1)
                .filter(|n| *n <= 16)
                .ok_or("Selected checkpoint count exceeded.")?;
            normalized_bytes = add(normalized_bytes, row.normalized.len() as u64)?;
            if normalized_bytes > 1024 * 1024 {
                return Err("Selected checkpoint bytes exceeded 1 MiB.".into());
            }
            codeswitch_storage::screen_bytes(&row.normalized).map_err(io_error)?;
            let offset = checkpoints.len();
            append_bounded(&mut checkpoints, &row.normalized, MEMBER_LIMIT)?;
            append_bounded(&mut checkpoints, b"\n", MEMBER_LIMIT)?;
            let normalized_hash = format!("{:x}", Sha256::digest(&checkpoints[offset..]));
            let object = json!({
                "format":"codeswitchos.project-evidence.selected-object.v1",
                "domain":"selectedContinuationCheckpoint", "selectionIndex":row.index,
                "projectId":row.project_id,"conversationId":row.selector.conversation_id,
                "checkpointCommandId":row.selector.checkpoint_command_id,
                "checkpointContentSha256":row.selector.expected_digest,"sourceDigest":row.source_digest,
                "normalized":{"path":name,"offset":offset,"bytes":row.normalized.len()+1,"sha256":normalized_hash},
                "retainedRawFile":null,"rawProviderEvidenceAvailable":false,"executionAvailable":false
            });
            let mut bytes = serde_json::to_vec(&object).map_err(io_error)?;
            bytes.push(b'\n');
            append_bounded(&mut objects, &bytes, INDEX_LIMIT)?;
        }
        self.chunks = next_chunk;
        let descriptors = [
            self.write_member(&name, "selectedCheckpoints", &checkpoints, fence)?,
            self.write_member(
                &format!("checkpoint-objects-{suffix}.jsonl"),
                "selectedObjectManifest",
                &objects,
                fence,
            )?,
        ];
        self.stats.part_count = add(self.stats.part_count, 2)?;
        let mut index = Vec::new();
        for descriptor in &descriptors {
            let mut line = serde_json::to_vec(descriptor).map_err(io_error)?;
            line.push(b'\n');
            append_bounded(&mut index, &line, INDEX_LIMIT)?;
        }
        self.write_member(&format!("index-{suffix}.jsonl"), "partIndex", &index, fence)?;
        self.index_hash.update(&index);
        self.index_entries = add(self.index_entries, 2)?;
        fence(&mut || {
            self.file.sync_all().map_err(io_error)?;
            self.verify_file()?;
            Ok(())
        })?;
        self.checkpoint_count = count;
        self.checkpoint_bytes = normalized_bytes;
        Ok(())
    }
    pub(super) fn verify_checkpoint_selection(
        &self,
        selection: &ArchiveExportPreviewSeal,
    ) -> Result<()> {
        match (&selection.checkpoints, selection.format.as_str()) {
            (Some(value), "codeswitchos.project-evidence.v4")
                if value.count == self.checkpoint_count
                    && value.normalized_bytes == self.checkpoint_bytes
                    && value.count > 0
                    && value.count <= 16
                    && value.max_selected == 16
                    && value.max_normalized_bytes == 1024 * 1024 =>
            {
                Ok(())
            }
            (
                None,
                "codeswitchos.ordinary-history.v1"
                | "codeswitchos.project-evidence.v2"
                | "codeswitchos.project-evidence.v3"
                | "codeswitchos.project-evidence.v5",
            ) if self.checkpoint_count == 0 && self.checkpoint_bytes == 0 => Ok(()),
            _ => {
                Err("The written checkpoint selection does not match the original preview.".into())
            }
        }
    }
}

#[cfg(test)]
#[path = "writer_checkpoint_tests.rs"]
mod tests;
