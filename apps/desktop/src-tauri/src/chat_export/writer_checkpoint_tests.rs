use super::*;
use uuid::Uuid;
fn row(index: u32) -> ArchiveExportCheckpointRow {
    ArchiveExportCheckpointRow {
        index,
        project_id: Uuid::from_u128(1),
        selector: ArchiveExportCheckpointSelector {
            conversation_id: Uuid::from_u128(2 + u128::from(index)),
            checkpoint_command_id: Uuid::from_u128(20 + u128::from(index)),
            expected_digest: "a".repeat(64),
            expected_sources: None,
        },
        source_digest: "b".repeat(64),
        normalized: serde_json::to_vec(
            &json!({"storedCheckpoint":index,"executionAvailable":false}),
        )
        .unwrap(),
    }
}
fn seal(rows: &[ArchiveExportCheckpointRow]) -> ArchiveExportPreviewSeal {
    ArchiveExportPreviewSeal {
        memory: None,
        format: "codeswitchos.project-evidence.v4".into(),
        project_id: Uuid::from_u128(1),
        lifecycle_generation: 0,
        through_sequence: 0,
        totals: ArchiveExportTotals::default(),
        evidence_digest: "c".repeat(64),
        preview_digest: "d".repeat(64),
        domain_coverage: vec![],
        omissions: vec!["Only explicitly selected checkpoints; active memory omitted".into()],
        checkpoints: Some(ArchiveExportCheckpointSelection {
            preview_operation_id: Uuid::from_u128(90),
            codec: "codeswitchos.continuation-checkpoint.evidence.v1".into(),
            count: rows.len() as u32,
            selectors: rows.iter().map(|r| r.selector.clone()).collect(),
            normalized_bytes: rows.iter().map(|r| r.normalized.len() as u64).sum(),
            digest: "e".repeat(64),
            max_selected: 16,
            max_normalized_bytes: 1048576,
        }),
    }
}
fn plain(effect: &mut dyn FnMut() -> Result<()>) -> Result<()> {
    effect()
}
fn output(dir: &tempfile::TempDir) -> (std::path::PathBuf, BundleWriter) {
    let path = dir.path().canonicalize().unwrap().join("selected.tar");
    let writer = BundleWriter::create(Destination::open(&path).unwrap(), &mut plain).unwrap();
    (path, writer)
}
fn members(path: &std::path::Path) -> Vec<(String, Vec<u8>)> {
    let bytes = std::fs::read(path).unwrap();
    let mut offset = 0;
    let mut out = vec![];
    while offset + 512 <= bytes.len() && bytes[offset] != 0 {
        let h = &bytes[offset..offset + 512];
        let name = std::str::from_utf8(&h[..100])
            .unwrap()
            .trim_end_matches('\0')
            .to_owned();
        let size = usize::from_str_radix(
            std::str::from_utf8(&h[124..136])
                .unwrap()
                .trim_matches(['\0', ' ']),
            8,
        )
        .unwrap();
        let start = offset + 512;
        out.push((name, bytes[start..start + size].to_vec()));
        offset = start + size.div_ceil(512) * 512;
    }
    out
}
#[test]
fn checkpoint_parts_have_separate_identity_and_manifest_is_last() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut writer) = output(&dir);
    let rows = [row(0), row(1)];
    writer.write_checkpoint_rows(&rows, &mut plain).unwrap();
    assert_eq!(writer.progress().part_count, 2);
    assert_eq!(writer.progress().retained_blob_files, 0);
    let manifest = writer
        .prepare_manifest(Uuid::new_v4(), &seal(&rows), &mut plain)
        .unwrap();
    writer.write_final_manifest(&manifest).unwrap();
    let entries = members(&path);
    assert_eq!(entries.len(), 4);
    assert!(entries[0].0.starts_with("checkpoints-"));
    assert!(entries[1].0.starts_with("checkpoint-objects-"));
    assert!(entries[2].0.starts_with("index-"));
    assert_eq!(entries[3].0, "manifest.json");
    for line in entries[1]
        .1
        .split(|b| *b == b'\n')
        .filter(|v| !v.is_empty())
    {
        let v: serde_json::Value = serde_json::from_slice(line).unwrap();
        assert_eq!(
            v["format"],
            "codeswitchos.project-evidence.selected-object.v1"
        );
        assert!(v.get("sourceSequence").is_none() && v.get("eventId").is_none());
        assert_eq!(v["rawProviderEvidenceAvailable"], false);
    }
    let v: serde_json::Value = serde_json::from_slice(&entries[3].1).unwrap();
    assert_eq!(v["format"], "codeswitchos.project-evidence.tar.v4");
    assert_eq!(v["selection"]["checkpoints"]["count"], 2);
    assert_eq!(v["partsIndexes"]["entries"], 2);
    let bytes = std::fs::read(path).unwrap();
    assert!(bytes[bytes.len() - 1024..].iter().all(|b| *b == 0));
}
#[test]
fn invalid_index_or_byte_budget_refuses_before_first_checkpoint_write() {
    for overflow in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut writer) = output(&dir);
        let mut row = row(if overflow { 0 } else { 1 });
        if overflow {
            row.normalized = vec![b'x'; 512 * 1024 + 1];
        }
        assert!(writer.write_checkpoint_rows(&[row], &mut plain).is_err());
        assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
    }
}
#[test]
fn legacy_manifest_cannot_claim_selected_bytes_and_changed_prefix_refuses_final_seal() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut writer) = output(&dir);
    let rows = [row(0)];
    writer.write_checkpoint_rows(&rows, &mut plain).unwrap();
    let mut legacy = seal(&rows);
    legacy.format = "codeswitchos.project-evidence.v3".into();
    legacy.checkpoints = None;
    assert!(writer
        .prepare_manifest(Uuid::new_v4(), &legacy, &mut plain)
        .is_err());
    let file = OpenOptions::new().write(true).open(&path).unwrap();
    file.write_at(b"!", 512).unwrap();
    file.sync_all().unwrap();
    assert!(writer
        .prepare_manifest(Uuid::new_v4(), &seal(&rows), &mut plain)
        .is_err());
    assert!(!members(&path).iter().any(|v| v.0 == "manifest.json"));
}

#[test]
fn memory_parts_preserve_selected_provenance_and_finish_with_v5_manifest() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut writer) = output(&dir);
    let memory=ArchiveExportMemoryRow{index:0,project_id:Uuid::from_u128(1),source_digest:"a".repeat(64),normalized:serde_json::to_vec(&json!({"schema":"codeswitchos.learning-memory.evidence.v1","kind":"activeLearningSelection","executionAvailable":false,"omissions":["Historical observation; no execution grant"]})).unwrap()};
    let bytes = memory.normalized.len() as u64;
    writer.write_memory_rows(&[memory], &mut plain).unwrap();
    let mut selected = seal(&[]);
    selected.format = "codeswitchos.project-evidence.v5".into();
    selected.checkpoints = None;
    selected.memory = Some(ArchiveExportMemorySelection {
        preview_operation_id: Uuid::new_v4(),
        codec: "codeswitchos.learning-memory.evidence.v1".into(),
        count: 1,
        active_selection_revision: Some(1),
        controls: vec![],
        normalized_bytes: bytes,
        digest: "d".repeat(64),
        max_selected: 17,
        max_normalized_bytes: 1048576,
    });
    let manifest = writer
        .prepare_manifest(Uuid::new_v4(), &selected, &mut plain)
        .unwrap();
    writer.write_final_manifest(&manifest).unwrap();
    let entries = members(&path);
    assert_eq!(entries.len(), 4);
    assert!(entries[0].0.starts_with("memory-"));
    assert!(entries[1].0.starts_with("memory-objects-"));
    assert_eq!(entries[3].0, "manifest.json");
    let objects: serde_json::Value = serde_json::from_slice(&entries[1].1).unwrap();
    assert_eq!(objects["domain"], "selectedLearningMemory");
    assert_eq!(objects["selectionIndex"], 0);
    assert!(objects.get("eventId").is_none());
    let manifest: serde_json::Value = serde_json::from_slice(&entries[3].1).unwrap();
    assert_eq!(manifest["format"], "codeswitchos.project-evidence.tar.v5");
    assert_eq!(manifest["selection"]["memory"]["count"], 1);
}
#[test]
fn memory_aggregate_and_original_order_are_checked_before_any_part_write() {
    for overflow in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut writer) = output(&dir);
        let row = ArchiveExportMemoryRow {
            index: if overflow { 0 } else { 1 },
            project_id: Uuid::from_u128(1),
            source_digest: "a".repeat(64),
            normalized: vec![b'x'; if overflow { 1048577 } else { 1 }],
        };
        assert!(writer.write_memory_rows(&[row], &mut plain).is_err());
        assert_eq!(std::fs::metadata(path).unwrap().len(), 0);
        assert_eq!(writer.progress().part_count, 0);
    }
}
