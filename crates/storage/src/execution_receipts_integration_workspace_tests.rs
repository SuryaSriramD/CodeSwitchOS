//! Real encrypted historical receipts only. Synthetic record fields mint no owner.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [207; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    workspace: Uuid,
    project: Uuid,
    candidate: Uuid,
    volume: Uuid,
    sources: [Uuid; 2],
    core: Uuid,
    request: Uuid,
    nonce: Uuid,
    blob: BlobRef,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("integration.db"), &KEY).unwrap();
        let core = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "integration-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        let project = Uuid::new_v4();
        let candidate = Uuid::new_v4();
        let digest = Sha256::digest(format!(
            "CodeSwitchOS/integration-workspace/v1/{project}/{candidate}"
        ));
        let mut id = [0; 16];
        id.copy_from_slice(&digest[..16]);
        let blob = BlobStore::open(dir.path().join("blobs"), &KEY)
            .unwrap()
            .put(b"historical frozen fixture body")
            .unwrap();
        Self {
            dir,
            store,
            workspace: Uuid::from_bytes(id),
            project,
            candidate,
            volume: Uuid::new_v4(),
            sources: [Uuid::new_v4(), Uuid::new_v4()],
            core,
            request: Uuid::new_v4(),
            nonce: Uuid::new_v4(),
            blob,
        }
    }
    fn value(&self, revision: u64, owned: bool) -> Value {
        let phases = [
            "intent",
            "sourceAuthenticated",
            "preparationEntering",
            "preparedEvidence",
            "prepared",
        ];
        let mut v = json!({"ownerNonce":self.nonce,"immutableDigest":"a".repeat(64),"record":{
            "revision":revision,"workspaceId":self.workspace,"phase":phases[(revision-1) as usize],"executionAvailable":false,
            "command":{"commandId":self.request,"candidateId":self.candidate,"selection":{"expectedProjectId":self.project}},
            "requestedBy":{"coreInstance":self.core,"coreGeneration":1},"destinationVolume":{"volumeId":self.volume},
            "sourceCandidate":{"candidateId":self.candidate,"request":{"selection":{"expectedProjectId":self.project}},"frozenRecord":self.blob,
                "inputs":{"artifacts":[{"workspaceId":self.sources[0]},{"workspaceId":self.sources[1]}]}}}});
        if owned {
            v["inventoryVersion"] = json!(1);
        }
        v
    }
    fn write_value(&self, revision: u64, v: &Value, owned: bool) -> CommandEvidence {
        let mut events = vec![NewEvent::new(
            format!("integration-workspace:{}", self.workspace),
            "integrationWorkspaceProgress",
            v.clone(),
        )];
        let updates = if revision == 1 {
            let b = binding(v, self.workspace).unwrap();
            events.push(NewEvent::new(
                format!(
                    "integration-workspace-candidate:{}:{}",
                    self.project, self.candidate
                ),
                "integrationWorkspaceBound",
                b.clone(),
            ));
            vec![ProjectionUpdate {
                key: binding_key(self.project, self.candidate),
                expected_revision: 0,
                value: b,
            }]
        } else {
            vec![]
        };
        let guards = [ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: 1,
        }];
        if owned {
            self.store
                .commit_with_inventory(
                    &name(self.workspace),
                    revision - 1,
                    &command(self.workspace, revision),
                    v,
                    &events,
                    &updates,
                    &guards,
                    &inventory(v, self.workspace, revision).unwrap(),
                )
                .unwrap();
        } else {
            self.store
                .commit_with_updates(
                    &name(self.workspace),
                    revision - 1,
                    &command(self.workspace, revision),
                    v,
                    &events,
                    &updates,
                    &guards,
                )
                .unwrap();
        }
        self.store
            .load_command_evidence(&name(self.workspace), &command(self.workspace, revision))
            .unwrap()
            .unwrap()
    }
    fn write(&self, revision: u64, owned: bool) -> CommandEvidence {
        self.write_value(revision, &self.value(revision, owned), owned)
    }
    fn read(&self, revision: u64) -> Result<Option<CommandEvidence>> {
        self.store
            .read_native_integration_workspace_original(self.workspace, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("integration.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn all_five_owned_originals_and_first_binding_survive_later_head_core_and_cold_reads() {
    let f = Fixture::new();
    let originals: Vec<_> = (1..=5).map(|r| f.write(r, true)).collect();
    f.store
        .commit(
            EXECUTION,
            1,
            "later-core",
            &json!({"coreInstance":Uuid::new_v4(),"coreGeneration":2}),
            &[],
        )
        .unwrap();
    let before = f.count();
    let all = f
        .store
        .read_native_integration_workspace_originals(f.workspace)
        .unwrap();
    for (i, original) in originals.iter().enumerate() {
        assert_eq!(all[i].as_ref(), Some(original));
    }
    let cold = Store::open(f.dir.path().join("integration.db"), &KEY).unwrap();
    assert_eq!(
        cold.read_native_integration_workspace_originals(f.workspace)
            .unwrap(),
        all
    );
    assert_eq!(f.count(), before);
    let inventory = f
        .store
        .project_deletion_inventory(&f.project.to_string())
        .unwrap();
    let blob = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == f.blob.hash)
        .unwrap();
    assert_eq!(blob.resource, InventoryResource::blob(&f.blob));
    assert!(!blob.physical_state_verified);
    let gate = f.store.dispatch_guard().unwrap();
    let companion = f
        .store
        .authenticated_projection_from_original_primary(
            &gate,
            &name(f.workspace),
            &command(f.workspace, 1),
            &binding_key(f.project, f.candidate),
        )
        .unwrap();
    assert_eq!(
        companion.projection().value,
        binding(&f.value(1, true), f.workspace).unwrap()
    );
}
#[test]
fn omitted_legacy_marker_and_original_are_not_retrofitted_by_owned_successor() {
    let f = Fixture::new();
    let old = f.write(1, false);
    let new = f.write(2, true);
    assert!(old.projection.get("inventoryVersion").is_none());
    let before = f.count();
    assert_eq!(f.read(1).unwrap(), Some(old));
    assert_eq!(f.read(2).unwrap(), Some(new));
    assert!(matches!(
        f.store
            .authenticated_command_projection(&name(f.workspace), &command(f.workspace, 1)),
        Err(Error::IntegrityFailed)
    ));
    assert_eq!(f.count(), before);
}
#[test]
fn missing_original_private_footprints_and_declared_inventory_are_not_absence_or_legacy() {
    for damage in 0..7 {
        let f = Fixture::new();
        f.write(1, true);
        let id = command(f.workspace, 1);
        f.corrupt(|c|match damage {
            0..=2=>{let target=match damage{0=>id.clone(),1=>receipt_command(&id),_=>footprint::command(&id)};assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);}
            3=>{c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&id]).unwrap();c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&id]).unwrap();assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&id]).unwrap(),1);}
            4=>{assert_eq!(c.execute("DELETE FROM projections WHERE projection_key=?1",[binding_key(f.project,f.candidate)]).unwrap(),1);}
            5=>{assert_eq!(c.execute("UPDATE projections SET value_json='{}' WHERE projection_key=?1",[binding_key(f.project,f.candidate)]).unwrap(),1);}
            _=>{let mut v=f.value(1,true);v.as_object_mut().unwrap().remove("inventoryVersion");assert_eq!(c.execute("UPDATE commands SET projection_json=?1 WHERE command_id=?2",params![serde_json::to_string(&v).unwrap(),id]).unwrap(),1);}
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert!(f
            .store
            .read_native_integration_workspace_originals(f.workspace)
            .is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn exact_later_original_probe_refuses_missing_public_receipt_behind_old_head() {
    let f = Fixture::new();
    let first = f.write(1, true);
    f.write(2, true);
    f.corrupt(|c| {
        assert_eq!(
            c.execute(
                "UPDATE projections SET revision=1,value_json=?1 WHERE projection_key=?2",
                params![
                    serde_json::to_string(&first.projection).unwrap(),
                    name(f.workspace)
                ]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            c.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [command(f.workspace, 2)]
            )
            .unwrap(),
            1
        );
    });
    let before = f.count();
    assert_eq!(f.read(1).unwrap(), Some(first));
    assert!(f
        .store
        .read_native_integration_workspace_originals(f.workspace)
        .is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn unknown_marker_and_erased_binding_inventory_refuse_exact_original_without_writes() {
    for marker in [false, true] {
        let f = Fixture::new();
        if marker {
            let mut v = f.value(1, true);
            v["inventoryVersion"] = json!(2);
            f.write_value(1, &v, true);
        } else {
            f.write(1, true);
            f.corrupt(|c|{assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[binding_key(f.project,f.candidate)]).unwrap(),1);});
        }
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn unknown_fixed_future_probe_is_read_only_and_cannot_authenticate_foreign_identity() {
    let f = Fixture::new();
    f.write(1, true);
    let before = f.count();
    assert!(f.read(2).unwrap().is_none());
    assert!(f
        .store
        .read_native_integration_workspace_original(f.workspace, 6)
        .is_err());
    let mut foreign = f.value(2, true);
    foreign["record"]["sourceCandidate"]["request"]["selection"]["expectedProjectId"] =
        json!(Uuid::new_v4());
    f.write_value(2, &foreign, true);
    let after = f.count();
    assert!(after > before);
    assert!(f.read(2).is_err());
    assert_eq!(f.count(), after);
}
