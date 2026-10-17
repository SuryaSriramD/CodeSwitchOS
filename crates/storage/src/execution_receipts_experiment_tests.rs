//! Actual encrypted original recipes only; these fixtures create no native owner.
use super::*;
use serde_json::json;
const KEY: [u8; 32] = [203; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    experiment: Uuid,
    workspace: Uuid,
    volume: Uuid,
    core: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("experiment.db"), &KEY).unwrap();
        let core = Uuid::new_v4();
        store
            .commit(
                EXECUTION,
                0,
                "experiment-test-core",
                &json!({"coreInstance":core,"coreGeneration":1}),
                &[],
            )
            .unwrap();
        Self {
            dir,
            store,
            experiment: Uuid::new_v4(),
            workspace: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            core,
        }
    }
    fn name(&self) -> String {
        format!("qualification.experiment.workspace.v1.{}", self.experiment)
    }
    fn command(&self, revision: u64) -> String {
        format!("experiment-workspace:{}:{revision}", self.experiment)
    }
    fn write(&self, revision: u64, owned: bool) -> CommandEvidence {
        let value = json!({"revision":revision,"identity":{"experimentId":self.experiment,"volumeId":self.volume,"workspaceId":self.workspace,"coreInstance":self.core,"coreGeneration":1},"executionAvailable":false});
        let events = [NewEvent::new(
            WORKSPACE_EVENTS,
            "experimentWorkspaceObserved",
            value.clone(),
        )];
        let guards = [ProjectionGuard {
            key: EXECUTION.into(),
            expected_revision: 1,
        }];
        if owned {
            self.store
                .commit_with_inventory(
                    &self.name(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
                    &[],
                    &guards,
                    &workspace_inventory(self.experiment, self.workspace, self.volume),
                )
                .unwrap();
        } else {
            self.store
                .commit_guarded(
                    &self.name(),
                    revision - 1,
                    &self.command(revision),
                    &value,
                    &events,
                    &guards,
                )
                .unwrap();
        }
        self.store
            .load_command_evidence(&self.name(), &self.command(revision))
            .unwrap()
            .unwrap()
    }
    fn read(&self, revision: u64) -> Result<Option<CommandEvidence>> {
        self.store
            .read_native_experiment_workspace_original(self.experiment, revision)
    }
    fn count(&self) -> u64 {
        self.store
            .lock()
            .unwrap()
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn corrupt(&self, f: impl FnOnce(&Connection)) {
        let c = Connection::open(self.dir.path().join("experiment.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        f(&c);
    }
}
#[test]
fn legacy_and_owned_workspace_originals_survive_later_heads_and_execution_revisions() {
    let f = Fixture::new();
    let legacy = f.write(1, false);
    let owned = f.write(2, true);
    f.store
        .commit(
            EXECUTION,
            1,
            "experiment-later-core",
            &json!({"coreInstance":Uuid::new_v4(),"coreGeneration":2}),
            &[],
        )
        .unwrap();
    let before = f.count();
    assert_eq!(f.read(1).unwrap(), Some(legacy.clone()));
    assert_eq!(f.read(2).unwrap(), Some(owned.clone()));
    assert_eq!(f.count(), before);
    assert!(matches!(
        f.store
            .authenticated_command_projection(&f.name(), &f.command(1)),
        Err(Error::IntegrityFailed)
    ));
    assert_eq!(
        f.store
            .authenticated_command_projection(&f.name(), &f.command(2))
            .unwrap()
            .unwrap()
            .ownership,
        application()
    );
    let reopened = Store::open(f.dir.path().join("experiment.db"), &KEY).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_workspace_original(f.experiment, 1)
            .unwrap(),
        Some(legacy)
    );
    assert_eq!(
        reopened
            .read_native_experiment_workspace_original(f.experiment, 2)
            .unwrap(),
        Some(owned)
    );
    assert_eq!(f.count(), before);
}
#[test]
fn erased_or_corrupt_new_inventory_never_becomes_legacy() {
    for all in [false, true] {
        let f = Fixture::new();
        f.write(1, true);
        let command = f.command(1);
        f.corrupt(|c| {
            if all {
                c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();
                c.execute("DELETE FROM data_inventory_records WHERE origin_command_id=?1",[&command]).unwrap();
                assert_eq!(c.execute("DELETE FROM data_inventory_commits WHERE command_id=?1",[&command]).unwrap(),1);
            } else {
                assert_eq!(c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='command' AND record_id=?1",[&command]).unwrap(),1);
            }
        });
        assert!(f
            .store
            .load_command_evidence(&f.name(), &command)
            .unwrap()
            .is_some());
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn missing_exact_public_original_q_or_private_witness_refuses_without_repair() {
    for which in 0..3 {
        let f = Fixture::new();
        f.write(1, true);
        let command = f.command(1);
        let target = match which {
            0 => command.clone(),
            1 => receipt_command(&command),
            _ => footprint::command(&command),
        };
        f.corrupt(|c| {
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [target])
                    .unwrap(),
                1
            )
        });
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}
#[test]
fn fixed_command_probes_do_not_confuse_later_unused_revision_with_mutable_head() {
    let f = Fixture::new();
    f.write(1, true);
    let before = f.count();
    assert!(f.read(2).unwrap().is_none());
    assert!(matches!(f.read(0), Err(Error::InvalidInput)));
    assert!(matches!(f.read(9), Err(Error::InvalidInput)));
    assert!(matches!(
        f.store
            .read_native_experiment_workspace_original(Uuid::nil(), 1),
        Err(Error::InvalidInput)
    ));
    assert_eq!(f.count(), before);
}
#[test]
fn changed_original_body_and_matching_event_cannot_replace_protected_identity() {
    let f = Fixture::new();
    let evidence = f.write(1, true);
    let command = f.command(1);
    let mut changed = evidence.projection;
    changed["identity"]["workspaceId"] = json!(Uuid::new_v4());
    f.corrupt(|c| {
        assert_eq!(
            c.execute(
                "UPDATE commands SET projection_json=?1 WHERE command_id=?2",
                params![changed.to_string(), command]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            c.execute(
                "UPDATE events SET payload_json=?1 WHERE sequence=?2",
                params![changed.to_string(), evidence.events[0].sequence]
            )
            .unwrap(),
            1
        );
    });
    let before = f.count();
    assert!(f.read(1).is_err());
    assert_eq!(f.count(), before);
}

#[test]
fn workspace_q_reuse_is_local_to_each_fresh_original_read() {
    let f = Fixture::new();
    let legacy = f.write(1, false);
    let owned = f.write(2, true);
    let before = f.count();
    for (revision, expected) in [(1, legacy), (2, owned)] {
        for _ in 0..2 {
            let (result, counts) = original_companion::q_read_counts::capture(|| f.read(revision));
            assert_eq!(result.unwrap(), Some(expected.clone()));
            assert_eq!(
                counts,
                std::collections::BTreeMap::from([(receipt_command(&f.command(revision)), 1)])
            );
        }
    }
    assert_eq!(f.count(), before);
}

#[test]
fn workspace_next_read_refuses_changed_q_or_complete_footprint() {
    for q in [false, true] {
        let f = Fixture::new();
        f.write(1, true);
        assert!(f.read(1).unwrap().is_some());
        let target = if q {
            receipt_command(&f.command(1))
        } else {
            footprint::command(&f.command(1))
        };
        f.corrupt(|c| {
            assert_eq!(
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                    [&target],
                )
                .unwrap(),
                1
            );
        });
        let before = f.count();
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}

#[test]
fn workspace_q_return_refuses_terminal_or_aggregate_budget_exhaustion() {
    let f = Fixture::new();
    let original = f.write(1, true);
    let projection = Projection {
        revision: 1,
        value: original.projection,
    };
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut charges = Vec::new();
    let receipt = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.name(),
        &f.command(1),
        &projection,
        &mut |n| {
            charges.push(n);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(receipt.original.command_id, f.command(1));
    assert_eq!(charges.last(), Some(&0));
    let mut visited = 0;
    let terminal = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.name(),
        &f.command(1),
        &projection,
        &mut |n| {
            assert_eq!(n, charges[visited]);
            visited += 1;
            if visited == charges.len() {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(terminal, Err(Error::InvalidInput)));
    assert_eq!(visited, charges.len());
    // Every individual charge fits; their aggregate must still be enforced.
    let limit = *charges.iter().max().unwrap();
    assert!(charges.iter().sum::<usize>() > limit);
    let mut spent = 0usize;
    let bounded = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.name(),
        &f.command(1),
        &projection,
        &mut |n| {
            assert!(n <= limit);
            spent += n;
            if spent > limit {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(bounded, Err(Error::InvalidInput)));
    assert!(spent > limit);
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}
