use super::*;
fn export() -> HistoryExportView {
    let content = "{\"format\":\"codeswitchos.history.v1\",\"text\":\"雪\\r\\n\"}".to_string();
    HistoryExportView {
        project_id: Uuid::new_v4(),
        project_revision: 7,
        history_revision: 11,
        file_name: "selected-history.codeswitchos.json".into(),
        format: "codeswitchos.history.v1".into(),
        content_hash: format!("{:x}", Sha256::digest(content.as_bytes())),
        content,
        document_count: 1,
        raw_bytes: 5,
        execution_available: false,
    }
}
#[test]
fn cancelled_save_preserves_original_hash_and_scope_without_write_claim() {
    let original = export();
    let expected = original.content_hash.clone();
    let origin = original.project_id;
    let result = result(original, None);
    assert_eq!(result.status, "cancelled");
    assert_eq!(result.written_bytes, 0);
    assert_eq!(result.content_hash, expected);
    assert_eq!(result.project_id, origin);
}
#[test]
fn renamed_chosen_output_is_returned_and_contains_exact_export_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("my-chosen-history.json");
    let original = export();
    let expected = original.content.as_bytes().to_vec();
    let name = write_new_file(&path, &original).unwrap();
    let result = result(original, Some(name));
    assert_eq!(result.file_name, "my-chosen-history.json");
    assert_eq!(result.status, "saved");
    assert_eq!(result.written_bytes, expected.len());
    assert_eq!(std::fs::read(path).unwrap(), expected);
}
#[test]
fn existing_files_and_symlinks_are_never_overwritten() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let existing = parent.join("existing.json");
    std::fs::write(&existing, b"keep").unwrap();
    assert!(write_new_file(&existing, &export())
        .unwrap_err()
        .contains("already exists"));
    assert_eq!(std::fs::read(&existing).unwrap(), b"keep");
    let link = parent.join("linked.json");
    symlink(&existing, &link).unwrap();
    assert!(write_new_file(&link, &export()).is_err());
    assert_eq!(std::fs::read(existing).unwrap(), b"keep");
}
#[test]
fn directory_alias_is_rejected_before_any_file_is_created() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    let actual = parent.join("actual");
    std::fs::create_dir(&actual).unwrap();
    let alias = parent.join("alias");
    symlink(&actual, &alias).unwrap();
    assert!(write_new_file(&alias.join("history.json"), &export()).is_err());
    assert!(!actual.join("history.json").exists());
}
#[test]
fn invalid_export_hash_is_rejected_before_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("out.json");
    let mut invalid = export();
    invalid.content_hash = "0".repeat(64);
    assert!(write_new_file(&path, &invalid).is_err());
    assert!(!path.exists());
}
#[test]
fn equal_length_content_drift_fails_original_fd_readback() {
    use std::fs::OpenOptions;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("out.json");
    let original = export();
    write_new_file(&path, &original).unwrap();
    let mut held = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    held.write_all(&vec![b'!'; original.content.len()]).unwrap();
    held.sync_all().unwrap();
    assert!(verify_written(&mut held, &original).is_err());
    assert!(path.exists());
}
#[test]
fn partial_write_reports_exact_observed_count_without_claiming_rollback() {
    struct Fails {
        bytes: Vec<u8>,
    }
    impl Write for Fails {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.bytes.len() == 3 {
                return Err(io::Error::other("synthetic write failure"));
            }
            let n = bytes.len().min(3 - self.bytes.len());
            self.bytes.extend_from_slice(&bytes[..n]);
            Ok(n)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Fails { bytes: vec![] };
    let (written, _) = write_bytes(&mut writer, b"complete bytes").unwrap_err();
    assert_eq!(written, 3);
    assert_eq!(writer.bytes, b"com");
}

#[test]
fn renderer_incompatible_basename_is_rejected_before_creation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir
        .path()
        .canonicalize()
        .unwrap()
        .join("history\\backup.json");
    assert!(write_new_file(&path, &export()).is_err());
    assert!(!path.exists());
}
