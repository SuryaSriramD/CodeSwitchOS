//! Real encrypted historical receipts; these fixtures create no native owner.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [206; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    workspace: Uuid,
    project: Uuid,
    volume: Uuid,
    source: Uuid,
    artifact: Uuid,
    core: Uuid,
    nonce: Uuid,
    job: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("consumption.db"), &KEY).unwrap();
        let core = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "consumption-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        Self {
            dir,
            store,
            workspace: Uuid::new_v4(),
            project: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            source: Uuid::new_v4(),
            artifact: Uuid::new_v4(),
            core,
            nonce: Uuid::new_v4(),
            job: Uuid::new_v4(),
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
        let mut v = json!({"nonce":self.nonce,"record":{"revision":revision,"workspaceId":self.workspace,"jobId":self.job,"coreInstance":self.core,"coreGeneration":1,"phase":phases[(revision-1) as usize],"executionAvailable":false,"input":{"scope":{"selection":{"expectedProjectId":self.project}},"selected":{"artifact":{"artifactId":self.artifact}},"artifactSource":{"workspaceId":self.source}},"destination":{"volumeId":self.volume},"repository":{"binding":{"workspaceId":self.workspace,"projectId":self.project},"volumeId":self.volume}}});
        if owned {
            v["inventoryVersion"] = json!(1);
        }
        v
    }
    fn write(&self, revision: u64, owned: bool) -> CommandEvidence {
        let v = self.value(revision, owned);
        let updates = if revision == 5 {
            vec![ProjectionUpdate {
                key: repository(self.workspace),
                expected_revision: 0,
                value: json!({"snapshot":v["record"]["repository"],"digest":"a".repeat(64),"active_command":null}),
            }]
        } else {
            vec![]
        };
        let events = [NewEvent::new(
            format!("artifact-consumption:{}", self.workspace),
            "artifactConsumed",
            v.clone(),
        )];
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
                    &v,
                    &events,
                    &updates,
                    &guards,
                    &inventory(&v, self.workspace, revision).unwrap(),
                )
                .unwrap();
        } else {
            self.store
                .commit_with_updates(
                    &name(self.workspace),
                    revision - 1,
                    &command(self.workspace, revision),
                    &v,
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
    fn read(&self, revision: u64) -> Result<Option<CommandEvidence>> {
        self.store
            .read_native_artifact_consumption_original(self.workspace, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, mutate: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("consumption.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        mutate(&c);
    }
}
#[test]
fn all_five_owned_originals_and_exact_final_companion_survive_later_core_and_cold_open() {
    let f = Fixture::new();
    let originals: Vec<_> = (1..=5).map(|r| f.write(r, true)).collect();
    f.store
        .commit(
            EXECUTION,
            1,
            "later-consumption-core",
            &json!({"coreInstance":Uuid::new_v4(),"coreGeneration":2}),
            &[],
        )
        .unwrap();
    let before = f.count();
    let reopened = Store::open(f.dir.path().join("consumption.db"), &KEY).unwrap();
    let chain = reopened
        .read_native_artifact_consumption_originals(f.workspace)
        .unwrap();
    for (offset, original) in originals.into_iter().enumerate() {
        assert_eq!(chain[offset], Some(original.clone()));
        assert_eq!(f.read(offset as u64 + 1).unwrap(), Some(original));
    }
    assert_eq!(f.count(), before);
}
#[test]
fn legacy_original_bytes_stay_unowned_and_later_owned_steps_do_not_retrofit_them() {
    let f = Fixture::new();
    let old = f.write(1, false);
    assert!(old.projection.get("inventoryVersion").is_none());
    let old_bytes = serde_json::to_vec(&old.projection).unwrap();
    let new = f.write(2, true);
    let before = f.count();
    assert_eq!(
        serde_json::to_vec(&f.read(1).unwrap().unwrap().projection).unwrap(),
        old_bytes
    );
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
fn missing_public_or_private_original_and_erased_declared_inventory_refuse_without_writes() {
    for damage in 0..5 {
        let f = Fixture::new();
        f.write(1, true);
        let original = command(f.workspace, 1);
        f.corrupt(|c|match damage {
            0..=2=>{let target=match damage {0=>original.clone(),1=>receipt_command(&original),_=>footprint::command(&original)};assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);}
            3=>{
                c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&original]).unwrap();
                c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&original]).unwrap();
                assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&original]).unwrap(),1);
            }
            _=>{
                let mut value:Value=serde_json::from_str(&c.query_row("SELECT projection_json FROM commands WHERE command_id=?1",[&original],|r|r.get::<_,String>(0)).unwrap()).unwrap();
                value.as_object_mut().unwrap().remove("inventoryVersion");
                assert_eq!(c.execute("UPDATE commands SET projection_json=?2 WHERE command_id=?1",params![original,serde_json::to_string(&value).unwrap()]).unwrap(),1);
            }
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert!(f
            .store
            .read_native_artifact_consumption_originals(f.workspace)
            .is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn later_private_witness_cannot_be_hidden_by_an_older_public_head() {
    let f = Fixture::new();
    let first = f.write(1, true);
    f.write(2, true);
    let second = command(f.workspace, 2);
    f.corrupt(|c| {
        assert_eq!(
            c.execute("DELETE FROM commands WHERE command_id=?1", [&second])
                .unwrap(),
            1
        );
        assert_eq!(
            c.execute(
                "UPDATE projections SET revision=1,value_json=?2 WHERE projection_key=?1",
                params![
                    name(f.workspace),
                    serde_json::to_string(&first.projection).unwrap()
                ]
            )
            .unwrap(),
            1
        );
    });
    let before = f.count();
    assert!(f
        .store
        .read_native_artifact_consumption_originals(f.workspace)
        .is_err());
    assert_eq!(f.count(), before);
}
#[test]
fn historical_companion_survives_current_damage_but_private_original_is_still_required() {
    for damage in 0..3 {
        let f = Fixture::new();
        for r in 1..=5 {
            f.write(r, true);
        }
        let expected = f
            .store
            .load_projection(&repository(f.workspace))
            .unwrap()
            .unwrap()
            .value;
        let original = f.read(5).unwrap().unwrap();
        f.corrupt(|c|match damage {
            0=>{assert_eq!(c.execute("UPDATE projections SET value_json='{}' WHERE projection_key=?1",[repository(f.workspace)]).unwrap(),1);}
            1=>{assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[repository(f.workspace)]).unwrap(),1);}
            _=>{assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[footprint::command(&command(f.workspace,5))]).unwrap(),1);}
        });
        let before = f.count();
        if damage == 2 {
            assert!(f.read(5).is_err());
            assert!(f
                .store
                .authenticate_native_artifact_consumption_repository_original(
                    f.workspace,
                    &expected
                )
                .is_err());
        } else {
            assert_eq!(f.read(5).unwrap(), Some(original));
            f.store
                .authenticate_native_artifact_consumption_repository_original(
                    f.workspace,
                    &expected,
                )
                .unwrap();
            let gate = f.store.dispatch_guard().unwrap();
            assert!(f
                .store
                .authenticated_projection_from_original_primary(
                    &gate,
                    &name(f.workspace),
                    &command(f.workspace, 5),
                    &repository(f.workspace)
                )
                .is_err());
        }
        assert_eq!(f.count(), before);
    }
}
#[test]
fn later_inventoried_repository_write_preserves_cold_original_and_rejects_wrong_reconstruction() {
    let f = Fixture::new();
    for r in 1..=5 {
        f.write(r, true);
    }
    let original = f.read(5).unwrap().unwrap();
    let expected = f
        .store
        .load_projection(&repository(f.workspace))
        .unwrap()
        .unwrap()
        .value;
    let mut later = expected.clone();
    later["snapshot"]["revision"] = json!(2);
    let a = inventory(&f.value(5, true), f.workspace, 5)
        .unwrap()
        .companions
        .remove(&repository(f.workspace))
        .unwrap();
    f.store
        .commit_with_inventory(
            &repository(f.workspace),
            1,
            "later-repository-observation",
            &later,
            &[NewEvent::new(
                "application:managed-workspaces",
                "workspace.repository.observed",
                json!({"workspaceRecord": repository(f.workspace), "revision": 2, "executionEligible": false}),
            )],
            &[],
            &[ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: 1,
            }],
            &CommitInventory {
                primary: a.clone(),
                command: a.clone(),
                events: vec![a],
                companions: Default::default(),
            },
        )
        .unwrap();
    let before = f.count();
    let cold = Store::open(f.dir.path().join("consumption.db"), &KEY).unwrap();
    assert_eq!(
        cold.read_native_artifact_consumption_original(f.workspace, 5)
            .unwrap(),
        Some(original)
    );
    cold.authenticate_native_artifact_consumption_repository_original(f.workspace, &expected)
        .unwrap();
    let mut wrong = expected.clone();
    wrong["digest"] = json!("b".repeat(64));
    assert!(cold
        .authenticate_native_artifact_consumption_repository_original(f.workspace, &wrong)
        .is_err());
    assert!(cold
        .authenticate_native_artifact_consumption_repository_original(f.workspace, &later)
        .is_err());
    assert_eq!(f.count(), before);
    assert_eq!(
        cold.load_projection(&repository(f.workspace))
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}
#[test]
fn exact_future_original_probe_is_read_only_and_bounded_to_five_steps() {
    let f = Fixture::new();
    f.write(1, true);
    let before = f.count();
    assert!(f.read(2).unwrap().is_none());
    assert!(f.read(0).is_err());
    assert!(f.read(6).is_err());
    assert!(f
        .store
        .read_native_artifact_consumption_originals(Uuid::nil())
        .is_err());
    assert_eq!(f.count(), before);
}
