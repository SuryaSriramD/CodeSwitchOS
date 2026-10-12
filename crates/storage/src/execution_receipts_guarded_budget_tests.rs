//! Actual encrypted originals. No proof cache crosses a call or snapshot; a
//! charged historical read cannot write, adopt legacy continuity, or replay.
use super::*;
const KEY: [u8; 32] = [173; 32];
const COMMAND: &str = "charged-original";
const EVENT: &str = "chargedWitnessOriginal";
const PROJECT: &str = "00000000-0000-4000-8000-000000000017";
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    name: &'static str,
    value: Value,
    events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
    inventory: CommitInventory,
}
impl Fixture {
    fn new(changed: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("witness.db"), &KEY).unwrap();
        let name = if changed { EXECUTION } else { "charged.intent" };
        let value = serde_json::json!({"format":1,"private":"original source"});
        let events = vec![NewEvent::new(PROJECT, EVENT, value.clone())];
        let guards = vec![ProjectionGuard {
            key: "charged.fence".into(),
            expected_revision: 0,
        }];
        let inventory = CommitInventory::project(PROJECT, events.len());
        store
            .commit_with_inventory(name, 0, COMMAND, &value, &events, &[], &guards, &inventory)
            .unwrap();
        Self {
            dir,
            store,
            name,
            value,
            events,
            guards,
            inventory,
        }
    }
    fn prepared(&self) -> PreparedCommit<'_> {
        PreparedCommit::new(
            self.name,
            0,
            COMMAND,
            &self.value,
            &self.events,
            &[],
            &self.guards,
            Some(&self.inventory),
            0,
        )
        .unwrap()
    }
    fn corruption(&self, damage: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("witness.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        damage(&c);
        drop(c);
        assert!(self
            .store
            .lock()
            .unwrap()
            .query_row("PRAGMA foreign_keys", [], |r| r.get::<_, bool>(0))
            .unwrap());
    }
}
fn checked(c: &Connection, prepared: &PreparedCommit<'_>) -> Result<Vec<usize>> {
    let mut charges = vec![];
    authenticate_guarded_witness_charged(c, &KEY, prepared, &mut |n| {
        charges.push(n);
        Ok(())
    })?;
    Ok(charges)
}
#[test]
fn original_charged_read_survives_later_head_and_historical_guard_without_writes() {
    let f = Fixture::new(false);
    f.store
        .commit(
            "charged.fence",
            0,
            "later-fence",
            &serde_json::json!({"later":true}),
            &[],
        )
        .unwrap();
    f.store
        .commit(
            f.name,
            1,
            "later-primary",
            &serde_json::json!({"later":true}),
            &[],
        )
        .unwrap();
    let _gate = f.store.dispatch_guard().unwrap();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let before = tx.total_changes();
    let prepared = f.prepared();
    assert!(checked(&tx, &prepared).unwrap().iter().sum::<usize>() > 0);
    authenticate_guarded_witness(&tx, &KEY, &prepared).unwrap();
    authenticate_duplicate(&tx, &KEY, &prepared).unwrap();
    assert_eq!(tx.total_changes(), before);
}
#[test]
fn every_independent_invocation_spends_the_full_original_charge() {
    let f = Fixture::new(false);
    let _gate = f.store.dispatch_guard().unwrap();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let prepared = f.prepared();
    let first = checked(&tx, &prepared).unwrap();
    assert_eq!(first, checked(&tx, &prepared).unwrap());
    let cost: usize = first.iter().sum();
    assert!(cost > serde_json::to_vec(&f.value).unwrap().len());
    let before = tx.total_changes();
    let mut remaining = cost;
    let mut charge = |n| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    authenticate_guarded_witness_charged(&tx, &KEY, &prepared, &mut charge).unwrap();
    assert!(matches!(
        authenticate_guarded_witness_charged(&tx, &KEY, &prepared, &mut charge),
        Err(Error::InvalidInput)
    ));
    assert_eq!(remaining, 0);
    assert_eq!(tx.total_changes(), before);
}
#[test]
fn final_budget_refusal_is_not_lost_after_successful_authentication() {
    let f = Fixture::new(false);
    let _gate = f.store.dispatch_guard().unwrap();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let prepared = f.prepared();
    let count = checked(&tx, &prepared).unwrap().len();
    let before = tx.total_changes();
    let mut calls = 0;
    assert!(matches!(
        authenticate_guarded_witness_charged(&tx, &KEY, &prepared, &mut |_| {
            calls += 1;
            if calls == count {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        }),
        Err(Error::InvalidInput)
    ));
    assert_eq!(calls, count);
    assert_eq!(tx.total_changes(), before);
}
#[test]
fn missing_or_corrupt_original_q_anchor_footprint_and_schema_still_refuse() {
    for mode in [
        "p",
        "q",
        "anchor",
        "footprint-original",
        "footprint-head",
        "p-bytes",
        "q-bytes",
        "footprint-bytes",
        "schema",
    ] {
        let f = Fixture::new(false);
        let prepared = f.prepared();
        {
            let _gate = f.store.dispatch_guard().unwrap();
            let c = f.store.lock().unwrap();
            checked(&c, &prepared).unwrap();
        }
        f.corruption(|c| {
            let q = receipt_command(COMMAND);
            let changed = match mode {
                "p" => c.execute("DELETE FROM commands WHERE command_id=?1", [COMMAND]),
                "q" => c.execute("DELETE FROM commands WHERE command_id=?1", [&q]),
                "anchor" => c.execute("DELETE FROM projections WHERE projection_key=?1", [ANCHOR]),
                "footprint-original" => c.execute("DELETE FROM commands WHERE command_id=?1", [footprint::command(COMMAND)]),
                "footprint-head" => c.execute("DELETE FROM projections WHERE projection_key=?1", [footprint::key(COMMAND)]),
                "p-bytes" => c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.private','changed') WHERE command_id=?1", [COMMAND]),
                "q-bytes" => c.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.sequence',999) WHERE command_id=?1", [&q]),
                "footprint-bytes" => c.execute("UPDATE projections SET value_json=json_set(value_json,'$.format',2) WHERE projection_key=?1", [footprint::key(COMMAND)]),
                "schema" => { c.pragma_update(None, "ignore_check_constraints", true).unwrap(); c.execute("UPDATE events SET schema_version=2 WHERE kind=?1", [EVENT]) },
                _ => unreachable!(),
            }.unwrap();
            assert_eq!(changed, 1, "{mode}");
        });
        let _gate = f.store.dispatch_guard().unwrap();
        let mut c = f.store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let before = tx.total_changes();
        assert!(checked(&tx, &prepared).is_err(), "charged {mode}");
        assert!(
            authenticate_guarded_witness(&tx, &KEY, &prepared).is_err(),
            "ordinary {mode}"
        );
        assert!(
            authenticate_duplicate(&tx, &KEY, &prepared).is_err(),
            "duplicate {mode}"
        );
        assert_eq!(tx.total_changes(), before);
    }
}
#[test]
fn same_original_receipts_do_not_authenticate_a_different_guard_event_or_inventory_recipe() {
    let f = Fixture::new(false);
    let _gate = f.store.dispatch_guard().unwrap();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let before = tx.total_changes();
    for mode in ["body", "event", "guard", "inventory"] {
        let mut value = f.value.clone();
        let mut events = f.events.clone();
        let mut guards = f.guards.clone();
        let mut inventory = f.inventory.clone();
        match mode {
            "body" => value["private"] = Value::String("different".into()),
            "event" => events[0] = NewEvent::new(PROJECT, "differentEvent", f.value.clone()),
            "guard" => guards[0].expected_revision = 1,
            "inventory" => inventory
                .command
                .resources
                .push(InventoryResource::blob(&BlobRef {
                    hash: "a".repeat(64),
                    size: 17,
                })),
            _ => unreachable!(),
        }
        let prepared = PreparedCommit::new(
            f.name,
            0,
            COMMAND,
            &value,
            &events,
            &[],
            &guards,
            Some(&inventory),
            0,
        )
        .unwrap();
        assert!(
            matches!(checked(&tx, &prepared), Err(Error::IntegrityFailed)),
            "{mode}"
        );
        assert!(
            matches!(
                authenticate_guarded_witness(&tx, &KEY, &prepared),
                Err(Error::IntegrityFailed)
            ),
            "{mode}"
        );
    }
    assert_eq!(tx.total_changes(), before);
}
#[test]
fn changed_original_still_authenticates_its_exact_private_execution_source() {
    for mode in ["missing", "changed"] {
        let f = Fixture::new(true);
        {
            let _gate = f.store.dispatch_guard().unwrap();
            let c = f.store.lock().unwrap();
            assert!(checked(&c, &f.prepared()).unwrap().iter().sum::<usize>() > 0);
        }
        f.corruption(|c| {
            let changed = if mode == "missing" {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [content_key(COMMAND)])
            } else {
                c.execute("UPDATE projections SET value_json=json_set(value_json,'$.execution.value.private','changed') WHERE projection_key=?1", [content_key(COMMAND)])
            }.unwrap();
            assert_eq!(changed, 1);
        });
        let _gate = f.store.dispatch_guard().unwrap();
        let mut c = f.store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let before = tx.total_changes();
        assert!(checked(&tx, &f.prepared()).is_err());
        assert!(authenticate_guarded_witness(&tx, &KEY, &f.prepared()).is_err());
        assert_eq!(tx.total_changes(), before);
    }
}
#[test]
fn legacy_membership_remains_duplicate_history_only_without_a_guarded_q_witness() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy.db");
    let value = serde_json::json!({"original":"legacy"});
    let legacy = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, 8);
    legacy.commit("legacy.intent", 0, COMMAND, &value, &[]);
    drop(legacy.finish());
    let store = Store::open(&path, &KEY).unwrap();
    let _gate = store.dispatch_guard().unwrap();
    let mut c = store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let prepared =
        PreparedCommit::new("legacy.intent", 0, COMMAND, &value, &[], &[], &[], None, 0).unwrap();
    let before = tx.total_changes();
    authenticate_duplicate(&tx, &KEY, &prepared).unwrap();
    assert!(matches!(
        checked(&tx, &prepared),
        Err(Error::IntegrityFailed)
    ));
    assert!(matches!(
        authenticate_guarded_witness(&tx, &KEY, &prepared),
        Err(Error::IntegrityFailed)
    ));
    assert!(original_receipt(&tx, &KEY, &receipt_command(COMMAND))
        .unwrap()
        .is_none());
    assert_eq!(tx.total_changes(), before);
}

#[test]
fn exact_command_witness_lookup_does_not_confuse_an_older_mutable_head_with_new_original() {
    let f = Fixture::new(false);
    let c = f.store.lock().unwrap();
    assert!(command_evidence_present(&c, COMMAND, &mut |_| Ok(())).unwrap());
    let unused = Uuid::new_v4().to_string();
    assert!(fixed_original_evidence_present(&c, f.name, &unused, &mut |_| Ok(())).unwrap());
    assert!(!command_evidence_present(&c, &unused, &mut |_| Ok(())).unwrap());
    // Remove the public parent deliberately; protected Q/private witnesses
    // survive. SQL foreign-key enforcement is not the condition under test.
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute("DELETE FROM commands WHERE command_id=?1", [COMMAND])
        .unwrap();
    assert!(command_evidence_present(&c, COMMAND, &mut |_| Ok(())).unwrap());
}
