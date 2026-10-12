//! Selected observations have their own index and never acquire event IDs.
use super::*;

impl BundleWriter {
    pub(super) fn write_memory_rows(
        &mut self,
        rows: &[ArchiveExportMemoryRow],
        fence: &mut Fence<'_>,
    ) -> Result<()> {
        if rows.is_empty() || rows.len() > 8 {
            return Err("Selected memory chunk exceeds its bound.".into());
        }
        let mut count = self.memory_count;
        let mut normalized_bytes = self.memory_bytes;
        let mut memory = Vec::new();
        let mut objects = Vec::new();
        let next_chunk = add(self.chunks, 1)?;
        let suffix = format!("{next_chunk:016}");
        let name = format!("memory-{suffix}.jsonl");
        // Validate and encode this complete bounded chunk before its first write.
        for row in rows {
            if row.index != count || row.normalized.is_empty() || row.normalized.len() > 1024 * 1024
            {
                return Err("Selected memory order or size changed.".into());
            }
            count = count
                .checked_add(1)
                .filter(|n| *n <= 17)
                .ok_or("Selected memory count exceeded.")?;
            normalized_bytes = add(normalized_bytes, row.normalized.len() as u64)?;
            if normalized_bytes > 1024 * 1024 {
                return Err("Selected memory bytes exceeded 1 MiB.".into());
            }
            codeswitch_storage::screen_bytes(&row.normalized).map_err(io_error)?;
            let offset = memory.len();
            append_bounded(&mut memory, &row.normalized, MEMBER_LIMIT)?;
            append_bounded(&mut memory, b"\n", MEMBER_LIMIT)?;
            let normalized_hash = format!("{:x}", Sha256::digest(&memory[offset..]));
            let object = json!({
                "format":"codeswitchos.project-evidence.selected-object.v1",
                "domain":"selectedLearningMemory", "selectionIndex":row.index,
                "projectId":row.project_id,"sourceDigest":row.source_digest,
                "normalized":{"path":name,"offset":offset,"bytes":row.normalized.len()+1,"sha256":normalized_hash},
                "retainedRawFile":null,"rawProviderEvidenceAvailable":false,"executionAvailable":false
            });
            let mut bytes = serde_json::to_vec(&object).map_err(io_error)?;
            bytes.push(b'\n');
            append_bounded(&mut objects, &bytes, INDEX_LIMIT)?;
        }
        self.chunks = next_chunk;
        let descriptors = [
            self.write_member(&name, "selectedLearningMemory", &memory, fence)?,
            self.write_member(
                &format!("memory-objects-{suffix}.jsonl"),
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
        self.memory_count = count;
        self.memory_bytes = normalized_bytes;
        Ok(())
    }
    pub(super) fn verify_memory_selection(
        &self,
        selection: &ArchiveExportPreviewSeal,
    ) -> Result<()> {
        match (&selection.memory, selection.format.as_str()) {
            (Some(value), "codeswitchos.project-evidence.v5")
                if value.count == self.memory_count
                    && value.normalized_bytes == self.memory_bytes
                    && value.count > 0
                    && value.count <= 17
                    && value.max_selected == 17
                    && value.max_normalized_bytes == 1024 * 1024 =>
            {
                Ok(())
            }
            (
                None,
                "codeswitchos.ordinary-history.v1"
                | "codeswitchos.project-evidence.v2"
                | "codeswitchos.project-evidence.v3"
                | "codeswitchos.project-evidence.v4",
            ) if self.memory_count == 0 && self.memory_bytes == 0 => Ok(()),
            _ => Err("The written memory selection does not match the original preview.".into()),
        }
    }
}
