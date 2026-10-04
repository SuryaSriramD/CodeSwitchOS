use super::*;
use serde_json::json;
use std::os::unix::fs::{symlink, PermissionsExt};

const KEY: [u8; 32] = [43; 32];

fn fixture() -> (tempfile::TempDir, PathBuf, File, PathBuf) {
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("application");
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    let store = Store::open(root.join("projects.db"), &KEY).unwrap();
    store
        .commit(
            "chat",
            0,
            "original-input",
            &json!({"text":"keep original"}),
            &[],
        )
        .unwrap();
    crate::BlobStore::open(root.join("blobs"), &KEY)
        .unwrap()
        .put(b"saved checkpoint")
        .unwrap();
    store
        .lock()
        .unwrap()
        .execute_batch("DROP TABLE storage_format_versions; PRAGMA user_version=3;")
        .unwrap();
    drop(store);
    let dir = Directory::open(&root).unwrap();
    let (lock, _) =
        acquire_application_lock(&dir, &Budget::new(BackupOptions::default()).unwrap()).unwrap();
    let backups = parent.path().join("recovery");
    (parent, root, lock, backups)
}

fn schema(root: &Path) -> u64 {
    let c = crate::open_keyed(&root.join("projects.db"), &KEY, true).unwrap();
    c.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

#[test]
fn legacy_upgrade_authenticates_full_backup_before_migration_and_current_reopen_adds_none() {
    let (_temp, root, lock, backups) = fixture();
    let request = Uuid::new_v4();
    let (store, receipt) = open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        request,
        BackupOptions::default(),
    )
    .unwrap();
    let receipt = receipt.unwrap();
    assert_eq!(receipt.source_schema, 3);
    assert_eq!(receipt.target_schema, crate::SCHEMA_VERSION as u64);
    assert_eq!(receipt.summary.schema_version, 3);
    assert_eq!(receipt.summary.blob_count, 1);
    assert!(!receipt.summary.execution_available);
    assert_eq!(
        inspect_backup(&receipt.package, &KEY, BackupOptions::default()).unwrap(),
        receipt.summary
    );
    assert_eq!(
        store.load_projection("chat").unwrap().unwrap().value,
        json!({"text":"keep original"})
    );
    assert!(store
        .load_command_evidence("chat", "original-input")
        .unwrap()
        .is_some());
    store.integrity_check().unwrap();
    drop(store);
    let (_, again) = open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert!(again.is_none());
    assert_eq!(fs::read_dir(&backups).unwrap().count(), 1);
}

#[test]
fn cancellation_wrong_key_and_backup_destination_failure_never_migrate() {
    let (_temp, root, lock, backups) = fixture();
    let stop = BackupStop::new();
    stop.cancel();
    assert!(matches!(
        open_with_upgrade_backup(
            &root,
            &backups,
            &KEY,
            &lock,
            Uuid::new_v4(),
            BackupOptions {
                stop,
                ..BackupOptions::default()
            }
        ),
        Err(BackupError::Interrupted)
    ));
    assert_eq!(schema(&root), 3);
    assert!(open_with_upgrade_backup(
        &root,
        &backups,
        &[44; 32],
        &lock,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert_eq!(schema(&root), 3);
    fs::write(&backups, b"not a directory").unwrap();
    assert!(open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert_eq!(schema(&root), 3);
}

#[test]
fn substituted_lock_symlink_and_nonprivate_backup_parent_are_refused() {
    let (temp, root, lock, backups) = fixture();
    let foreign = File::create(temp.path().join("unrelated.lock")).unwrap();
    assert!(matches!(
        open_with_upgrade_backup(
            &root,
            &backups,
            &KEY,
            &foreign,
            Uuid::new_v4(),
            BackupOptions::default()
        ),
        Err(BackupError::Drift)
    ));
    let actual = temp.path().join("real-recovery");
    fs::DirBuilder::new().mode(0o700).create(&actual).unwrap();
    symlink(&actual, &backups).unwrap();
    assert!(open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    fs::remove_file(&backups).unwrap();
    fs::DirBuilder::new().mode(0o700).create(&backups).unwrap();
    fs::set_permissions(&backups, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        Uuid::new_v4(),
        BackupOptions::default()
    )
    .is_err());
    assert_eq!(schema(&root), 3);
    assert_eq!(fs::metadata(&backups).unwrap().mode() & 0o777, 0o755);
}

#[test]
fn future_schema_is_refused_without_backup_or_mutation() {
    let (_temp, root, lock, backups) = fixture();
    let c = crate::open_keyed(&root.join("projects.db"), &KEY, false).unwrap();
    c.pragma_update(None, "user_version", crate::SCHEMA_VERSION + 1)
        .unwrap();
    drop(c);
    assert!(matches!(
        open_with_upgrade_backup(
            &root,
            &backups,
            &KEY,
            &lock,
            Uuid::new_v4(),
            BackupOptions::default()
        ),
        Err(BackupError::Storage(Error::UnsupportedSchema { .. }))
    ));
    assert_eq!(schema(&root), crate::SCHEMA_VERSION as u64 + 1);
    assert!(!backups.exists());
}

#[test]
fn full_backup_limits_fail_closed_and_preserve_interrupted_attempt() {
    let (_temp, root, lock, backups) = fixture();
    let request = Uuid::new_v4();
    let options = BackupOptions {
        limits: BackupLimits {
            max_database_bytes: 1,
            ..BackupLimits::default()
        },
        ..BackupOptions::default()
    };
    assert!(open_with_upgrade_backup(&root, &backups, &KEY, &lock, request, options).is_err());
    assert_eq!(schema(&root), 3);
    let retained = fs::read_dir(&backups)
        .unwrap()
        .collect::<std::io::Result<Vec<_>>>()
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert!(open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        request,
        BackupOptions::default()
    )
    .is_err());
    assert_eq!(schema(&root), 3);
    let (_, successful) = open_with_upgrade_backup(
        &root,
        &backups,
        &KEY,
        &lock,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    assert!(successful.is_some());
    assert!(retained[0].path().exists());
}
