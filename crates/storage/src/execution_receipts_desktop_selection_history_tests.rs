use super::*;

fn changes(store: &Store) -> u64 {
    store.lock().unwrap().total_changes()
}

fn legacy(f: &Fixture, key: &str, command: &str) {
    let (value, events, mut updates, guards, _) = f.recipe(command);
    updates.retain(|update| update.key == ACTIVE);
    f.store
        .commit_with_updates(key, 0, command, &value, &events, &updates, &guards)
        .unwrap();
}

#[test]
fn historical_acknowledgment_does_not_classify_damaged_public_inventory() {
    for damage in 0..3 {
        let f = Fixture::new();
        let owner = f.owner(true);
        let lifecycle = f.lifecycle();
        f.publish(&owner, &[lifecycle], "selection").unwrap();
        let original = f
            .store
            .load_command_evidence(CATALOG, "selection")
            .unwrap()
            .unwrap();
        {
            // Deliberately damage only the original's public inventory. The
            // private P/Q/anchor/footprint inventory remains intact.
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            match damage {
                0 => {
                    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id='selection')", []).unwrap();
                    assert!(c.execute("DELETE FROM data_inventory_records WHERE origin_command_id='selection'", []).unwrap() > 0);
                    assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id='selection'", []).unwrap(), 1);
                }
                1 => assert_eq!(c.execute("UPDATE data_inventory_commits SET inventory_json='{}' WHERE command_id='selection'", []).unwrap(), 1),
                2 => assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='event' AND origin_command_id='selection'", []).unwrap(), 1),
                _ => unreachable!(),
            }
            c.pragma_update(None, "foreign_keys", true).unwrap();
        }
        let before = changes(&f.store);
        let saved = f
            .store
            .read_native_desktop_selection_history("selection")
            .unwrap()
            .unwrap();
        assert_eq!(saved.original_catalog(), &original.projection);
        assert_eq!(saved.original_result(), &original.result);
        assert_eq!(saved.original_events(), original.events.as_slice());
        assert_eq!(
            saved
                .original_catalog()
                .pointer("/receipt/executionAvailable"),
            Some(&json!(false))
        );
        assert!(f
            .store
            .read_native_desktop_selection_original("selection")
            .is_err());
        // Neither original duplicate publication nor a new source preparation
        // can reinterpret the historical acknowledgment as qualified inventory.
        assert!(f.publish(&owner, &[], "selection").is_err());
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .prepare_native_desktop_selection_inspection_with_dispatch(&gate)
            .is_err());
        drop(gate);
        assert_eq!(changes(&f.store), before);
        assert_eq!(
            f.store
                .load_command_evidence(CATALOG, "selection")
                .unwrap()
                .unwrap(),
            original
        );
    }
}

#[test]
fn historical_acknowledgment_requires_intact_original_and_protected_witnesses() {
    for damage in 0..9 {
        let f = Fixture::new();
        legacy(&f, CATALOG, "legacy");
        assert!(f
            .store
            .read_native_desktop_selection_history("legacy")
            .unwrap()
            .is_some());
        {
            let c = f.store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            let affected = match damage {
                0 => c.execute("DELETE FROM commands WHERE command_id='legacy'", []),
                1 => c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.requestDigest',?1) WHERE command_id='legacy'", ["d".repeat(64)]),
                2 => c.execute("DELETE FROM commands WHERE command_id=?1", [receipt_command("legacy")]),
                3 => c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.seal',?1) WHERE command_id=?2", params!["0".repeat(64), receipt_command("legacy")]),
                4 => c.execute("DELETE FROM commands WHERE command_id=?1", [footprint::command("legacy")]),
                5 => c.execute("UPDATE projections SET value_json=json_set(value_json,'$.format',2) WHERE projection_key=?1", [footprint::key("legacy")]),
                6 => c.execute("DELETE FROM events WHERE project_id='application:projects'", []),
                7 => c.execute("UPDATE events SET payload_json=json_set(payload_json,'$.projectRevision',99) WHERE project_id='application:projects'", []),
                8 => c.execute("UPDATE projections SET value_json=json_set(value_json,'$.seal',?1) WHERE projection_key=?2", params!["0".repeat(64), ANCHOR]),
                _ => unreachable!(),
            }.unwrap();
            assert_eq!(affected, 1, "damage {damage}");
            c.pragma_update(None, "foreign_keys", true).unwrap();
        }
        let before = changes(&f.store);
        assert!(
            f.store
                .read_native_desktop_selection_history("legacy")
                .is_err(),
            "damage {damage}"
        );
        assert_eq!(changes(&f.store), before);
    }
}

#[test]
fn historical_acknowledgment_rejects_foreign_original_and_effectful_receipt() {
    let f = Fixture::new();
    legacy(&f, "test.foreign-catalogue", "foreign");
    let before = changes(&f.store);
    assert!(matches!(
        f.store.read_native_desktop_selection_history("foreign"),
        Err(Error::IdempotencyConflict)
    ));
    assert!(f
        .store
        .read_native_desktop_selection_history("never-created")
        .unwrap()
        .is_none());
    assert_eq!(changes(&f.store), before);

    let f = Fixture::new();
    let (mut value, mut events, mut updates, guards, _) = f.recipe("effectful");
    value["receipt"]["executionAvailable"] = json!(true);
    events[0].payload = value["receipt"].clone();
    updates.retain(|update| update.key == ACTIVE);
    f.store
        .commit_with_updates(CATALOG, 0, "effectful", &value, &events, &updates, &guards)
        .unwrap();
    let before = changes(&f.store);
    assert!(f
        .store
        .read_native_desktop_selection_history("effectful")
        .is_err());
    assert_eq!(changes(&f.store), before);
}

#[test]
fn historical_acknowledgment_honors_the_original_evidence_read_scope() {
    let f = Fixture::new();
    legacy(&f, CATALOG, "legacy");
    let before = changes(&f.store);
    let gate = f.store.dispatch_guard().unwrap();
    let scope = f.store.evidence_read_budget(&gate).unwrap();
    assert!(f
        .store
        .read_native_desktop_selection_history("legacy")
        .unwrap()
        .is_some());
    // The actual native scope rejects an oversized charge stickily. The new
    // reader must honor that original scope, not silently open a fresh budget.
    assert!(evidence_read_budget::charge(usize::MAX).is_err());
    assert!(f
        .store
        .read_native_desktop_selection_history("legacy")
        .is_err());
    assert!(scope.check().is_err());
    drop(scope);
    drop(gate);
    assert_eq!(changes(&f.store), before);
    assert!(f
        .store
        .read_native_desktop_selection_history("legacy")
        .unwrap()
        .is_some());
    assert_eq!(changes(&f.store), before);
}
