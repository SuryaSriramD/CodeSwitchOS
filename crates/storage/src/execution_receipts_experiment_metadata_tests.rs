//! Fixed encrypted historical recipes; no metadata experiment owner or effects.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [207; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    workspace_revision: u64,
    binding: Value,
}
impl Fixture {
    fn new(workspace_revision: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("metadata.db"), &KEY).unwrap();
        let experiment = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let volume = Uuid::new_v4();
        let core = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "metadata-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        let workspace_key = format!("qualification.experiment.workspace.v1.{experiment}");
        for revision in 1..=5 {
            store
                .commit(
                    &workspace_key,
                    revision - 1,
                    &format!("source-workspace:{revision}"),
                    &json!({"revision":revision}),
                    &[],
                )
                .unwrap();
        }
        let identity = json!({"experimentId":experiment,"workspaceId":workspace,"volumeId":volume,"coreInstance":core,"coreGeneration":1});
        let config_key = format!("qualification.experiment.configuration.v1.{experiment}");
        for revision in 1..=3 {
            let value = json!({"revision":revision,"phase":"stagedEvidence","identity":identity,"executionAvailable":false,"binding":{"bindingDigest":"a".repeat(64)},"preparationSource":{"revision":5,"commandId":format!("experiment-workspace:{experiment}:5"),"eventId":"source-prepared","eventSequence":1,"preparationDigest":"b".repeat(64)}});
            store
                .commit_guarded(
                    &config_key,
                    revision - 1,
                    &format!("experiment-configuration:{experiment}:{revision}"),
                    &value,
                    &[NewEvent::new(
                        format!("application:qualification-experiment-configuration:{experiment}"),
                        "experimentConfigurationObserved",
                        value.clone(),
                    )],
                    &[
                        ProjectionGuard {
                            key: EXECUTION.into(),
                            expected_revision: 1,
                        },
                        ProjectionGuard {
                            key: workspace_key.clone(),
                            expected_revision: 5,
                        },
                    ],
                )
                .unwrap();
        }
        let config = store
            .read_native_experiment_configuration_original(experiment, 3)
            .unwrap()
            .unwrap();
        for revision in 6..=workspace_revision {
            store
                .commit(
                    &workspace_key,
                    revision - 1,
                    &format!("source-workspace:{revision}"),
                    &json!({"revision":revision}),
                    &[],
                )
                .unwrap();
        }
        let binding = json!({"identity":identity,"request":{"commandId":Uuid::new_v4(),"attemptId":Uuid::new_v4(),"expectedConfigurationRevision":3,"expectedBindingDigest":"a".repeat(64)},"configurationSource":{"revision":3,"commandId":format!("experiment-configuration:{experiment}:3"),"eventId":config.events[0].id,"eventSequence":config.events[0].sequence,"recordDigest":"c".repeat(64)},"configurationRoot":"/historical-only","configurationSha256":"d".repeat(64),"recipeSha256":"e".repeat(64),"observerSourceSha256":"f".repeat(64),"bindingDigest":"a".repeat(64)});
        Self {
            dir,
            store,
            experiment,
            workspace,
            volume,
            workspace_revision,
            binding,
        }
    }
    fn key(&self) -> String {
        format!("qualification.experiment.metadata.v1.{}", self.experiment)
    }
    fn index(&self) -> String {
        format!(
            "qualification.experiment.metadata-index.v1.{}",
            self.experiment
        )
    }
    fn command(&self, r: u64) -> String {
        format!("experiment-metadata:{}:{r}", self.experiment)
    }
    fn write(&self, r: u64, owned: bool, exact: bool) -> CommandEvidence {
        let v = json!({"revision":r,"phase":match r {1=>"stagingClaimed",2=>"launchesClaimed",_=>"reconciliationRequired"},"binding":self.binding,"stagingMayHaveStarted":true,"stagingAttempted":if r==1{Value::Null}else{json!(true)},"stagedConfiguration":if r==1{Value::Null}else{json!({})},"launches":if r==1{vec![]}else{vec![json!({});3]},"observations":[],"failure":if r==3{json!("stopped")}else{Value::Null},"stopRequested":r==3,"executionAvailable":false,"qualificationAdvanced":false,"resourcesReleased":false});
        let mut guards = vec![ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: 1,
        }];
        if exact {
            guards.push(ProjectionGuard {
                key: format!(
                    "qualification.experiment.configuration.v1.{}",
                    self.experiment
                ),
                expected_revision: 3,
            });
        }
        guards.push(ProjectionGuard {
            key: format!("qualification.experiment.workspace.v1.{}", self.experiment),
            expected_revision: self.workspace_revision,
        });
        let updates = if r == 1 {
            vec![ProjectionUpdate {
                key: self.index(),
                expected_revision: 0,
                value: self.binding.clone(),
            }]
        } else {
            guards.push(ProjectionGuard {
                key: self.index(),
                expected_revision: 1,
            });
            vec![]
        };
        let events = [NewEvent::new(
            format!(
                "application:qualification-experiment-metadata:{}",
                self.experiment
            ),
            "experimentMetadataObserved",
            v.clone(),
        )];
        if owned {
            self.store
                .commit_with_inventory(
                    &self.key(),
                    r - 1,
                    &self.command(r),
                    &v,
                    &events,
                    &updates,
                    &guards,
                    &metadata_inventory(self.experiment, self.workspace, self.volume, r),
                )
                .unwrap();
        } else {
            self.store
                .commit_with_updates(
                    &self.key(),
                    r - 1,
                    &self.command(r),
                    &v,
                    &events,
                    &updates,
                    &guards,
                )
                .unwrap();
        }
        self.store
            .load_command_evidence(&self.key(), &self.command(r))
            .unwrap()
            .unwrap()
    }
    fn read(&self, r: u64) -> Result<Option<CommandEvidence>> {
        self.store
            .read_native_experiment_metadata_original(self.experiment, r)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("metadata.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn all_originals_legacy_index_and_later_workspace_guard_survive_core_and_cold_read() {
    let f = Fixture::new(8);
    let originals = [
        f.write(1, false, true),
        f.write(2, true, true),
        f.write(3, true, true),
    ];
    f.store
        .commit(
            EXECUTION,
            1,
            "later-metadata-core",
            &json!({"coreInstance":Uuid::new_v4(),"coreGeneration":2}),
            &[],
        )
        .unwrap();
    let before = f.count();
    let cold = Store::open(f.dir.path().join("metadata.db"), &KEY).unwrap();
    for (offset, original) in originals.into_iter().enumerate() {
        let revision = offset as u64 + 1;
        assert_eq!(f.read(revision).unwrap(), Some(original.clone()));
        assert_eq!(
            cold.read_native_experiment_metadata_original(f.experiment, revision)
                .unwrap(),
            Some(original)
        );
    }
    assert!(matches!(
        f.store
            .authenticated_command_projection(&f.key(), &f.command(1)),
        Err(Error::IntegrityFailed)
    ));
    assert_eq!(f.count(), before);
}
#[test]
fn missing_dependency_or_outside_finite_workspace_guard_never_matches_original_recipe() {
    for (workspace, exact) in [(5, false), (9, true)] {
        let f = Fixture::new(workspace);
        f.write(1, true, exact);
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn source_private_original_index_and_erased_inventory_damage_refuse_without_writes() {
    for damage in 0..7 {
        let f = Fixture::new(5);
        f.write(1, true, true);
        let original = f.command(1);
        f.corrupt(|c| match damage {
 0..=3=>{let target=match damage{0=>original.clone(),1=>receipt_command(&original),2=>footprint::command(&original),_=>footprint::command(&format!("experiment-configuration:{}:3",f.experiment))};assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);}
 4=>{c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&original]).unwrap();c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&original]).unwrap();assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&original]).unwrap(),1);}
 5=>{assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[f.index()]).unwrap(),1);}
 _=>{assert_eq!(c.execute("UPDATE projections SET value_json='{}' WHERE projection_key=?1",[f.index()]).unwrap(),1);}
 });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert_eq!(f.count(), before);
    }
}
#[test]
fn fixed_source_identity_and_exact_future_probe_are_not_authority_or_namespace_absence() {
    let mut f = Fixture::new(5);
    f.binding["configurationSource"]["eventId"] = json!(Uuid::new_v4());
    f.write(1, true, true);
    let before = f.count();
    assert!(f.read(1).is_err());
    assert!(f.read(2).unwrap().is_none());
    assert!(f.read(0).is_err());
    assert!(f.read(4).is_err());
    assert_eq!(f.count(), before);
}
