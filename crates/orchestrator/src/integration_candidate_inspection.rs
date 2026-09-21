//! Historical exact candidate inspection. No live repository reads, application
//! approval, check validation or execution authority are created by these APIs.
use super::*;
use codeswitch_workspace::FileFingerprint;
use std::collections::BTreeMap;
#[path = "integration_candidate_inspection_types.rs"]
mod types;
pub use types::*;

const PAGE_SIZE: usize = 64;
const TEXT_BYTES: usize = 64 * 1024;
const PAGE_BYTES: usize = 1024 * 1024;
const RETAINED_FILE_BYTES: u64 = 4 * 256 * 1024 * 1024;

/// In-memory immutable data only. A broker may retain at most one inspector.
/// Each service read authenticates the current core/project and original receipt.
/// This cannot be deserialized into authority or reconstructed from UI values.
pub struct AuthenticatedIntegrationInspection {
    parts: ComputedCandidate,
    receipt: IntegrationCandidateReceipt,
    entries: Vec<IntegrationInspectionEntry>,
    digest: String,
    retained_file_bytes: u64,
    stop: VolumeCancellation,
}
fn limits() -> IntegrationInspectionLimits {
    IntegrationInspectionLimits {
        page_size: PAGE_SIZE,
        max_text_bytes: TEXT_BYTES,
        max_retained_file_bytes: RETAINED_FILE_BYTES,
    }
}
impl IntegrationCandidates<'_> {
    #[allow(clippy::too_many_arguments)]
    pub fn inspect(
        &self,
        session: &CoreSession,
        project: Uuid,
        id: Uuid,
        expected_revision: u64,
        expected_merge_digest: &str,
        blobs: &BlobStore,
        stop: &VolumeCancellation,
    ) -> Result<AuthenticatedIntegrationInspection> {
        if expected_revision != 1 || !hash(expected_merge_digest) {
            return Err(invalid());
        }
        checkpoint(stop)?;
        let (receipt, inputs) = {
            let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
            registered(self.coordinator, session, project)?;
            read_index(&self.coordinator.store, project)?;
            let receipt = read_record(&self.coordinator.store, project, id)?.ok_or_else(invalid)?;
            if receipt.record.revision != expected_revision
                || receipt.record.merge_digest != expected_merge_digest
            {
                return Err(invalid());
            }
            let inputs = historical_inputs(self.coordinator, &receipt.record)?;
            (receipt, inputs)
        };
        let frozen = blobs.get(&receipt.record.frozen_record).map_err(persist)?;
        let parts = compute_retained(
            self.coordinator,
            session,
            &receipt.record.request,
            &inputs,
            blobs,
            stop,
        )?;
        if frozen_bytes(&parts.merge, stop)? != frozen
            || !matches_result(&receipt.record, &parts.merge)
        {
            return Err(invalid());
        }
        let retained_file_bytes = parts
            .baseline
            .total_bytes()
            .checked_add(parts.left.snapshot().total_bytes())
            .and_then(|n| n.checked_add(parts.right.snapshot().total_bytes()))
            .and_then(|n| {
                n.checked_add(parts.merge.candidate().map_or(0, |c| c.record().raw_bytes))
            })
            .filter(|n| *n <= RETAINED_FILE_BYTES)
            .ok_or_else(invalid)?;
        let entries = manifest(&parts, stop)?;
        // Explicit version prevents changed inspection policy from silently
        // reinterpreting an old selection. Frozen candidate format is unchanged.
        let digest = inspection_digest(
            &(
                "integrationInspectionV1",
                &receipt.record,
                &receipt.source,
                limits(),
                &entries,
            ),
            stop,
        )?;
        let inspection = AuthenticatedIntegrationInspection {
            parts,
            receipt,
            entries,
            digest,
            retained_file_bytes,
            stop: stop.clone(),
        };
        self.verify_inspection(session, &inspection, &inspection.digest)?;
        Ok(inspection)
    }
    pub fn inspection_summary(
        &self,
        session: &CoreSession,
        inspection: &AuthenticatedIntegrationInspection,
    ) -> Result<IntegrationInspectionSummary> {
        self.verify_inspection(session, inspection, &inspection.digest)?;
        Ok(IntegrationInspectionSummary {
            version: 1,
            receipt: inspection.receipt.clone(),
            inspection_digest: inspection.digest.clone(),
            total_paths: inspection.entries.len(),
            retained_file_bytes: inspection.retained_file_bytes,
            limits: limits(),
            history_only: true,
            execution_available: false,
        })
    }
    pub fn inspection_page(
        &self,
        session: &CoreSession,
        inspection: &AuthenticatedIntegrationInspection,
        expected_digest: &str,
        after: usize,
        limit: usize,
    ) -> Result<IntegrationInspectionPage> {
        if limit == 0 || limit > PAGE_SIZE || after > inspection.entries.len() {
            return Err(invalid());
        }
        self.verify_inspection(session, inspection, expected_digest)?;
        let mut end = after;
        let mut size = 0;
        for entry in inspection.entries.iter().skip(after).take(limit) {
            checkpoint(&inspection.stop)?;
            let bytes = encoded_size(entry)?;
            if size + bytes > PAGE_BYTES {
                if end == after {
                    return Err(invalid());
                }
                break;
            }
            size += bytes;
            end += 1;
        }
        let result = IntegrationInspectionPage {
            project_id: inspection
                .receipt
                .record
                .request
                .selection
                .expected_project_id,
            candidate_id: inspection.receipt.record.candidate_id,
            merge_digest: inspection.receipt.record.merge_digest.clone(),
            inspection_digest: inspection.digest.clone(),
            after,
            total_paths: inspection.entries.len(),
            entries: inspection.entries[after..end].to_vec(),
            next_after: (end < inspection.entries.len()).then_some(end),
        };
        self.verify_inspection(session, inspection, expected_digest)?;
        Ok(result)
    }
    pub fn inspection_file(
        &self,
        session: &CoreSession,
        inspection: &AuthenticatedIntegrationInspection,
        expected_digest: &str,
        entry_id: &str,
    ) -> Result<IntegrationInspectionFile> {
        if !hash(entry_id) {
            return Err(invalid());
        }
        self.verify_inspection(session, inspection, expected_digest)?;
        let entry = inspection
            .entries
            .iter()
            .find(|e| e.entry_id == entry_id)
            .ok_or_else(invalid)?;
        let p = &inspection.parts;
        let sides = IntegrationInspectionSides {
            baseline: side(p.baseline.files(), entry, &entry.baseline)?,
            left: side(p.left.snapshot().files(), entry, &entry.left)?,
            right: side(p.right.snapshot().files(), entry, &entry.right)?,
            merged: match p.merge.candidate() {
                Some(tree) => side(tree.files(), entry, &entry.merged)?,
                None => absent(),
            },
        };
        let result = IntegrationInspectionFile {
            project_id: inspection
                .receipt
                .record
                .request
                .selection
                .expected_project_id,
            candidate_id: inspection.receipt.record.candidate_id,
            merge_digest: inspection.receipt.record.merge_digest.clone(),
            inspection_digest: inspection.digest.clone(),
            entry: entry.clone(),
            sides,
        };
        self.verify_inspection(session, inspection, expected_digest)?;
        Ok(result)
    }
    fn verify_inspection(
        &self,
        session: &CoreSession,
        inspection: &AuthenticatedIntegrationInspection,
        expected_digest: &str,
    ) -> Result<()> {
        checkpoint(&inspection.stop)?;
        if expected_digest != inspection.digest {
            return Err(invalid());
        }
        let _gate = self.coordinator.store.dispatch_guard().map_err(persist)?;
        let record = &inspection.receipt.record;
        let project = record.request.selection.expected_project_id;
        registered(self.coordinator, session, project)?;
        read_index(&self.coordinator.store, project)?;
        let saved = read_record(&self.coordinator.store, project, record.candidate_id)?
            .ok_or_else(invalid)?;
        historical_inputs(self.coordinator, &saved.record)?;
        if json(&saved.record)? != json(record)? || saved.source != inspection.receipt.source {
            return Err(invalid());
        }
        checkpoint(&inspection.stop)
    }
}
fn fingerprints<'a>(
    files: impl Iterator<Item = (&'a str, &'a [u8], bool)>,
    stop: &VolumeCancellation,
) -> Result<BTreeMap<&'a str, FileFingerprint>> {
    files
        .map(|(path, bytes, executable)| {
            checkpoint(stop)?;
            let value = FileFingerprint::from_bytes(bytes, executable).map_err(|_| invalid())?;
            checkpoint(stop)?;
            Ok((path, value))
        })
        .collect()
}
fn manifest(
    parts: &ComputedCandidate,
    stop: &VolumeCancellation,
) -> Result<Vec<IntegrationInspectionEntry>> {
    let baseline = fingerprints(parts.baseline.files(), stop)?;
    let left = fingerprints(parts.left.snapshot().files(), stop)?;
    let right = fingerprints(parts.right.snapshot().files(), stop)?;
    let merged = parts
        .merge
        .candidate()
        .map(|c| fingerprints(c.files(), stop))
        .transpose()?
        .unwrap_or_default();
    let conflicts: BTreeMap<_, _> = parts
        .merge
        .record()
        .conflicts
        .iter()
        .map(|c| (c.path.as_str(), c))
        .collect();
    let paths: BTreeSet<_> = baseline
        .keys()
        .chain(left.keys())
        .chain(right.keys())
        .chain(merged.keys())
        .chain(conflicts.keys())
        .copied()
        .collect();
    let clean = parts.merge.candidate().is_some();
    let mut entries = Vec::new();
    for path in paths {
        checkpoint(stop)?;
        let b = baseline.get(path);
        let l = left.get(path);
        let r = right.get(path);
        let m = merged.get(path);
        let conflict = conflicts.get(path);
        if (clean && b == m) || (!clean && b == l && b == r && conflict.is_none()) {
            continue;
        }
        let target = if clean {
            m
        } else if b != l {
            l
        } else {
            r
        };
        let change = if conflict.is_some() {
            IntegrationInspectionChange::Conflict
        } else {
            change(b, target)
        };
        let mut entry = IntegrationInspectionEntry {
            entry_id: String::new(),
            path: path.to_owned(),
            change,
            conflict_reasons: conflict.map_or_else(Vec::new, |c| c.reasons.clone()),
            collision_root: conflict.and_then(|c| c.collision_root.clone()),
            baseline: b.cloned(),
            left: l.cloned(),
            right: r.cloned(),
            merged: m.cloned(),
        };
        entry.entry_id = inspection_digest(
            &("integrationInspectionEntryV1", parts.merge.digest(), &entry),
            stop,
        )?;
        entries.push(entry);
    }
    Ok(entries)
}
fn change(
    before: Option<&FileFingerprint>,
    after: Option<&FileFingerprint>,
) -> IntegrationInspectionChange {
    match (before, after) {
        (None, Some(_)) => IntegrationInspectionChange::Added,
        (Some(_), None) => IntegrationInspectionChange::Deleted,
        (Some(a), Some(b))
            if a.content_hash == b.content_hash
                && a.bytes == b.bytes
                && a.executable != b.executable =>
        {
            IntegrationInspectionChange::ModeOnly
        }
        _ => IntegrationInspectionChange::Modified,
    }
}
fn absent() -> IntegrationInspectionSide {
    IntegrationInspectionSide {
        kind: IntegrationInspectionContent::Absent,
        fingerprint: None,
        text: None,
    }
}
fn side<'a>(
    files: impl Iterator<Item = (&'a str, &'a [u8], bool)>,
    entry: &IntegrationInspectionEntry,
    fingerprint: &Option<FileFingerprint>,
) -> Result<IntegrationInspectionSide> {
    let file = files.into_iter().find(|(path, _, _)| *path == entry.path);
    let Some((_, bytes, mode)) = file else {
        return if fingerprint.is_none() {
            Ok(absent())
        } else {
            Err(invalid())
        };
    };
    let expected = fingerprint.as_ref().ok_or_else(invalid)?;
    if expected.bytes != bytes.len() as u64 || expected.executable != mode {
        return Err(invalid());
    }
    let (kind, text) = if bytes.len() > TEXT_BYTES {
        (IntegrationInspectionContent::TooLarge, None)
    } else {
        match std::str::from_utf8(bytes) {
            Ok(text)
                if !text
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) =>
            {
                (IntegrationInspectionContent::Text, Some(text.to_owned()))
            }
            _ => (IntegrationInspectionContent::Binary, None),
        }
    };
    Ok(IntegrationInspectionSide {
        kind,
        fingerprint: fingerprint.clone(),
        text,
    })
}
fn encoded_size(value: &impl Serialize) -> Result<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= PAGE_BYTES)
                .ok_or_else(|| std::io::Error::other("inspection page bound"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).map_err(|_| invalid())?;
    Ok(count.0)
}
fn inspection_digest(value: &impl Serialize, stop: &VolumeCancellation) -> Result<String> {
    struct HashWriter<'a> {
        hash: Sha256,
        bytes: usize,
        stop: &'a VolumeCancellation,
    }
    impl std::io::Write for HashWriter<'_> {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if self.stop.is_cancelled() {
                return Err(std::io::Error::other("inspection stopped"));
            }
            self.bytes = self
                .bytes
                .checked_add(bytes.len())
                .filter(|n| *n <= 128 * 1024 * 1024)
                .ok_or_else(|| std::io::Error::other("inspection metadata limit"))?;
            self.hash.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter {
        hash: Sha256::new(),
        bytes: 0,
        stop,
    };
    serde_json::to_writer(&mut writer, value).map_err(|_| invalid())?;
    checkpoint(stop)?;
    Ok(format!("{:x}", writer.hash.finalize()))
}
