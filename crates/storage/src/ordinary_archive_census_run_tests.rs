use super::*;
use serde_json::json;
const KEY: [u8; 32] = [238; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new(conversations: usize) -> Self {
        Self::with_outbox(conversations, false)
    }
    fn with_outbox(conversations: usize, outbox: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("state.db"), &KEY).unwrap();
        let project = Uuid::new_v4();
        store.commit(SourceNamespace::Journal.key(),0,"census-source-original",&json!({"conversations":(0..conversations).map(|_|json!({"id":Uuid::new_v4(),"projectId":project,"title":"Original","updatedAt":1,"turns":[]})).collect::<Vec<_>>()}),&[]).unwrap();
        if outbox {
            let owner = application();
            store.commit_with_inventory(
                SourceNamespace::OutboxStages.key(), 0, "census-outbox-original",
                &json!({"format":1,"identity":{"projectId":project,"conversationId":Uuid::new_v4(),"turnId":Uuid::new_v4(),"originatingRequestId":Uuid::new_v4()}}),
                &[], &[], &[], &CommitInventory { primary:owner.clone(), command:owner, companions:Default::default(), events:vec![] },
            ).unwrap();
        }
        {
            let gate = store.dispatch_guard().unwrap();
            store
                .begin_archive_migration(&gate, &"a".repeat(64), 0)
                .unwrap();
        }
        let mut identities = {
            let gate = store.dispatch_guard().unwrap();
            store.open_archive_identity_migration_run(&gate).unwrap()
        };
        while identities.phase() != ArchiveIdentityRunPhase::CompleteIdentityCoverage {
            let gate = store.dispatch_guard().unwrap();
            store
                .step_archive_identity_migration_run(&gate, &mut identities)
                .unwrap();
        }
        let blobs = BlobStore::open(dir.path().join("blobs"), &KEY).unwrap();
        Self {
            dir,
            store,
            blobs,
            project,
        }
    }
    fn open(&self) -> ArchiveSourceCensusRun {
        let gate = self.store.dispatch_guard().unwrap();
        self.store
            .open_archive_source_census(&gate, self.project)
            .unwrap()
    }
    fn step(&self, run: &mut ArchiveSourceCensusRun) -> Result<ArchiveSourceCensusStep> {
        let gate = self.store.dispatch_guard()?;
        self.store.step_archive_source_census(&gate, run)
    }
    fn counts(&self) -> (u64, u64, u64) {
        self.store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
    }
    fn damage(&self, sql: &str, parameter: &str) {
        let c = Connection::open(self.dir.path().join("state.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(c.execute(sql, [parameter]).unwrap(), 1);
    }
    fn finish(&self, run: &mut ArchiveSourceCensusRun) {
        for _ in 0..40 {
            if run.progress().phase == ArchiveSourceCensusPhase::SourceFactsCollected {
                return;
            }
            self.step(run).unwrap();
        }
        panic!("bounded fixture failed to finish source facts");
    }
}
#[test]
fn durable_intent_precedes_source_loading_and_actual_pages_remain_global_blockers() {
    let f = Fixture::new(70);
    let mut run = f.open();
    let before = f.counts();
    assert!(run.source.is_none());
    assert_eq!(run.progress().revision, 0);
    f.step(&mut run).unwrap();
    assert!(run.source.is_none());
    assert_eq!(run.progress().revision, 1);
    assert!(f.counts().0 > before.0);
    let source_before = source::index_builds();
    f.finish(&mut run);
    assert_eq!(run.progress().pages, 3);
    assert_eq!(run.progress().facts, 140);
    assert_eq!(run.progress().sources, 1);
    assert_eq!(source::index_builds(), source_before + 1);
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let observed = f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .unwrap();
    assert!(
        !observed.blockers().is_empty(),
        "staged controls cannot disappear from old accounting"
    );
    assert!(matches!(
        publication::activation(&f.store.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    assert_eq!(f.counts(), before);
}
#[test]
fn lost_intent_ack_recovers_before_private_source_loss_without_replacement() {
    let f = Fixture::new(1);
    let mut run = f.open();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_source_census_observed(&gate, &mut run, |event| {
            if event == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    let command = run.pending.as_ref().unwrap().command.clone();
    drop(gate);
    f.damage(
        "DELETE FROM commands WHERE command_id=?1",
        "census-source-original",
    );
    let before = f.counts();
    let result = f.step(&mut run).unwrap();
    assert!(result.recovered);
    assert_eq!(result.progress.revision, 1);
    assert_eq!(result.progress.phase, ArchiveSourceCensusPhase::Interrupted);
    assert!(f.step(&mut run).is_err());
    assert_eq!(f.counts(), before);
    assert_eq!(run.record.as_ref().unwrap().command(), command);
}
#[test]
fn lost_page_ack_recovers_exact_companion_and_does_not_advance_a_second_page() {
    let f = Fixture::new(70);
    let mut run = f.open();
    f.step(&mut run).unwrap();
    while !run.source.as_ref().is_some_and(source::CachedSource::ready) {
        f.step(&mut run).unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_source_census_observed(&gate, &mut run, |event| {
            if event == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    let command = run.pending.as_ref().unwrap().command.clone();
    drop(gate);
    let before = f.counts();
    let result = f.step(&mut run).unwrap();
    assert!(result.recovered);
    assert_eq!(result.progress.pages, 1);
    assert_eq!(f.counts(), before);
    assert_eq!(run.record.as_ref().unwrap().command(), command);
    f.finish(&mut run);
    assert_eq!(run.progress().pages, 3);
}
#[test]
fn missing_original_or_q_never_reapplies_the_attempted_run_intent() {
    for q in [false, true] {
        let f = Fixture::new(1);
        let mut run = f.open();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_source_census_observed(&gate, &mut run, |event| {
                if event == observation::CommitBoundary::Committed {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let command = run.pending.as_ref().unwrap().command.clone();
        drop(gate);
        let deleted = if q {
            format!(
                "execution-continuity:receipt:v1:{}",
                hex::encode(Sha256::digest(command.as_bytes()))
            )
        } else {
            command.clone()
        };
        f.damage("DELETE FROM commands WHERE command_id=?1", &deleted);
        let before = f.counts();
        assert!(f.step(&mut run).is_err());
        assert_eq!(run.pending.as_ref().unwrap().command, command);
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn failed_first_write_keeps_one_original_recipe_and_cannot_replay_from_absence() {
    let f = Fixture::new(1);
    let mut run = f.open();
    let command = run.pending.as_ref().unwrap().command.clone();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_source_census_observed(&gate, &mut run, |event| {
            if event == observation::CommitBoundary::ProjectionStaged {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    drop(gate);
    let before = f.counts();
    assert!(f.step(&mut run).is_err());
    assert_eq!(run.pending.as_ref().unwrap().command, command);
    assert_eq!(f.counts(), before);
}
#[test]
fn cold_inspection_is_revalidating_only_and_requires_original_intent_plus_latest_page() {
    let f = Fixture::new(2);
    let mut run = f.open();
    f.finish(&mut run);
    let p = run.progress().clone();
    let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let before = f.counts();
    let observed = reopened
        .inspect_archive_source_census(&gate, f.project, p.epoch, p.run_id)
        .unwrap();
    assert_eq!(observed.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(observed.pages, p.pages);
    assert_eq!(f.counts(), before);
    drop(gate);
    let first = {
        let c = f.store.lock().unwrap();
        first_command(&c, &run.manifest.key(), &mut proof::Budget::new()).unwrap()
    };
    f.damage("DELETE FROM commands WHERE command_id=?1", &first);
    let gate = reopened.dispatch_guard().unwrap();
    assert!(reopened
        .inspect_archive_source_census(&gate, f.project, p.epoch, p.run_id)
        .is_err());
    assert_eq!(f.counts().1, before.1);
}
#[test]
fn same_connection_or_external_source_drift_interrupts_without_new_control_write() {
    for external in [false, true] {
        let f = Fixture::new(1);
        let mut run = f.open();
        f.step(&mut run).unwrap();
        if external {
            f.damage(
                "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                "census-source-original",
            );
        } else {
            f.store
                .commit(
                    "different.owner",
                    0,
                    "different-owner",
                    &json!({"value":1}),
                    &[],
                )
                .unwrap();
        }
        let before = f.counts();
        assert!(f.step(&mut run).is_err());
        assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn repeated_real_source_slice_spends_aggregate_before_second_allocation() {
    let f = Fixture::new(1);
    let mut run = f.open();
    f.step(&mut run).unwrap();
    f.step(&mut run).unwrap();
    let cached = run.source.as_ref().unwrap();
    let mut budget = proof::Budget::new();
    let source_bytes = cached.receipt.serialized_bytes as usize;
    budget.add(32 * 1024 * 1024 - source_bytes).unwrap();
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    assert_eq!(
        cached.test_part(&c, &mut budget).unwrap().len(),
        source_bytes
    );
    assert!(matches!(
        cached.test_part(&c, &mut budget),
        Err(Error::InvalidInput)
    ));
    assert_eq!(c.total_changes(), before);
}

#[test]
fn original_boundary_requires_protected_footprint_and_exact_event_schema() {
    for schema in [false, true] {
        let f = Fixture::new(1);
        let frozen = {
            let c = f.store.lock().unwrap();
            inventory::authenticated_latest_projection_in(&c, STATE_KEY)
                .unwrap()
                .unwrap()
        };
        if schema {
            let c = Connection::open(f.dir.path().join("state.db")).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
                .unwrap();
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE events SET schema_version=2 WHERE sequence=?1",
                    [frozen.result.first_sequence.unwrap()]
                )
                .unwrap(),
                1
            );
        } else {
            let command = format!(
                "execution-continuity:footprint:v1:{}",
                hex::encode(Sha256::digest(frozen.command_id.as_bytes()))
            );
            f.damage("DELETE FROM commands WHERE command_id=?1", &command);
        }
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .open_archive_source_census(&gate, f.project)
            .is_err());
        assert_eq!(f.counts(), before);
        assert!(matches!(
            publication::activation(&f.store.lock().unwrap()),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
    }
}

#[test]
fn repeated_actual_root_read_and_orphan_head_are_charged_before_allocation() {
    let f = Fixture::new(1);
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    let mut measured = proof::Budget::new();
    let original = proof::root_state(&c, &KEY, &mut measured).unwrap();
    assert!(original.is_some());
    let mut exact = proof::Budget::new();
    exact.add(32 * 1024 * 1024 - measured.spent()).unwrap();
    assert_eq!(proof::root_state(&c, &KEY, &mut exact).unwrap(), original);
    assert!(matches!(
        proof::root_state(&c, &KEY, &mut exact),
        Err(Error::InvalidInput)
    ));
    assert_eq!(c.total_changes(), before);
    drop(c);

    let name = format!(
        "ordinary.archive.v1.census-run.{}.{}",
        Uuid::new_v4(),
        Uuid::new_v4()
    );
    let raw = Connection::open(f.dir.path().join("state.db")).unwrap();
    raw.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    assert_eq!(
        raw.execute(
            "INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,?2)",
            params![name, serde_json::to_string(&"x".repeat(800_000)).unwrap()]
        )
        .unwrap(),
        1
    );
    drop(raw);
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    let mut limited = proof::Budget::new();
    limited.add(32 * 1024 * 1024 - 512).unwrap();
    assert!(matches!(
        proof::head(&c, &KEY, &name, &mut limited),
        Err(Error::InvalidInput)
    ));
    assert!(matches!(
        proof::head(&c, &KEY, &name, &mut proof::Budget::new()),
        Err(Error::IntegrityFailed)
    ));
    assert_eq!(c.total_changes(), before);
}

#[test]
fn outbox_fact_requires_retained_original_inventory_not_only_source_observation() {
    let f = Fixture::with_outbox(1, true);
    let mut run = f.open();
    f.finish(&mut run);
    assert_eq!(run.progress().sources, 2);
    assert_eq!(run.progress().facts, 3);
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    let original = proof::source(
        &c,
        &KEY,
        &run.manifest,
        SourceNamespace::OutboxStages,
        1,
        &mut proof::Budget::new(),
    )
    .unwrap();
    assert_eq!(original.command_id, "census-outbox-original");
    assert_eq!(c.total_changes(), before);
    drop(c);
    f.damage(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        "census-outbox-original",
    );
    let c = f.store.lock().unwrap();
    let before = c.total_changes();
    assert!(proof::source(
        &c,
        &KEY,
        &run.manifest,
        SourceNamespace::OutboxStages,
        1,
        &mut proof::Budget::new()
    )
    .is_err());
    // The independent protected source observation still exists; it cannot
    // stand in for the now-missing original inventory binding.
    assert!(observations::read(
        &c,
        &KEY,
        &run.manifest.freeze,
        SourceNamespace::OutboxStages,
        1
    )
    .unwrap()
    .is_some());
    assert_eq!(c.total_changes(), before);
}

#[test]
fn root_original_q_cannot_be_replaced_by_the_completed_identity_checkpoint() {
    let f = Fixture::with_outbox(1, true);
    let root = {
        let c = f.store.lock().unwrap();
        let (_, _, command) = request_claims::historical_root_state(&c, &KEY)
            .unwrap()
            .unwrap();
        let checkpoint = inventory::authenticated_latest_projection_in(&c, identities::KEY)
            .unwrap()
            .unwrap();
        assert_ne!(command, checkpoint.command_id);
        command
    };
    let receipt = format!(
        "execution-continuity:receipt:v1:{}",
        hex::encode(Sha256::digest(root.as_bytes()))
    );
    f.damage("DELETE FROM commands WHERE command_id=?1", &receipt);
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .open_archive_source_census(&gate, f.project)
        .is_err());
    assert_eq!(f.counts(), before);
    let c = f.store.lock().unwrap();
    assert!(
        identities::read_checkpoint(
            &c,
            &KEY,
            &source_owner::guarded_metadata_freeze(&c, &KEY).unwrap()
        )
        .unwrap()
        .1
        .identity_scan_complete
    );
}

#[path = "ordinary_archive_census_originals_tests.rs"]
mod originals_tests;

#[path = "ordinary_archive_census_surfaces_tests.rs"]
mod surfaces_tests;

#[path = "ordinary_archive_census_event_relations_tests.rs"]
mod event_relation_tests;

#[path = "ordinary_archive_census_search_tests.rs"]
mod search_tests;

#[path = "ordinary_archive_census_projection_resources_tests.rs"]
mod projection_resource_tests;

#[path = "ordinary_archive_census_controls_tests.rs"]
mod control_tests;

#[path = "ordinary_archive_census_adapters_tests.rs"]
mod adapter_tests;

#[path = "ordinary_archive_census_requests_tests.rs"]
mod request_relation_tests;

#[path = "ordinary_archive_census_recovery_tests.rs"]
mod recovery_tests;

#[path = "ordinary_archive_census_files_tests.rs"]
mod file_tests;
