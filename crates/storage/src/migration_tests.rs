use super::*;
use serde_json::json;

const KEY: [u8; 32] = [87; 32];

fn legacy_store(path: &Path) -> Store {
    let fixture = crate::commit_engine::legacy_fixture::LegacyFixture::new(path, &KEY, 3);
    fixture.commit(
        "direct-chat",
        0,
        "saved-conversation",
        &json!({"conversation":"retained", "nativeSessionId":"historical-only"}),
        &[NewEvent::new(
            "project",
            "check",
            json!({"output":"cobalt passed"}),
        )],
    );
    fixture.finish()
}

#[test]
fn v3_migration_preserves_receipts_search_and_blobs_and_reopens_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let old = legacy_store(&path);
    let receipt = old
        .load_command_evidence("direct-chat", "saved-conversation")
        .unwrap();
    let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
    let reference = blobs.put(b"immutable checkpoint evidence").unwrap();
    let before_blob = fs::read(
        dir.path()
            .join("blobs")
            .join(format!("{}.blob", reference.hash)),
    )
    .unwrap();
    drop(old);
    for _ in 0..2 {
        let current = Store::open(&path, &KEY).unwrap();
        assert_eq!(
            current
                .lock()
                .unwrap()
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        assert_eq!(
            current
                .load_command_evidence("direct-chat", "saved-conversation")
                .unwrap(),
            receipt
        );
        assert_eq!(
            current
                .search_kind("project", "check", "cobalt", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            blobs.get(&reference).unwrap(),
            b"immutable checkpoint evidence"
        );
        assert_eq!(
            fs::read(
                dir.path()
                    .join("blobs")
                    .join(format!("{}.blob", reference.hash))
            )
            .unwrap(),
            before_blob
        );
    }
}

#[test]
fn v3_backup_is_unchanged_and_only_restored_destination_gets_current() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("old.db");
    let old = legacy_store(&path);
    let receipt = old
        .load_command_evidence("direct-chat", "saved-conversation")
        .unwrap();
    let backup = dir.path().join("before-upgrade.backup");
    old.backup_to(&backup).unwrap();
    drop(old);
    let before = Sha256::digest(fs::read(&backup).unwrap());
    let restored = Store::restore_from(&backup, dir.path().join("restored.db"), &KEY).unwrap();
    assert_eq!(
        restored
            .load_command_evidence("direct-chat", "saved-conversation")
            .unwrap(),
        receipt
    );
    assert_eq!(
        restored
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    assert_eq!(Sha256::digest(fs::read(&backup).unwrap()), before);
    assert_eq!(
        open_keyed(&backup, &KEY, true)
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
}

#[test]
fn damaged_format_marker_refuses_open_and_restore_without_creating_destination() {
    let dir = tempfile::tempdir().unwrap();
    for version in [None, Some(1), Some(3)] {
        let path = dir.path().join(format!("bad-{version:?}.db"));
        let store = Store::open(&path, &KEY).unwrap();
        if let Some(version) = version {
            store
                .lock()
                .unwrap()
                .execute("UPDATE storage_format_versions SET version = ?1", [version])
                .unwrap();
        } else {
            store
                .lock()
                .unwrap()
                .execute("DELETE FROM storage_format_versions", [])
                .unwrap();
        }
        drop(store);
        assert!(matches!(
            Store::open(&path, &KEY),
            Err(Error::IntegrityFailed)
        ));
        let target = dir.path().join(format!("destination-{version:?}.db"));
        assert!(Store::restore_from(&path, &target, &KEY).is_err());
        assert!(!target.exists());
    }
}

#[test]
fn failed_v4_migration_keeps_v3_header_and_conversation_receipts() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("interrupted.db");
    let store = legacy_store(&path);
    let receipt = store
        .load_command_evidence("direct-chat", "saved-conversation")
        .unwrap();
    // A conflicting unexpected object makes migration fail inside its transaction.
    store
        .lock()
        .unwrap()
        .execute(
            "CREATE VIEW storage_format_versions AS SELECT 0 AS version",
            [],
        )
        .unwrap();
    drop(store);
    assert!(Store::open(&path, &KEY).is_err());
    let connection = open_keyed(&path, &KEY, false).unwrap();
    assert_eq!(
        connection
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        3
    );
    connection
        .execute("DROP VIEW storage_format_versions", [])
        .unwrap();
    drop(connection);
    let recovered = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        recovered
            .load_command_evidence("direct-chat", "saved-conversation")
            .unwrap(),
        receipt
    );
}

#[test]
fn v5_fence_preserves_v4_evidence_and_rejects_damaged_new_markers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("v4.db");
    let fixture = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, 4);
    fixture.commit("legacy", 0, "immutable", &json!({"keep":true}), &[]);
    let old = fixture.finish();
    let receipt = old.load_command_evidence("legacy", "immutable").unwrap();
    drop(old);
    let migrated = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        migrated
            .load_command_evidence("legacy", "immutable")
            .unwrap(),
        receipt
    );
    assert_eq!(
        migrated
            .lock()
            .unwrap()
            .query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))
            .unwrap(),
        SCHEMA_VERSION
    );
    migrated
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM storage_format_versions WHERE format = 'project_lifecycle'",
            [],
        )
        .unwrap();
    drop(migrated);
    assert!(matches!(
        Store::open(&path, &KEY),
        Err(Error::IntegrityFailed)
    ));
}

#[test]
fn v8_event_index_migrates_older_stores_without_changing_original_bytes() {
    for version in [1_i64, 3, 5, 6, 7] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old-schema.db");
        let fixture =
            crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, version);
        fixture.commit(
            "legacy-original",
            0,
            "legacy-original-command",
            &json!({"retained":true}),
            &[NewEvent::new(
                "project",
                "sourceControlOperation",
                json!({"historical":true}),
            )],
        );
        let old_store = fixture.finish();
        let old = old_store.lock().unwrap();
        let before:(String,String,String) = old.query_row("SELECT request_hash,result_json,projection_json FROM commands WHERE command_id='legacy-original-command'",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        verify_schema(&old, &KEY).unwrap(); // Read-only old backup compatibility.
        drop(old);
        drop(old_store);
        let upgraded = Store::open(&path, &KEY).unwrap();
        let c = upgraded.lock().unwrap();
        assert_eq!(
            c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            SCHEMA_VERSION
        );
        verify_event_kind_index(&c).unwrap();
        let after=c.query_row("SELECT request_hash,result_json,projection_json FROM commands WHERE command_id='legacy-original-command'",[],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?))).unwrap();
        assert_eq!(before, after);
        assert_eq!(
            c.query_row(
                "SELECT payload_json FROM events WHERE project_id='project' AND kind='sourceControlOperation'",
                [],
                |r| r.get::<_, String>(0)
            )
            .unwrap(),
            "{\"historical\":true}"
        );
        drop(c);
        drop(upgraded);
        Store::open(&path, &KEY).unwrap();
    }
}

#[test]
fn schema8_missing_or_substituted_kind_index_refuses_open_without_repair() {
    for replacement in ["", "CREATE INDEX events_kind_sequence ON events(sequence,kind)", "CREATE INDEX events_kind_sequence ON events(kind,sequence) WHERE kind='sourceControlOperation'"] {
        let dir=tempfile::tempdir().unwrap();let path=dir.path().join("indexed.db");
        let store=Store::open(&path,&KEY).unwrap();
        store.lock().unwrap().execute_batch(&format!("DROP INDEX events_kind_sequence;{replacement}")).unwrap();
        drop(store);
        assert!(matches!(Store::open(&path,&KEY),Err(Error::IntegrityFailed)));
        let c=open_keyed(&path,&KEY,true).unwrap();
        assert_eq!(c.query_row("PRAGMA user_version",[],|r|r.get::<_,i64>(0)).unwrap(),SCHEMA_VERSION);
    }
}
