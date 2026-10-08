//! Disposable metadata only. Capturing a head never authenticates its original.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [91; 32];
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("heads.db"), &KEY).unwrap();
    (dir, store)
}
#[test]
fn exact_fixed_union_keeps_projection_only_and_malformed_candidates() {
    let (_dir, store) = fixture();
    for key in [
        "workspace.storage.volume.v1:malformed",
        "integration.workspace.candidate.v1.orphan",
        "artifact.consumption.v1.orphan",
    ] {
        store
            .lock()
            .unwrap()
            .execute("INSERT INTO projections VALUES(?1,1,'{}')", [key])
            .unwrap();
    }
    store
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO projections VALUES('unrelated.private',1,'{}')",
            [],
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let captured = store.observe_workspace_heads(&gate).unwrap();
    assert_eq!(captured.entries().len(), 3);
    assert!(captured.entries().iter().all(|e| e.projection().is_some()));
    assert!(captured
        .entries()
        .iter()
        .any(|e| e.key() == "workspace.storage.volume.v1:malformed"));
    store.validate_workspace_heads(&gate, &captured).unwrap();
}
#[test]
fn projection_inventory_only_survives_missing_original_and_head() {
    let (_dir, store) = fixture();
    let key = format!("workspace.managed.mount.v1:{}", Uuid::new_v4());
    store
        .commit_with_inventory(
            &key,
            0,
            "original-head",
            &json!({"original":true}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&Uuid::new_v4().to_string(), 0),
        )
        .unwrap();
    {
        let c = store.lock().unwrap();
        c.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        c.execute("DELETE FROM projections WHERE projection_key=?1", [&key])
            .unwrap();
        c.execute("DELETE FROM commands WHERE command_id='original-head'", [])
            .unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let captured = store.observe_workspace_heads(&gate).unwrap();
    let entry = captured.entries().iter().find(|v| v.key() == key).unwrap();
    assert!(entry.projection().is_none());
    assert!(entry.inventory.is_some());
}
#[test]
fn same_original_guard_rechecks_bytes_and_refuses_foreign_store() {
    let (_dir, store) = fixture();
    let (_other_dir, other) = fixture();
    let gate = store.dispatch_guard().unwrap();
    let other_gate = other.dispatch_guard().unwrap();
    let captured = store.observe_workspace_heads(&gate).unwrap();
    assert!(store.observe_workspace_heads(&other_gate).is_err());
    assert!(other
        .validate_workspace_heads(&other_gate, &captured)
        .is_err());
    store
        .lock()
        .unwrap()
        .execute(
            "INSERT INTO projections VALUES('workspace.observation-evidence.v1.orphan',1,'{}')",
            [],
        )
        .unwrap();
    assert!(store.validate_workspace_heads(&gate, &captured).is_err());
}
#[test]
fn retained_head_overflow_refuses_instead_of_truncating() {
    let (_dir, store) = fixture();
    store.lock().unwrap().execute_batch("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<4097) INSERT INTO projections SELECT 'validation.workspace.v1.' || printf('%09d',i),1,'{}' FROM n;").unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store.observe_workspace_heads(&gate).is_err());
}
