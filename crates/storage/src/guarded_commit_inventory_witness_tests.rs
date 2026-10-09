use super::*;
const KEY: [u8; 32] = [107; 32];
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    value: Value,
    events: Vec<NewEvent>,
    guards: Vec<ProjectionGuard>,
    inventory: CommitInventory,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("inventory-witness.db"), &KEY).unwrap();
        let project = Uuid::new_v4().to_string();
        let value = serde_json::json!({"format":1,"expected":"content"});
        let events = vec![NewEvent::new(&project, "expectedBlob", value.clone())];
        let guards = vec![ProjectionGuard {
            key: "fence".into(),
            expected_revision: 0,
        }];
        let mut inventory = CommitInventory::project(&project, 1);
        let resource = InventoryResource::blob(&BlobRef {
            hash: "a".repeat(64),
            size: 12,
        });
        inventory.primary.resources.push(resource.clone());
        inventory.command.resources.push(resource.clone());
        inventory.events[0].resources.push(resource);
        store
            .commit_with_inventory(
                "intent",
                0,
                "original",
                &value,
                &events,
                &[],
                &guards,
                &inventory,
            )
            .unwrap();
        Self {
            _dir: dir,
            store,
            value,
            events,
            guards,
            inventory,
        }
    }
    fn witness(&self, gate: &DispatchGuard<'_>) -> Result<GuardedCommitWitness> {
        self.store.observe_inventoried_commit_with_dispatch(
            gate,
            "intent",
            0,
            "original",
            &self.value,
            &self.events,
            &self.guards,
            &self.inventory,
        )
    }
}
#[test]
fn exact_inventoried_witness_does_not_apply_after_historical_guard_changes() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let witness = f.witness(&gate).unwrap();
    f.store
        .commit_guarded_with_dispatch(
            &gate,
            "fence",
            0,
            "later-fence",
            &serde_json::json!({}),
            &[],
            &[],
        )
        .unwrap();
    let before = f.store.lock().unwrap().total_changes();
    f.store
        .validate_guarded_commit_witness(&gate, &witness)
        .unwrap();
    f.witness(&gate).unwrap();
    assert_eq!(f.store.lock().unwrap().total_changes(), before);
    let mut changed = f.inventory.clone();
    changed.command.resources.clear();
    assert!(f
        .store
        .observe_inventoried_commit_with_dispatch(
            &gate, "intent", 0, "original", &f.value, &f.events, &f.guards, &changed
        )
        .is_err());
}
#[test]
fn missing_protected_q_private_footprint_or_changed_event_schema_refuses_without_apply() {
    for mode in 0..3 {
        let f = Fixture::new();
        let gate = f.store.dispatch_guard().unwrap();
        let witness = f.witness(&gate).unwrap();
        let c = Connection::open(f._dir.path().join("inventory-witness.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "6b".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if mode == 2 {
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE events SET schema_version=2 WHERE kind='expectedBlob'",
                    []
                )
                .unwrap(),
                1
            );
        } else {
            let q:Value=c.query_row("SELECT projection_json FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')='original'",[],|r|r.get::<_,String>(0)).map(|s|serde_json::from_str(&s).unwrap()).unwrap();
            let command: String = if mode == 0 {
                c.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND json_extract(projection_json,'$.original.commandId')='original'",[],|r|r.get(0)).unwrap()
            } else {
                q["footprint"]["command"].as_str().unwrap().into()
            };
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [command])
                    .unwrap(),
                1
            );
        }
        drop(c);
        let before = f.store.lock().unwrap().total_changes();
        assert!(f.witness(&gate).is_err());
        assert!(f
            .store
            .validate_guarded_commit_witness(&gate, &witness)
            .is_err());
        assert_eq!(f.store.lock().unwrap().total_changes(), before);
    }
}
#[test]
fn inventoried_witness_validates_limits_before_retaining_copies() {
    let f = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let guards = (0..65)
        .map(|n| ProjectionGuard {
            key: format!("guard-{n}"),
            expected_revision: 0,
        })
        .collect::<Vec<_>>();
    assert!(matches!(
        f.store.observe_inventoried_commit_with_dispatch(
            &gate,
            "intent",
            0,
            "original",
            &f.value,
            &f.events,
            &guards,
            &f.inventory,
        ),
        Err(Error::InvalidInput)
    ));
    let mut oversized = f.inventory.clone();
    oversized.command.resources = (0..517)
        .map(|n| {
            InventoryResource::blob(&BlobRef {
                hash: format!("{n:064x}"),
                size: 12,
            })
        })
        .collect();
    assert!(matches!(
        f.store.observe_inventoried_commit_with_dispatch(
            &gate, "intent", 0, "original", &f.value, &f.events, &f.guards, &oversized,
        ),
        Err(Error::InvalidInput)
    ));
}
