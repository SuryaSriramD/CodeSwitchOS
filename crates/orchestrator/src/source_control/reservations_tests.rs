//! Disposable Store metadata only. No Git command, bundle, backup, copy,
//! installer, native process or live SCM completion token is constructed.
use super::*;
use codeswitch_storage::ProjectionUpdate;
use codeswitch_workspace::source_control::ScmAction;
use std::os::unix::fs::PermissionsExt;

struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    session: CoreSession,
    record: Record,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let store = Store::open(directory.path().join("state.db"), &[87; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("scm-census-fixture", 0)
            .unwrap()
            .session;
        let project_id = Uuid::new_v4();
        let id = Uuid::new_v4();
        let request = ScmOperationRequest {
            scope: ScmScope {
                expected_project_id: project_id,
                expected_project_revision: 1,
                repository_id: "fixture-repository".into(),
            },
            request_id: id,
            state_token: "fixture-state".into(),
            action: ScmAction::Stage {
                paths: vec!["fixture.txt".into()],
            },
        };
        let request_digest = request_digest(&request).unwrap();
        let owner = scm::ScmExecutionRun {
            id,
            project_id,
            request_digest: request_digest.clone(),
            leases: vec![execution::DurableWriterLease {
                generation: 1,
                admitted_core_generation: session.generation(),
                scope: PhysicalScope::observe(directory.path()).unwrap(),
                state: execution::LeaseState::Held,
            }],
            started: false,
            finished: false,
            unknown: false,
        };
        let record = Record {
            revision: 1,
            command_id: command(id, 1),
            request_digest,
            request: request.clone(),
            core_instance: session.instance(),
            core_generation: session.generation(),
            stage: Stage::Intent,
            owner: Some(owner),
            view: ScmOperation {
                request_id: id,
                project_id,
                repository_id: request.scope.repository_id.clone(),
                kind: action_kind(&request).unwrap(),
                phase: ScmOperationPhase::Running,
                message: "Fixture metadata only".into(),
                output: String::new(),
                started_at: "2026-10-08T00:00:00Z".into(),
                finished_at: None,
                reconciliation: None,
            },
            preimage: None,
        };
        Self {
            directory,
            store,
            session,
            record,
        }
    }
    fn db(&self) -> rusqlite::Connection {
        let db = rusqlite::Connection::open(self.directory.path().join("state.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "57".repeat(32)))
            .unwrap();
        db
    }
    fn reopening_refuses_original(self) -> bool {
        let Self {
            directory,
            store,
            session,
            record,
        } = self;
        drop(store);
        match Store::open(directory.path().join("state.db"), &[87; 32]) {
            // The native open boundary may reject the damaged protected
            // original before reservation inspection can run. This preserves
            // the corruption refusal; unrelated I/O failures are not accepted.
            Err(codeswitch_storage::Error::IntegrityFailed) => true,
            Err(error) => panic!("unexpected corrupted-fixture open failure: {error}"),
            Ok(store) => Self {
                directory,
                store,
                session,
                record,
            }
            .states()
            .is_err(),
        }
    }
    fn corrupt(&self, sql: &str) {
        let db = self.db();
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        db.execute_batch(sql).unwrap();
    }
    fn persist(&self, record: &Record, owner: Option<scm::ScmExecutionRun>) {
        let mut snapshot = ExecutionAuthority::new(&self.store).snapshot().unwrap();
        let revision = snapshot.revision;
        snapshot.revision += 1;
        if let Some(owner) = owner {
            snapshot.last_writer_generation = snapshot.last_writer_generation.max(1);
            snapshot.scm_runs.insert(owner.id, owner);
        }
        let update = ProjectionUpdate {
            key: execution::KEY.into(),
            expected_revision: revision,
            // Preserve the real stored field shape; this digest labels the
            // disposable metadata recipe and never proves a process outcome.
            value: serde_json::json!({"snapshot": snapshot, "digest": request_digest(&record.request).unwrap()}),
        };
        let gate = self.store.dispatch_guard().unwrap();
        if record.owner.is_some() {
            commit(&self.store, &gate, record, update, &[]).unwrap();
        } else {
            self.store
                .commit_with_inventory_with_dispatch(
                    &gate,
                    &key(record.view.request_id),
                    0,
                    &record.command_id,
                    &serde_json::to_value(record).unwrap(),
                    &[NewEvent::new(
                        record.view.project_id.to_string(),
                        "sourceControlRejected",
                        serde_json::to_value(&record.view).unwrap(),
                    )],
                    &[],
                    &[],
                    &CommitInventory::project(&record.view.project_id.to_string(), 1),
                )
                .unwrap();
        }
    }
    fn original(&self) {
        self.persist(&self.record, self.record.owner.clone());
    }
    fn terminal(&self, unknown: bool) {
        let mut record = self.record.clone();
        record.stage = Stage::Started;
        advance(&mut record).unwrap();
        let mut owner = record.owner.clone().unwrap();
        owner.started = true;
        self.persist(&record, Some(owner.clone()));
        record.stage = Stage::Finished;
        record.view.phase = if unknown {
            ScmOperationPhase::Unknown
        } else {
            ScmOperationPhase::Succeeded
        };
        record.view.finished_at = Some("2026-10-08T00:00:01Z".into());
        advance(&mut record).unwrap();
        owner.finished = !unknown;
        owner.unknown = unknown;
        for lease in &mut owner.leases {
            lease.state = if unknown {
                execution::LeaseState::ReconciliationRequired
            } else {
                execution::LeaseState::Released
            };
        }
        self.persist(&record, Some(owner));
    }
    fn states(&self) -> Result<Vec<ScmReservationObservation>> {
        let gate = self.store.dispatch_guard().unwrap();
        Ok(ExecutionAuthority::new(&self.store)
            .observe_reservations_with_dispatch(&gate, &self.session)?
            .scm_reservations()
            .to_vec())
    }
    fn omit_aggregate_owner(&self) {
        let mut projection = self.store.load_projection(execution::KEY).unwrap().unwrap();
        projection.value["snapshot"]["scmRuns"] = serde_json::json!({});
        self.db()
            .execute(
                "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
                rusqlite::params![projection.value.to_string(), execution::KEY],
            )
            .unwrap();
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.db()
            .query_row(
                "SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM data_inventory_commits)",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }
}

#[test]
fn empty_scm_never_certifies_other_domains_or_accepts_foreign_guard_core() {
    let f = Fixture::new();
    let other = Fixture::new();
    let gate = f.store.dispatch_guard().unwrap();
    let foreign = other.store.dispatch_guard().unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    let observation = authority
        .observe_reservations_with_dispatch(&gate, &f.session)
        .unwrap();
    assert!(observation.scm_reservations().is_empty());
    assert!(!observation.incomplete_domains().is_empty());
    observation.revalidate().unwrap();
    assert!(authority
        .observe_reservations_with_dispatch(&foreign, &f.session)
        .is_err());
    assert!(authority
        .observe_reservations_with_dispatch(&gate, &other.session)
        .is_err());
}

#[test]
fn original_held_unknown_and_released_metadata_are_distinct() {
    for unknown in [false, true] {
        let f = Fixture::new();
        f.original();
        assert_eq!(f.states().unwrap()[0].state, ScmReservationState::Held);
        f.terminal(unknown);
        assert_eq!(
            f.states().unwrap()[0].state,
            if unknown {
                ScmReservationState::RecoveryRequired
            } else {
                ScmReservationState::Released
            }
        );
    }
    let f = Fixture::new();
    let mut rejected = f.record.clone();
    rejected.owner = None;
    rejected.stage = Stage::Finished;
    rejected.view.phase = ScmOperationPhase::Failed;
    rejected.view.finished_at = Some("2026-10-08T00:00:00Z".into());
    f.persist(&rejected, None);
    assert_eq!(
        f.states().unwrap()[0].state,
        ScmReservationState::RejectedBeforeReservation
    );
}

#[test]
fn missing_or_rolled_back_execution_cannot_hide_retained_scm_original() {
    for missing in [false, true] {
        let f = Fixture::new();
        f.original();
        if missing {
            f.corrupt("DELETE FROM projections WHERE projection_key='execution.authority.v1'");
        } else {
            f.omit_aggregate_owner();
            assert!(ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .scm_runs
                .is_empty());
        }
        assert!(f.states().is_err());
    }
}

#[test]
fn original_inventory_or_commit_only_survivor_is_not_an_empty_domain() {
    for retained in ["inventory", "commit"] {
        let f = Fixture::new();
        f.original();
        f.omit_aggregate_owner();
        let id = command(f.record.view.request_id, 1);
        let primary = key(f.record.view.request_id);
        f.corrupt(&format!(
            "DELETE FROM events WHERE kind='sourceControlOperation';
             DELETE FROM commands WHERE command_id='{id}';
             DELETE FROM projections WHERE projection_key='{primary}';
             DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{primary}';"
        ));
        if retained == "inventory" {
            f.corrupt(&format!(
                "DELETE FROM data_inventory_commits WHERE command_id='{id}'"
            ));
        } else {
            f.corrupt(&format!("DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id='{id}'"));
        }
        assert!(f.states().is_err(), "retained {retained} must block");
        assert!(
            f.reopening_refuses_original(),
            "reopening must not erase the retained {retained} blocker"
        );
    }
}

#[test]
fn event_only_survivor_and_missing_middle_revision_require_recovery() {
    let f = Fixture::new();
    f.original();
    f.omit_aggregate_owner();
    let id = command(f.record.view.request_id, 1);
    let primary = key(f.record.view.request_id);
    f.corrupt(&format!(
        "DELETE FROM commands WHERE command_id='{id}';
         DELETE FROM data_inventory_commits WHERE command_id='{id}';
         DELETE FROM data_inventory_records WHERE origin_command_id='{id}';
         DELETE FROM projections WHERE projection_key='{primary}';"
    ));
    assert!(f.states().is_err());

    let f = Fixture::new();
    f.original();
    f.terminal(false);
    f.corrupt(&format!(
        "DELETE FROM commands WHERE command_id='{}'",
        command(f.record.view.request_id, 2)
    ));
    assert!(f.states().is_err());
}

#[test]
fn repeated_status_reads_do_not_publish_or_reconstruct_an_owner() {
    let f = Fixture::new();
    f.original();
    f.terminal(false);
    let counts = f.counts();
    let first = f.states().unwrap();
    assert_eq!(f.states().unwrap(), first);
    assert_eq!(f.counts(), counts);
    let session = ExecutionAuthority::new(&f.store)
        .begin_core(
            "scm-census-restart",
            ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .revision,
        )
        .unwrap()
        .session;
    assert!(f.states().is_err());
    let gate = f.store.dispatch_guard().unwrap();
    let current = ExecutionAuthority::new(&f.store)
        .observe_reservations_with_dispatch(&gate, &session)
        .unwrap();
    assert_eq!(current.scm_reservations(), first);
    assert!(!current.incomplete_domains().is_empty());
}

#[test]
fn terminal_display_never_releases_a_held_execution_owner() {
    let f = Fixture::new();
    f.original();
    let mut record = f.record.clone();
    record.stage = Stage::Finished;
    record.view.phase = ScmOperationPhase::Failed;
    record.view.finished_at = Some("2026-10-08T00:00:01Z".into());
    advance(&mut record).unwrap();
    // This signed metadata has a terminal display but deliberately retains the
    // held execution lease. The census must not infer release from the display.
    f.persist(&record, f.record.owner.clone());
    assert!(f.states().is_err());
}

#[test]
fn original_observation_rejects_changed_same_guard_evidence_without_rebinding() {
    let f = Fixture::new();
    f.original();
    let gate = f.store.dispatch_guard().unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    let observation = authority
        .observe_reservations_with_dispatch(&gate, &f.session)
        .unwrap();
    assert!(observation.scm_has_unresolved_writers());
    f.corrupt(&format!(
        "DELETE FROM commands WHERE command_id='{}'",
        command(f.record.view.request_id, 1)
    ));
    assert!(observation.revalidate().is_err());
}

#[test]
fn changed_event_schema_is_not_reinterpreted_as_the_original_native_format() {
    let f = Fixture::new();
    f.original();
    assert_eq!(f.states().unwrap()[0].state, ScmReservationState::Held);
    // NewEvent always writes schema 1. This is a genuine retained-row corruption
    // case, not a forged authenticated future-format producer or MAC bypass.
    f.corrupt("PRAGMA ignore_check_constraints=ON; UPDATE events SET schema_version=2 WHERE kind='sourceControlOperation'; PRAGMA ignore_check_constraints=OFF;");
    assert!(f.states().is_err());
    assert!(f.reopening_refuses_original());
}

#[test]
fn malformed_retained_execution_digest_is_not_a_valid_scm_observation() {
    let f = Fixture::new();
    f.original();
    assert_eq!(f.states().unwrap()[0].state, ScmReservationState::Held);
    let mut projection = f.store.load_projection(execution::KEY).unwrap().unwrap();
    projection.value["digest"] = serde_json::json!("fixture-native-metadata");
    f.db()
        .execute(
            "UPDATE projections SET value_json=?1 WHERE projection_key=?2",
            rusqlite::params![projection.value.to_string(), execution::KEY],
        )
        .unwrap();
    assert!(f.states().is_err());
}
