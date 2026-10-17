//! Historical fixed recipe fixtures only; no runtime observation or native owner.
use super::*;
use serde_json::json;
#[path = "execution_receipts_experiment_dependency_reuse_tests.rs"]
mod dependency_reuse_tests;
#[path = "execution_receipts_experiment_q_reuse_tests.rs"]
mod q_reuse_tests;
const KEY: [u8; 32] = [206; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    binding: Value,
}
impl Fixture {
    fn new() -> Self {
        Self::with_positive(true)
    }
    fn with_positive(observed: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("restricted.db"), &KEY).unwrap();
        let experiment = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let volume = Uuid::new_v4();
        let core = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "restricted-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        for (family, last) in [("workspace", 5), ("configuration", 3)] {
            for revision in 1..=last {
                store
                    .commit(
                        &format!("qualification.experiment.{family}.v1.{experiment}"),
                        revision - 1,
                        &format!("source-{family}-{revision}"),
                        &json!({"revision":revision}),
                        &[],
                    )
                    .unwrap();
            }
        }
        let identity = json!({"experimentId":experiment,"workspaceId":workspace,"volumeId":volume,"coreInstance":core,"coreGeneration":1});
        let request = json!({"commandId":Uuid::new_v4(),"attemptId":Uuid::new_v4(),"expectedConfigurationRevision":3,"expectedBindingDigest":"a".repeat(64)});
        let intent_binding = json!({"requestedDataOnly":true,"nativeEffectsAuthorized":false,"bindingDigest":"b".repeat(64),"positiveLaunchSha256":"c".repeat(64),"restrictedLaunchSha256":"c".repeat(64),"authorityDigest":"d".repeat(64),"context":{
            "identity":identity,"request":request,
            "preparationSource":{"revision":5,"commandId":format!("experiment-workspace:{experiment}:5"),"eventId":Uuid::new_v4(),"eventSequence":1,"preparationDigest":"e".repeat(64)},
            "configurationSource":{"revision":3,"commandId":format!("experiment-configuration:{experiment}:3"),"eventId":Uuid::new_v4(),"eventSequence":1,"recordDigest":"f".repeat(64)}
        }});
        let intent = json!({"revision":1,"phase":"intent","binding":intent_binding,"stopRequested":false,"nativeEffectsStarted":false,"userApprovalVerified":false,"executionAvailable":false});
        let intent_key = format!("qualification.experiment.execution-intent.v1.{experiment}");
        let intent_command = format!("experiment-execution-intent:{experiment}:1");
        store.commit_with_updates(&intent_key,0,&intent_command,&intent,&[NewEvent::new(format!("application:qualification-experiment-execution-intent:{experiment}"),"experimentExecutionIntentObserved",intent.clone())],&[ProjectionUpdate{key:format!("qualification.experiment.execution-intent-index.v1.{experiment}"),expected_revision:0,value:json!({"commandId":request["commandId"],"attemptId":request["attemptId"],"bindingDigest":"b".repeat(64)})}],&[
            ProjectionGuard{key:EXECUTION.into(),expected_revision:1},ProjectionGuard{key:format!("qualification.experiment.workspace.v1.{experiment}"),expected_revision:5},ProjectionGuard{key:format!("qualification.experiment.configuration.v1.{experiment}"),expected_revision:3}
        ]).unwrap();
        let saved = store
            .read_native_experiment_execution_intent_original(experiment, 1)
            .unwrap()
            .unwrap();
        let intent_source = json!({"revision":1,"commandId":intent_command,"eventId":saved.events[0].id,"eventSequence":saved.events[0].sequence,"recordDigest":"a".repeat(64)});
        let positive_binding = json!({"identity":identity,"request":{"commandId":Uuid::new_v4(),"expectedIntentRevision":1,"expectedIntentDigest":"a".repeat(64)},"intentSource":intent_source,"positiveLaunchSha256":"c".repeat(64),"authorityDigest":"d".repeat(64),"measurementObservedAtMs":1,"observerSourceSha256":"e".repeat(64),"bindingDigest":"f".repeat(64)});
        for revision in 1..=2 {
            let value = json!({"revision":revision,"phase":if revision==1{"launchClaimed"}else if observed{"observed"}else{"stoppedBeforeLaunch"},"binding":positive_binding,"nativeEffectsMayHaveStarted":true,"spawnAttempted":if revision==1{Value::Null}else{Value::Bool(observed)},"stopRequested":revision==2&&!observed,"failure":if revision==2&&!observed{Value::String("stopped".into())}else{Value::Null},"observation":if revision==1||!observed{Value::Null}else{json!({})},"executionAvailable":false,"qualificationAdvanced":false,"resourcesReleased":false});
            let index = format!("qualification.experiment.positive-control-index.v1.{experiment}");
            let mut guards = vec![
                ProjectionGuard {
                    key: EXECUTION.into(),
                    expected_revision: 1,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.execution-intent.v1.{experiment}"),
                    expected_revision: 1,
                },
            ];
            let updates = if revision == 1 {
                vec![ProjectionUpdate {
                    key: index,
                    expected_revision: 0,
                    value: positive_binding.clone(),
                }]
            } else {
                guards.push(ProjectionGuard {
                    key: index,
                    expected_revision: 1,
                });
                vec![]
            };
            if revision == 1 || observed {
                guards.extend([
                    ProjectionGuard {
                        key: format!("qualification.experiment.workspace.v1.{experiment}"),
                        expected_revision: 5,
                    },
                    ProjectionGuard {
                        key: format!("qualification.experiment.configuration.v1.{experiment}"),
                        expected_revision: 3,
                    },
                ]);
            }
            store
                .commit_with_updates(
                    &format!("qualification.experiment.positive-control.v1.{experiment}"),
                    revision - 1,
                    &format!("experiment-positive-control:{experiment}:{revision}"),
                    &value,
                    &[NewEvent::new(
                        format!(
                            "application:qualification-experiment-positive-control:{experiment}"
                        ),
                        "experimentPositiveControlObserved",
                        value.clone(),
                    )],
                    &updates,
                    &guards,
                )
                .unwrap();
        }
        let positive = store
            .read_native_experiment_positive_control_original(experiment, 2)
            .unwrap()
            .unwrap();
        let binding = json!({"identity":identity,"request":{"commandId":Uuid::new_v4(),"expectedIntentRevision":1,"expectedIntentDigest":"a".repeat(64),"expectedPositiveRevision":2,"expectedPositiveDigest":"b".repeat(64)},"intentSource":intent_source,"positiveSource":{"revision":2,"commandId":format!("experiment-positive-control:{experiment}:2"),"eventId":positive.events[0].id,"eventSequence":positive.events[0].sequence,"recordDigest":"b".repeat(64)},"restrictedLaunchSha256":"c".repeat(64),"authorityDigest":"d".repeat(64),"measurementObservedAtMs":1,"observerSourceSha256":"e".repeat(64),"bindingDigest":"f".repeat(64),"orderedEofClaimed":true,"streamSourceSha256":"e".repeat(64)});
        Self {
            dir,
            store,
            experiment,
            workspace,
            volume,
            binding,
        }
    }
    fn key(&self) -> String {
        format!(
            "qualification.experiment.restricted-canary.v1.{}",
            self.experiment
        )
    }
    fn index(&self) -> String {
        format!(
            "qualification.experiment.restricted-canary-index.v1.{}",
            self.experiment
        )
    }
    fn command(&self, rev: u64) -> String {
        format!("experiment-restricted-canary:{}:{rev}", self.experiment)
    }
    fn write(&self, revision: u64, owned: bool, exact_guards: bool) -> CommandEvidence {
        let value = json!({"revision":revision,"phase":if revision==1{"sequenceClaimed"}else{"stoppedBeforeLaunch"},"binding":self.binding,"nativeEffectsMayHaveStarted":true,"spawnAttempted":if revision==1{Value::Null}else{Value::Bool(false)},"stopRequested":revision==2,"failure":if revision==1{Value::Null}else{Value::String("stopped".into())},"observation":null,"executionAvailable":false,"qualificationAdvanced":false,"resourcesReleased":false});
        let events = [NewEvent::new(
            format!(
                "application:qualification-experiment-restricted-canary:{}",
                self.experiment
            ),
            "experimentRestrictedCanaryObserved",
            value.clone(),
        )];
        let mut guards = vec![
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: format!(
                    "qualification.experiment.execution-intent.v1.{}",
                    self.experiment
                ),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: format!(
                    "qualification.experiment.positive-control.v1.{}",
                    self.experiment
                ),
                expected_revision: 2,
            },
        ];
        let updates = if revision == 1 {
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
        if (revision == 1) == exact_guards {
            guards.extend([
                ProjectionGuard {
                    key: format!("qualification.experiment.workspace.v1.{}", self.experiment),
                    expected_revision: 5,
                },
                ProjectionGuard {
                    key: format!(
                        "qualification.experiment.configuration.v1.{}",
                        self.experiment
                    ),
                    expected_revision: 3,
                },
            ]);
        }
        if owned {
            self.store
                .commit_with_inventory(
                    &self.key(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
                    &updates,
                    &guards,
                    &restricted_inventory(self.experiment, self.workspace, self.volume, revision),
                )
                .unwrap();
        } else {
            self.store
                .commit_with_updates(
                    &self.key(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
                    &updates,
                    &guards,
                )
                .unwrap();
        }
        self.store
            .load_command_evidence(&self.key(), &self.command(revision))
            .unwrap()
            .unwrap()
    }
    fn read(&self, revision: u64) -> Result<Option<CommandEvidence>> {
        self.store
            .read_native_experiment_restricted_canary_original(self.experiment, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("restricted.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn legacy_claim_and_owned_stopped_original_index_survive_later_core_and_cold_read() {
    let f = Fixture::new();
    let claim = f.write(1, false, true);
    let stopped = f.write(2, true, true);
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
    assert_eq!(f.read(1).unwrap(), Some(claim.clone()));
    assert_eq!(f.read(2).unwrap(), Some(stopped.clone()));
    let cold = Store::open(f.dir.path().join("restricted.db"), &KEY).unwrap();
    assert_eq!(
        cold.read_native_experiment_restricted_canary_original(f.experiment, 1)
            .unwrap(),
        Some(claim)
    );
    assert_eq!(
        cold.read_native_experiment_restricted_canary_original(f.experiment, 2)
            .unwrap(),
        Some(stopped)
    );
    assert_eq!(f.count(), before);
}
#[test]
fn phase_specific_original_guard_recipe_never_accepts_missing_or_extra_source_guards() {
    for revision in 1..=2 {
        let f = Fixture::new();
        if revision == 2 {
            f.write(1, true, true);
        }
        f.write(revision, true, false);
        let before = f.count();
        assert!(f.read(revision).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn missing_private_sources_index_or_all_declared_inventory_cannot_become_legacy() {
    for damage in 0..8 {
        let f = Fixture::new();
        f.write(1, true, true);
        let command = f.command(1);
        f.corrupt(|c|match damage{
            0..=4=>{let target=match damage{0=>command.clone(),1=>receipt_command(&command),2=>footprint::command(&command),3=>footprint::command(&format!("experiment-execution-intent:{}:1",f.experiment)),_=>footprint::command(&format!("experiment-positive-control:{}:2",f.experiment))};assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);}
            5=>{c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&command]).unwrap();assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&command]).unwrap(),1);}
            6=>{assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[f.index()]).unwrap(),1);}
            _=>{assert_eq!(c.execute("UPDATE projections SET value_json='{}' WHERE projection_key=?1",[f.index()]).unwrap(),1);}
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert_eq!(f.count(), before);
    }
}
#[test]
fn unknown_original_is_only_an_exact_receipt_probe_and_wrong_source_event_refuses() {
    let mut f = Fixture::new();
    f.binding["positiveSource"]["eventId"] = json!(Uuid::new_v4());
    f.write(1, true, true);
    let before = f.count();
    assert!(f.read(1).is_err());
    assert!(f.read(2).unwrap().is_none());
    assert_eq!(f.count(), before);
}

#[test]
fn stopped_positive_or_reused_original_request_identity_never_satisfies_fixed_sources() {
    let stopped = Fixture::with_positive(false);
    stopped.write(1, true, true);
    let before = stopped.count();
    assert!(stopped.read(1).is_err());
    assert_eq!(stopped.count(), before);
    let mut alias = Fixture::new();
    let positive = alias
        .store
        .read_native_experiment_positive_control_original(alias.experiment, 2)
        .unwrap()
        .unwrap();
    alias.binding["request"]["commandId"] =
        positive.projection["binding"]["request"]["commandId"].clone();
    alias.write(1, true, true);
    let before = alias.count();
    assert!(alias.read(1).is_err());
    assert_eq!(alias.count(), before);
}
