//! Exact optional-slot absence over genuine Store evidence. These synthetic
//! payloads qualify the capture accessor only, not a native release or grant.
use super::*;
const DB_KEY: [u8; 32] = [94; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    run: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("state.db"), &DB_KEY).unwrap();
        let run = Uuid::new_v4();
        store
            .commit_with_inventory(
                &format!("{PREFIX}{run}"),
                0,
                &format!("direct-chat-writer:{run}:1"),
                &serde_json::json!({"run":run}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&run.to_string(), 0),
            )
            .unwrap();
        Self { dir, store, run }
    }
    fn registration(&self) {
        self.store
            .commit_with_inventory(
                ACTIVITY_PRIMARY,
                0,
                &format!("project-run-registration:v1:{}", self.run),
                &serde_json::json!({"run":self.run}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&self.run.to_string(), 0),
            )
            .unwrap();
    }
    fn absent(&self) -> bool {
        let guard = self.store.dispatch_guard().unwrap();
        self.store
            .observe_direct_chat_writer_keys(&guard)
            .unwrap()
            .entries()[0]
            .registration_command_absent()
    }
}

#[test]
fn genuine_missing_optional_registration_is_distinct_from_any_original_receipt() {
    let f = Fixture::new();
    assert!(f.absent());
    f.registration();
    assert!(!f.absent());
}
#[test]
fn lost_registration_body_with_retained_inventory_or_commit_never_means_absent_after_reopen() {
    for retain_commit in [false, true] {
        let f = Fixture::new();
        f.registration();
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            let id = format!("project-run-registration:v1:{}", f.run);
            c.execute("DELETE FROM commands WHERE command_id=?1", [&id])
                .unwrap();
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [ACTIVITY_PRIMARY],
            )
            .unwrap();
            c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[ACTIVITY_PRIMARY]).unwrap();
            if retain_commit {
                c.execute("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",[&id]).unwrap();
            } else {
                c.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [&id],
                )
                .unwrap();
            }
        }
        let Fixture { dir, store, run } = f;
        drop(store);
        let store = Store::open(dir.path().join("state.db"), &DB_KEY).unwrap();
        assert!(!Fixture { dir, store, run }.absent());
    }
}
#[test]
fn changed_original_slot_invalidates_retained_observation_instead_of_rebinding_absence() {
    let f = Fixture::new();
    let guard = f.store.dispatch_guard().unwrap();
    let old = f.store.observe_direct_chat_writer_keys(&guard).unwrap();
    assert!(old.entries()[0].registration_command_absent());
    drop(guard);
    f.registration();
    let guard = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .validate_direct_chat_writer_keys(&guard, &old)
        .is_err());
    assert!(!f
        .store
        .observe_direct_chat_writer_keys(&guard)
        .unwrap()
        .entries()[0]
        .registration_command_absent());
}

#[test]
fn malformed_or_future_private_command_state_never_decodes_as_absent() {
    let f = Fixture::new();
    for state in [
        Value::Null,
        serde_json::json!([format!("project-run-registration:v1:{}", f.run), null, null]),
        serde_json::json!([
            format!("project-run-registration:v1:{}", f.run),
            null,
            null,
            null,
            "future"
        ]),
        serde_json::json!([
            format!("project-run-registration:v1:{}", Uuid::new_v4()),
            null,
            null,
            null
        ]),
    ] {
        let guard = f.store.dispatch_guard().unwrap();
        let mut captured = f.store.observe_direct_chat_writer_keys(&guard).unwrap();
        // Accessor decoding only; modifying private bytes does not produce a
        // valid capsule MAC or a native observation/settlement capability.
        captured.entries[0].registration_state = state;
        assert!(!captured.entries()[0].registration_command_absent());
        assert!(f
            .store
            .validate_direct_chat_writer_keys(&guard, &captured)
            .is_err());
    }
}
