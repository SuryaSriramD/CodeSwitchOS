//! Real protected first originals; none of these records conveys a lifecycle permit.
use super::*;
use serde_json::json;
struct Fixture {
    _dir: tempfile::TempDir,
    store: Store,
    id: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("lifecycle.db"), &[163; 32]).unwrap();
        Self {
            _dir: dir,
            store,
            id: Uuid::new_v4(),
        }
    }
    fn name(&self) -> String {
        format!("workspace.lifecycle-operation.v1.{}", self.id)
    }
    fn write(&self, marker: Option<u8>, owned: bool) -> Value {
        let target = json!({"kind":"volume","volumeId":Uuid::new_v4()});
        let mut value = json!({"revision":1,"operationId":self.id,"phase":"intent","target":target,
            "origin":{"status":"observationOnly","command_id":"first-intent","operation_id":self.id,"target":target}});
        if let Some(marker) = marker {
            value["inventoryVersion"] = json!(marker);
        }
        let events = [NewEvent::new(
            "application:workspace",
            "lifecycleIntent",
            value.clone(),
        )];
        if owned {
            let a = InventoryAttribution {
                ownership: application(),
                resources: vec![],
            };
            self.store
                .commit_with_inventory(
                    &self.name(),
                    0,
                    "first-intent",
                    &value,
                    &events,
                    &[],
                    &[],
                    &CommitInventory {
                        primary: a.clone(),
                        command: a.clone(),
                        events: vec![a],
                        companions: Default::default(),
                    },
                )
                .unwrap();
        } else {
            self.store
                .commit_guarded(&self.name(), 0, "first-intent", &value, &events, &[])
                .unwrap();
        }
        value
    }
    fn read(&self) -> Result<Option<WorkspaceLifecycleOriginal>> {
        self.store
            .read_workspace_lifecycle_original_inventory(self.id, "first-intent")
    }
}
#[test]
fn exact_first_inventory_remains_historical_after_later_head() {
    let f = Fixture::new();
    let first = f.write(Some(1), true);
    let before = f.read().unwrap().unwrap();
    assert!(before.inventory.is_some());
    let mut next = first.clone();
    next["revision"] = json!(2);
    next["phase"] = json!("started");
    f.store
        .commit_guarded(&f.name(), 1, "later-phase", &next, &[], &[])
        .unwrap();
    let after = f.read().unwrap().unwrap();
    assert_eq!(after.evidence, before.evidence);
    assert_eq!(after.inventory, before.inventory);
    assert_eq!(after.evidence.projection, first);
    assert!(f
        .store
        .read_workspace_lifecycle_original_inventory(Uuid::new_v4(), "first-intent")
        .is_err());
}
#[test]
fn legacy_absence_stays_original_shared_history_without_retrofit() {
    let f = Fixture::new();
    let value = f.write(None, false);
    let bytes = serde_json::to_vec(&value).unwrap();
    let before = f
        .store
        .load_command_evidence(&f.name(), "first-intent")
        .unwrap()
        .unwrap();
    let result = f.read().unwrap().unwrap();
    assert!(result.inventory.is_none());
    assert!(result.evidence.projection.get("inventoryVersion").is_none());
    assert_eq!(
        serde_json::to_vec(&result.evidence.projection).unwrap(),
        bytes
    );
    assert_eq!(result.evidence, before);
    assert!(matches!(
        f.store
            .authenticated_command_projection(&f.name(), "first-intent"),
        Err(Error::IntegrityFailed)
    ));
}
#[test]
fn unknown_or_missing_declared_inventory_never_downgrades_to_legacy() {
    for damage in 0..4 {
        let f = Fixture::new();
        f.write(Some(if damage == 3 { 2 } else { 1 }), true);
        if damage != 3 {
            let c = f.store.lock().unwrap();
            match damage {
                0 => {
                    c.execute("UPDATE data_inventory_commits SET inventory_json='{}' WHERE command_id='first-intent'",[]).unwrap();
                }
                1 => {
                    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id='first-intent')",[]).unwrap();
                    c.execute(
                        "DELETE FROM data_inventory_records WHERE origin_command_id='first-intent'",
                        [],
                    )
                    .unwrap();
                    c.execute(
                        "DELETE FROM data_inventory_commits WHERE command_id='first-intent'",
                        [],
                    )
                    .unwrap();
                }
                2 => {
                    c.execute(
                        "UPDATE commands SET request_hash='damaged' WHERE command_id=?1",
                        [receipt_command("first-intent")],
                    )
                    .unwrap();
                }
                _ => unreachable!(),
            }
        }
        let before: u64 = f
            .store
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        assert!(f.read().is_err(), "damage={damage}");
        let after: u64 = f
            .store
            .lock()
            .unwrap()
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap();
        assert_eq!(before, after);
    }
}

#[test]
fn repository_attribution_requires_exact_protected_original_source() {
    let f = Fixture::new();
    let workspace = Uuid::new_v4();
    let project = Uuid::new_v4();
    let name = format!("workspace.managed.repository.v1:{workspace}");
    let body =
        json!({"snapshot":{"revision":1,"binding":{"workspaceId":workspace,"projectId":project}}});
    f.store
        .commit_with_inventory(
            &name,
            0,
            "repository-source",
            &body,
            &[NewEvent::new(
                "application:managed-workspaces",
                "workspace.repository.observed",
                json!({"workspaceRecord":name,"revision":1,"executionEligible":false}),
            )],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 1),
        )
        .unwrap();
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&body).unwrap()));
    assert_eq!(
        f.store
            .read_workspace_lifecycle_repository_origin(workspace, "repository-source", 1, &digest)
            .unwrap(),
        InventoryOwnership::project(project.to_string())
    );
    assert!(f
        .store
        .read_workspace_lifecycle_repository_origin(workspace, "repository-source", 2, &digest)
        .is_err());
    f.store
        .lock()
        .unwrap()
        .execute(
            "UPDATE commands SET request_hash='damaged' WHERE command_id=?1",
            [receipt_command("repository-source")],
        )
        .unwrap();
    // Public ownership remains intact, but it must not stand in for Q/private proof.
    assert!(f
        .store
        .authenticated_command_projection(&name, "repository-source")
        .unwrap()
        .is_some());
    assert!(f
        .store
        .read_workspace_lifecycle_repository_origin(workspace, "repository-source", 1, &digest)
        .is_err());
}
