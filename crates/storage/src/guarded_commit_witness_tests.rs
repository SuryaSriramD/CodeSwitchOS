use super::*;

fn fixture() -> (
    tempfile::TempDir,
    Store,
    Value,
    Vec<NewEvent>,
    Vec<ProjectionGuard>,
) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("store.db"), &[89; 32]).unwrap();
    let value = serde_json::json!({"revision":1,"original":"private"});
    let events = vec![NewEvent::new(
        "fixture",
        "intent",
        serde_json::json!({"revision":1}),
    )];
    let guards = vec![ProjectionGuard {
        key: "fence".into(),
        expected_revision: 0,
    }];
    let gate = store.dispatch_guard().unwrap();
    store
        .commit_guarded_with_dispatch(&gate, "intent", 0, "original", &value, &events, &guards)
        .unwrap();
    drop(gate);
    (dir, store, value, events, guards)
}
#[test]
fn exact_post_anchor_witness_survives_unrelated_later_updates_without_writing() {
    let (_dir, store, value, events, guards) = fixture();
    let gate = store.dispatch_guard().unwrap();
    let witness = store
        .observe_guarded_commit_with_dispatch(
            &gate, "intent", 0, "original", &value, &events, &guards,
        )
        .unwrap();
    store
        .commit_guarded_with_dispatch(
            &gate,
            "intent",
            1,
            "later",
            &serde_json::json!({"revision":2}),
            &[],
            &[],
        )
        .unwrap();
    let before = store.load_projection("intent").unwrap();
    store
        .validate_guarded_commit_witness(&gate, &witness)
        .unwrap();
    assert_eq!(store.load_projection("intent").unwrap(), before);
    assert_eq!(witness.command_id(), "original");
}
#[test]
fn witness_requires_exact_original_recipe_and_same_physical_store_instance() {
    let (dir, store, value, events, guards) = fixture();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .observe_guarded_commit_with_dispatch(
            &gate, "intent", 1, "original", &value, &events, &guards
        )
        .is_err());
    assert!(store
        .observe_guarded_commit_with_dispatch(&gate, "intent", 0, "original", &value, &[], &guards)
        .is_err());
    assert!(store
        .observe_guarded_commit_with_dispatch(&gate, "intent", 0, "original", &value, &events, &[])
        .is_err());
    let witness = store
        .observe_guarded_commit_with_dispatch(
            &gate, "intent", 0, "original", &value, &events, &guards,
        )
        .unwrap();
    drop(gate);
    let other = Store::open(dir.path().join("store.db"), &[89; 32]).unwrap();
    let gate = other.dispatch_guard().unwrap();
    assert!(other
        .validate_guarded_commit_witness(&gate, &witness)
        .is_err());
}
#[test]
fn missing_original_q_or_private_footprint_cannot_validate_equal_current_projection() {
    for removal in 0..3 {
        let (_dir, store, value, events, guards) = fixture();
        let gate = store.dispatch_guard().unwrap();
        let witness = store
            .observe_guarded_commit_with_dispatch(
                &gate, "intent", 0, "original", &value, &events, &guards,
            )
            .unwrap();
        let before = store.load_projection("intent").unwrap();
        {
            let connection = store.lock().unwrap();
            connection
                .pragma_update(None, "foreign_keys", "OFF")
                .unwrap();
            let command: String = if removal == 1 {
                connection.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')='original'",[],|row| row.get(0)).unwrap()
            } else if removal == 2 {
                connection.query_row("SELECT json_extract(projection_json,'$.footprint.command') FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')='original'",[],|row| row.get(0)).unwrap()
            } else {
                "original".into()
            };
            assert_eq!(
                connection
                    .execute("DELETE FROM commands WHERE command_id=?1", [command])
                    .unwrap(),
                1
            );
        }
        assert!(store
            .validate_guarded_commit_witness(&gate, &witness)
            .is_err());
        assert_eq!(store.load_projection("intent").unwrap(), before);
    }
}
#[test]
fn observing_missing_original_never_creates_a_commit_or_fresh_request() {
    let (_dir, store, value, events, guards) = fixture();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .observe_guarded_commit_with_dispatch(
            &gate, "intent", 0, "missing", &value, &events, &guards
        )
        .is_err());
    assert!(store
        .load_command_projection("intent", "missing")
        .unwrap()
        .is_none());
}

#[test]
fn migrated_legacy_membership_does_not_supply_required_original_q() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let key = [87; 32];
    let value = serde_json::json!({"revision":1});
    let legacy = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &key, 8);
    legacy.commit("intent", 0, "legacy-original", &value, &[]);
    drop(legacy.finish());
    let store = Store::open(&path, &key).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .observe_guarded_commit_with_dispatch(
            &gate,
            "intent",
            0,
            "legacy-original",
            &value,
            &[],
            &[]
        )
        .is_err());
    assert_eq!(
        store
            .load_command_projection("intent", "legacy-original")
            .unwrap(),
        Some(value)
    );
}
