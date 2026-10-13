//! Fixed historical configuration recipes; no native configuration owner is minted.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [204; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    core: Uuid,
}
impl Fixture {
    fn new(workspace_revision: u64) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("configuration.db"), &KEY).unwrap();
        let core = Uuid::new_v4();
        let experiment = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "configuration-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        for revision in 1..=workspace_revision {
            store
                .commit(
                    &format!("qualification.experiment.workspace.v1.{experiment}"),
                    revision - 1,
                    &format!("workspace-source-{revision}"),
                    &json!({"revision":revision}),
                    &[],
                )
                .unwrap();
        }
        Self {
            dir,
            store,
            experiment,
            workspace: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            core,
        }
    }
    fn key(&self) -> String {
        format!(
            "qualification.experiment.configuration.v1.{}",
            self.experiment
        )
    }
    fn command(&self, revision: u64) -> String {
        format!("experiment-configuration:{}:{revision}", self.experiment)
    }
    fn write(
        &self,
        revision: u64,
        owned: bool,
        source_revision: u64,
        workspace_revision: u64,
    ) -> CommandEvidence {
        let value = json!({"revision":revision,"identity":{"experimentId":self.experiment,"workspaceId":self.workspace,"volumeId":self.volume,"coreInstance":self.core,"coreGeneration":1},"executionAvailable":false,"preparationSource":{"revision":source_revision,"commandId":format!("experiment-workspace:{}:{source_revision}",self.experiment),"eventId":"original-preparation-event","eventSequence":1,"preparationDigest":"a".repeat(64)}});
        let events = [NewEvent::new(
            format!(
                "application:qualification-experiment-configuration:{}",
                self.experiment
            ),
            "experimentConfigurationObserved",
            value.clone(),
        )];
        let guards = [
            ProjectionGuard {
                key: EXECUTION.into(),
                expected_revision: 1,
            },
            ProjectionGuard {
                key: format!("qualification.experiment.workspace.v1.{}", self.experiment),
                expected_revision: workspace_revision,
            },
        ];
        if owned {
            self.store
                .commit_with_inventory(
                    &self.key(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
                    &[],
                    &guards,
                    &configuration_inventory(self.experiment, self.workspace, self.volume),
                )
                .unwrap();
        } else {
            self.store
                .commit_guarded(
                    &self.key(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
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
            .read_native_experiment_configuration_original(self.experiment, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("configuration.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn exact_legacy_and_new_configuration_guards_survive_later_workspace_core_and_head() {
    let f = Fixture::new(6);
    let old = f.write(1, false, 5, 6);
    let new = f.write(2, true, 5, 6);
    f.store
        .commit(
            &format!("qualification.experiment.workspace.v1.{}", f.experiment),
            6,
            "later-workspace",
            &json!({"revision":7}),
            &[],
        )
        .unwrap();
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
    assert_eq!(f.read(1).unwrap(), Some(old.clone()));
    assert_eq!(f.read(2).unwrap(), Some(new.clone()));
    assert_eq!(f.count(), before);
    let reopened = Store::open(f.dir.path().join("configuration.db"), &KEY).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_configuration_original(f.experiment, 1)
            .unwrap(),
        Some(old)
    );
    assert_eq!(
        reopened
            .read_native_experiment_configuration_original(f.experiment, 2)
            .unwrap(),
        Some(new)
    );
    assert_eq!(f.count(), before);
}
#[test]
fn original_guard_outside_closed_source_to_eight_domain_cannot_match() {
    for (workspace_revision, source_revision) in [(4, 5), (9, 5)] {
        let f = Fixture::new(workspace_revision);
        f.write(1, true, source_revision, workspace_revision);
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn missing_original_q_private_and_erased_or_corrupt_new_inventory_refuse() {
    for damage in 0..5 {
        let f = Fixture::new(5);
        f.write(1, true, 5, 5);
        let command = f.command(1);
        f.corrupt(|c| {
            if damage<=2 {
                let target=match damage {0=>command.clone(),1=>receipt_command(&command),_=>footprint::command(&command)};
                assert_eq!(c.execute("DELETE FROM commands WHERE command_id=?1",[target]).unwrap(),1);
            } else if damage==3 {
                c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();
                c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&command]).unwrap();
                assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&command]).unwrap(),1);
            } else {assert_eq!(c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='command' AND record_id=?1",[&command]).unwrap(),1);}
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "damage {damage}");
        assert_eq!(f.count(), before);
    }
}
#[test]
fn fixed_configuration_original_probe_never_treats_current_head_as_new_receipt() {
    let f = Fixture::new(5);
    f.write(1, true, 5, 5);
    let before = f.count();
    assert!(f.read(2).unwrap().is_none());
    assert!(f.read(0).is_err());
    assert!(f.read(5).is_err());
    assert_eq!(f.count(), before);
}
