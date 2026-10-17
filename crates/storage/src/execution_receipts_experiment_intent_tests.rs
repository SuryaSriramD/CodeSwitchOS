//! Minimal historical recipe fixtures, never a native experiment/launch owner.
use super::*;
use serde_json::json;
#[path = "execution_receipts_experiment_intent_pair_tests.rs"]
mod intent_pair_tests;
const KEY: [u8; 32] = [205; 32];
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
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("intent.db"), &KEY).unwrap();
        let core = Uuid::new_v4();
        let experiment = Uuid::new_v4();
        let workspace = Uuid::new_v4();
        let volume = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "intent-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        for (family, maximum) in [("workspace", 5), ("configuration", 3)] {
            for revision in 1..=maximum {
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
        let binding = json!({"requestedDataOnly":true,"nativeEffectsAuthorized":false,"bindingDigest":"a".repeat(64),"context":{
            "identity":{"experimentId":experiment,"workspaceId":workspace,"volumeId":volume,"coreInstance":core,"coreGeneration":1},
            "request":{"commandId":Uuid::new_v4(),"attemptId":Uuid::new_v4(),"expectedConfigurationRevision":3,"expectedBindingDigest":"b".repeat(64)},
            "preparationSource":{"revision":5,"commandId":format!("experiment-workspace:{experiment}:5"),"eventId":Uuid::new_v4(),"eventSequence":1,"preparationDigest":"c".repeat(64)},
            "configurationSource":{"revision":3,"commandId":format!("experiment-configuration:{experiment}:3"),"eventId":Uuid::new_v4(),"eventSequence":2,"recordDigest":"d".repeat(64)}
        }});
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
            "qualification.experiment.execution-intent.v1.{}",
            self.experiment
        )
    }
    fn index(&self) -> String {
        format!(
            "qualification.experiment.execution-intent-index.v1.{}",
            self.experiment
        )
    }
    fn command(&self, revision: u64) -> String {
        format!("experiment-execution-intent:{}:{revision}", self.experiment)
    }
    fn write(
        &self,
        revision: u64,
        owned: bool,
        workspace_revision: u64,
        config_revision: u64,
        index_revision: u64,
    ) -> CommandEvidence {
        let value = json!({"revision":revision,"phase":if revision==1{"intent"}else{"stoppedBeforeLaunch"},"binding":self.binding,"stopRequested":revision==2,"nativeEffectsStarted":false,"userApprovalVerified":false,"executionAvailable":false});
        let events = [NewEvent::new(
            format!(
                "application:qualification-experiment-execution-intent:{}",
                self.experiment
            ),
            "experimentExecutionIntentObserved",
            value.clone(),
        )];
        let mut guards = vec![
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: format!("qualification.experiment.workspace.v1.{}", self.experiment),
                expected_revision: workspace_revision,
            },
            ProjectionGuard {
                key: format!(
                    "qualification.experiment.configuration.v1.{}",
                    self.experiment
                ),
                expected_revision: config_revision,
            },
        ];
        let updates = if revision == 1 {
            vec![ProjectionUpdate {
                key: self.index(),
                expected_revision: 0,
                value: json!({"commandId":self.binding["context"]["request"]["commandId"],"attemptId":self.binding["context"]["request"]["attemptId"],"bindingDigest":self.binding["bindingDigest"]}),
            }]
        } else {
            guards.push(ProjectionGuard {
                key: self.index(),
                expected_revision: index_revision,
            });
            vec![]
        };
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
                    &intent_inventory(self.experiment, self.workspace, self.volume, revision),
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
            .read_native_experiment_execution_intent_original(self.experiment, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn advance_sources(&self, workspace_end: u64, config_end: u64) {
        for (family, start, end) in [
            ("workspace", 6, workspace_end),
            ("configuration", 4, config_end),
        ] {
            for revision in start..=end {
                self.store
                    .commit(
                        &format!("qualification.experiment.{family}.v1.{}", self.experiment),
                        revision - 1,
                        &format!("later-{family}-{revision}"),
                        &json!({"revision":revision}),
                        &[],
                    )
                    .unwrap();
            }
        }
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("intent.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn legacy_first_index_and_owned_stop_are_original_history_after_source_and_core_advance() {
    let f = Fixture::new();
    let first = f.write(1, false, 5, 3, 0);
    f.advance_sources(8, 4);
    let stopped = f.write(2, true, 8, 4, 1);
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
    assert_eq!(f.read(1).unwrap(), Some(first.clone()));
    assert_eq!(f.read(2).unwrap(), Some(stopped.clone()));
    let reopened = Store::open(f.dir.path().join("intent.db"), &KEY).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_execution_intent_original(f.experiment, 1)
            .unwrap(),
        Some(first)
    );
    assert_eq!(
        reopened
            .read_native_experiment_execution_intent_original(f.experiment, 2)
            .unwrap(),
        Some(stopped)
    );
    assert_eq!(f.count(), before);
}
#[test]
fn exact_first_guards_and_stopped_guard_domain_refuse_other_native_recipes() {
    for damage in 0..4 {
        let f = Fixture::new();
        if damage == 0 {
            f.advance_sources(6, 3);
            f.write(1, true, 6, 3, 0);
        } else {
            f.write(1, true, 5, 3, 0);
            match damage {
                1 => {
                    f.advance_sources(9, 3);
                    f.write(2, true, 9, 3, 1);
                }
                2 => {
                    f.advance_sources(5, 5);
                    f.write(2, true, 5, 5, 1);
                }
                _ => {
                    f.store
                        .commit(&f.index(), 1, "not-original-index", &json!({}), &[])
                        .unwrap();
                    f.write(2, true, 5, 3, 2);
                }
            }
        }
        let before = f.count();
        assert!(f.read(if damage == 0 { 1 } else { 2 }).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn missing_protected_receipt_or_erased_declared_inventory_never_becomes_legacy() {
    for damage in 0..6 {
        let f = Fixture::new();
        f.write(1, true, 5, 3, 0);
        let command = f.command(1);
        f.corrupt(|c|{
            match damage {
                0..=2=>{let target=match damage{0=>command.clone(),1=>receipt_command(&command),_=>footprint::command(&command)};assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);}
                3=>{c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&command]).unwrap();assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&command]).unwrap(),1);}
                4=>{assert_eq!(c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[f.index()]).unwrap(),1);}
                _=>{assert_eq!(c.execute("UPDATE projections SET value_json='{}' WHERE projection_key=?1",[f.index()]).unwrap(),1);}
            }
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert_eq!(f.count(), before);
    }
}
#[test]
fn exact_new_original_probe_does_not_treat_existing_mutable_head_as_occupied() {
    let f = Fixture::new();
    f.write(1, true, 5, 3, 0);
    let before = f.count();
    assert!(f.read(2).unwrap().is_none());
    assert_eq!(f.count(), before);
    assert!(f
        .store
        .read_native_experiment_execution_intent_original(Uuid::nil(), 1)
        .is_err());
    assert!(f.read(3).is_err());
}
