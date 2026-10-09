use super::*;
use serde_json::json;
const APP_KEY: [u8; 32] = [226; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    requests: Vec<Uuid>,
    project: Uuid,
}
impl Fixture {
    fn new(count: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("identity.db"), &APP_KEY).unwrap();
        let requests = (0..count).map(|_| Uuid::new_v4()).collect::<Vec<_>>();
        let project = Uuid::new_v4();
        store.commit(SourceNamespace::Journal.key(),0,"source-original",&json!({"conversations":[{"id":Uuid::new_v4(),"projectId":project,"turns":requests.iter().map(|request|json!({"id":Uuid::new_v4(),"commandId":request,"prompt":"original"})).collect::<Vec<_>>()}]}),&[]).unwrap();
        {
            let gate = store.dispatch_guard().unwrap();
            store
                .begin_archive_migration(&gate, &"c".repeat(64), 0)
                .unwrap();
        }
        Self {
            dir,
            store,
            requests,
            project,
        }
    }
    fn open(&self) -> ArchiveIdentityMigrationRun {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .open_archive_identity_migration_run(&gate)
            .unwrap()
    }
    fn step(&self, run: &mut ArchiveIdentityMigrationRun) -> Result<ArchiveIdentityRunStep> {
        let gate = self.store.dispatch_guard()?;
        self.store.step_archive_identity_migration_run(&gate, run)
    }
    fn damage(&self, sql: &str, value: &str) {
        let c = Connection::open(self.dir.path().join("identity.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(APP_KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        if sql.starts_with("UPDATE events SET schema_version") {
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
        }
        assert_eq!(c.execute(sql, [value]).unwrap(), 1);
    }
    fn changes(&self) -> u64 {
        self.store.lock().unwrap().total_changes()
    }
}
#[test]
fn actual_cached_run_keeps_one_source_index_and_only_historical_occupied_identities() {
    let f = Fixture::new(3);
    let prior_builds = source_owner::index_builds();
    let mut run = f.open();
    assert_eq!(source_owner::index_builds(), prior_builds + 1);
    for count in 1..=3 {
        let step = f.step(&mut run).unwrap();
        assert_eq!(step.progress.visited_identities, count);
        assert!(!step.recovered);
        // Observe the real index builder, not the address of the run's field:
        // every page must reuse the original bounded parsed source.
        assert_eq!(source_owner::index_builds(), prior_builds + 1);
    }
    assert_eq!(
        run.phase(),
        ArchiveIdentityRunPhase::CompleteIdentityCoverage
    );
    let before = f.changes();
    assert_eq!(
        f.step(&mut run).unwrap().phase,
        ArchiveIdentityRunPhase::CompleteIdentityCoverage
    );
    assert_eq!(f.changes(), before);
    let c = f.store.lock().unwrap();
    for request in f.requests {
        let record = metadata_in(&c, &APP_KEY, f.project, request)
            .unwrap()
            .unwrap();
        assert!(matches!(
            record.provenance,
            RequestProvenance::FrozenJournal { .. }
        ));
        assert!(record.publication_digest.is_none());
    }
    assert!(matches!(
        publication::activation(&c),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn lost_ack_recovers_original_before_private_source_loss_and_interrupts_the_remaining_pass() {
    let f = Fixture::new(2);
    let mut run = f.open();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_identity_run_observed(&gate, &mut run, |boundary| {
            if boundary == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    let original = run.pending.as_ref().unwrap().checkpoint.command.clone();
    drop(gate);
    f.damage(
        "DELETE FROM commands WHERE command_id=?1",
        "source-original",
    );
    let before = f.changes();
    let result = f.step(&mut run).unwrap();
    assert!(result.recovered);
    assert_eq!(result.progress.visited_identities, 1);
    assert_eq!(result.phase, ArchiveIdentityRunPhase::Interrupted);
    assert!(f.step(&mut run).is_err());
    assert_eq!(f.changes(), before);
    let c = f.store.lock().unwrap();
    assert!(
        inventory::authenticated_command_projection_in(&c, KEY, &original)
            .unwrap()
            .is_some()
    );
    assert!(metadata_in(&c, &APP_KEY, f.project, f.requests[1])
        .unwrap()
        .is_none());
}
#[test]
fn original_step_receipt_recovers_after_lost_reply_then_can_advance_only_known_own_stamp() {
    let f = Fixture::new(2);
    let mut run = f.open();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_identity_run_observed(&gate, &mut run, |boundary| {
            if boundary == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    drop(gate);
    let before = f.changes();
    assert!(f.step(&mut run).unwrap().recovered);
    assert_eq!(f.changes(), before);
    let result = f.step(&mut run).unwrap();
    assert!(!result.recovered);
    assert!(result.progress.identity_scan_complete);
}
#[test]
fn failed_or_unwound_original_never_reconstructs_a_replacement_publication() {
    for panic in [false, true] {
        let f = Fixture::new(2);
        let mut run = f.open();
        let gate = f.store.dispatch_guard().unwrap();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            f.store
                .step_identity_run_observed(&gate, &mut run, |boundary| {
                    if boundary == observation::CommitBoundary::ProjectionStaged {
                        if panic {
                            panic!("lost original write");
                        }
                        return Err(Error::InvalidInput);
                    }
                    Ok(())
                })
        }));
        assert!(outcome.is_err() || outcome.unwrap().is_err());
        assert_eq!(run.phase(), ArchiveIdentityRunPhase::Interrupted);
        let command = run.pending.as_ref().unwrap().checkpoint.command.clone();
        drop(gate);
        assert!(f.step(&mut run).is_err());
        assert_eq!(run.pending.as_ref().unwrap().checkpoint.command, command);
        // The panic poisons this exact Store; refusing it is still the original
        // uncertainty contract, not permission to construct another owner.
        if !panic {
            let c = f.store.lock().unwrap();
            assert_eq!(
                c.query_row(
                    "SELECT count(*) FROM commands WHERE command_id=?1",
                    [command],
                    |r| r.get::<_, u64>(0)
                )
                .unwrap(),
                0
            );
        }
    }
}
#[test]
fn unrelated_same_store_or_external_writes_interrupt_without_claiming_an_identity() {
    for external in [false, true] {
        let f = Fixture::new(2);
        let mut run = f.open();
        if external {
            let other = Store::open(f.dir.path().join("identity.db"), &APP_KEY).unwrap();
            other
                .commit("unrelated", 0, "unrelated", &json!({"value":1}), &[])
                .unwrap();
        } else {
            f.store
                .commit("unrelated", 0, "unrelated", &json!({"value":1}), &[])
                .unwrap();
        }
        let before = f.changes();
        assert!(f.step(&mut run).is_err());
        assert_eq!(run.phase(), ArchiveIdentityRunPhase::Interrupted);
        assert_eq!(f.changes(), before);
        assert!(run.pending.is_none());
    }
}
#[test]
fn cold_resume_authenticates_checkpoint_original_and_never_replays_finished_uuid() {
    let f = Fixture::new(2);
    let mut run = f.open();
    f.step(&mut run).unwrap();
    let epoch = run.epoch();
    let manifest = run.manifest_digest().to_owned();
    drop(run);
    let reopened = Store::open(f.dir.path().join("identity.db"), &APP_KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let mut resumed = reopened.open_archive_identity_migration_run(&gate).unwrap();
    assert_eq!(resumed.epoch(), epoch);
    assert_eq!(resumed.manifest_digest(), manifest);
    assert_eq!(resumed.progress().visited_identities, 1);
    assert!(
        reopened
            .step_archive_identity_migration_run(&gate, &mut resumed)
            .unwrap()
            .progress
            .identity_scan_complete
    );
    let c = reopened.lock().unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM projections WHERE projection_key LIKE 'ordinary.archive.v1.request.%'",[],|r|r.get::<_,u64>(0)).unwrap(),2);
}
#[test]
fn damaged_original_checkpoint_or_q_is_not_resume_authority() {
    for damage in ["original", "q", "footprint", "schema"] {
        let f = Fixture::new(2);
        let mut run = f.open();
        f.step(&mut run).unwrap();
        drop(run);
        let command = f
            .store
            .lock()
            .unwrap()
            .query_row(
                "SELECT command_id FROM commands WHERE projection_key=?1",
                [KEY],
                |r| r.get::<_, String>(0),
            )
            .unwrap();
        match damage {
            "q" => f.damage(
                "DELETE FROM commands WHERE command_id=?1",
                &format!(
                    "execution-continuity:receipt:v1:{}",
                    hex::encode(Sha256::digest(command.as_bytes()))
                ),
            ),
            "footprint" => f.damage(
                "DELETE FROM projections WHERE projection_key=?1",
                &format!(
                    "execution.continuity.footprint.v1.{}",
                    hex::encode(Sha256::digest(command.as_bytes()))
                ),
            ),
            "schema" => {
                let root: String = f
                    .store
                    .lock()
                    .unwrap()
                    .query_row(
                        "SELECT command_id FROM request_claim_roots ORDER BY revision DESC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                f.damage("UPDATE events SET schema_version=2 WHERE sequence=(SELECT event_sequence FROM request_claim_roots WHERE command_id=?1)",&root);
            }
            _ => f.damage("DELETE FROM commands WHERE command_id=?1", &command),
        }
        let gate = f.store.dispatch_guard().unwrap();
        let before = f.changes();
        assert!(f.store.open_archive_identity_migration_run(&gate).is_err());
        assert_eq!(f.changes(), before);
    }
}
#[test]
fn foreign_store_instance_cannot_step_a_native_original() {
    let f = Fixture::new(1);
    let mut run = f.open();
    let other = Store::open(f.dir.path().join("identity.db"), &APP_KEY).unwrap();
    let gate = other.dispatch_guard().unwrap();
    let before = other.lock().unwrap().total_changes();
    assert!(matches!(
        other.step_archive_identity_migration_run(&gate, &mut run),
        Err(Error::InvalidInput)
    ));
    assert_eq!(other.lock().unwrap().total_changes(), before);
}
