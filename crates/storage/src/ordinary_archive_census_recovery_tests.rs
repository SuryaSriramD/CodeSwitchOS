use super::*;

fn reopen(store: &Store, p: &ArchiveSourceCensusProgress) -> Result<ArchiveSourceCensusRun> {
    let gate = store.dispatch_guard()?;
    store.reopen_archive_source_census(&gate, p.project_id, p.epoch, p.run_id)
}
fn advance(store: &Store, run: &mut ArchiveSourceCensusRun) -> Result<ArchiveSourceCensusStep> {
    let gate = store.dispatch_guard()?;
    store.step_archive_source_census(&gate, run)
}
fn verify_without_writes(f: &Fixture, store: &Store, run: &mut ArchiveSourceCensusRun) {
    let before = f.counts();
    for _ in 0..100 {
        if run.progress().phase != ArchiveSourceCensusPhase::Revalidating {
            assert_eq!(f.counts(), before);
            return;
        }
        let step = advance(store, run).unwrap();
        assert!(step.recovered);
        assert_eq!(f.counts(), before);
    }
    panic!("bounded cold source fixture did not finish");
}
#[test]
fn cold_original_intent_partial_page_and_complete_source_resume_without_replaying_saved_pages() {
    for saved_pages in [0, 1, 3] {
        let f = Fixture::new(70);
        let mut original = f.open();
        f.step(&mut original).unwrap();
        if saved_pages == 3 {
            f.finish(&mut original);
        } else {
            while original.progress().pages < saved_pages {
                f.step(&mut original).unwrap();
            }
        }
        let retained = original.progress().clone();
        let latest = original.record.clone().unwrap();
        let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        assert!(advance(&reopened, &mut original).is_err());
        let before = f.counts();
        let mut recovered = reopen(&reopened, &retained).unwrap();
        assert_eq!(
            recovered.progress().phase,
            ArchiveSourceCensusPhase::Revalidating
        );
        assert_eq!(recovered.progress().run_id, retained.run_id);
        assert_eq!(f.counts(), before);
        verify_without_writes(&f, &reopened, &mut recovered);
        assert_eq!(recovered.record.as_ref(), Some(&latest));
        assert!(recovered.pending.is_none());
        assert!(!recovered.attempted);
        assert_eq!(recovered.progress().revision, retained.revision);
        for _ in 0..40 {
            if recovered.progress().revision > retained.revision {
                break;
            }
            advance(&reopened, &mut recovered).unwrap();
        }
        assert_eq!(recovered.progress().revision, retained.revision + 1);
        assert_eq!(
            recovered.record.as_ref().unwrap().previous_command,
            Some(latest.command())
        );
        assert_ne!(
            recovered.record.as_ref().unwrap().command(),
            latest.command()
        );
        assert!(matches!(
            publication::activation(&reopened.lock().unwrap()),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
    }
}
// Startup can now reject damaged continuity before the census reader opens.
// Retain an independently opened connection from before deliberate corruption
// as well, so the inner recovery refusal remains exercised, not skipped.
fn damaged_open_never_publishes(f: &Fixture) {
    let before = f.counts();
    match Store::open(f.dir.path().join("state.db"), &KEY) {
        Ok(_) | Err(Error::IntegrityFailed) => {}
        Err(error) => panic!("unexpected damaged-store opening error: {error:?}"),
    }
    assert_eq!(f.counts(), before);
}
#[test]
fn cold_recovery_rechecks_earlier_original_private_page_and_actual_source_bytes() {
    for damage in 0..4 {
        let f = Fixture::new(70);
        let mut original = f.open();
        f.finish(&mut original);
        let p = original.progress().clone();
        let first = {
            let c = f.store.lock().unwrap();
            recovery::at_revision(
                &c,
                &KEY,
                &original.manifest.key(),
                2,
                &mut proof::Budget::new(),
            )
            .unwrap()
        };
        let command = first.command();
        let page = first.page.unwrap().key().unwrap();
        let selected = match damage {
            0 => command.clone(),
            1 => format!(
                "execution-continuity:footprint:v1:{}",
                hex::encode(Sha256::digest(command.as_bytes()))
            ),
            2 => page,
            _ => "census-source-original".into(),
        };
        let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        // Retain the original recovery owner before deliberately changing its
        // source. Both the constructor and later steps independently fence it.
        let mut retained = reopen(&reopened, &p).unwrap();
        match damage {
            0 | 1 => f.damage("DELETE FROM commands WHERE command_id=?1", &selected),
            2 => f.damage("DELETE FROM projections WHERE projection_key=?1", &selected),
            _ => f.damage(
                "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                &selected,
            ),
        }
        damaged_open_never_publishes(&f);
        let before = f.counts();
        let refuse = |recovered: &mut ArchiveSourceCensusRun| {
            let mut refused = false;
            for _ in 0..100 {
                if advance(&reopened, recovered).is_err() {
                    refused = true;
                    break;
                }
                assert_eq!(
                    recovered.progress().phase,
                    ArchiveSourceCensusPhase::Revalidating
                );
            }
            assert!(refused);
            assert_eq!(
                recovered.progress().phase,
                ArchiveSourceCensusPhase::Interrupted
            );
            assert!(advance(&reopened, recovered).is_err());
            assert_eq!(f.counts(), before);
        };
        refuse(&mut retained);
        // Source-boundary damage may be rejected before a new owner exists;
        // older page damage is still authenticated by the bounded replay.
        match reopen(&reopened, &p) {
            Ok(mut recovered) => refuse(&mut recovered),
            Err(Error::IntegrityFailed) => {}
            Err(error) => panic!("unexpected damaged census constructor error: {error:?}"),
        }
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn cold_recovery_rejects_new_connection_and_intervening_writes_without_new_publication() {
    for external in [false, true] {
        let f = Fixture::new(70);
        let mut original = f.open();
        f.finish(&mut original);
        let p = original.progress().clone();
        let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        let mut recovered = reopen(&reopened, &p).unwrap();
        advance(&reopened, &mut recovered).unwrap();
        if external {
            f.store
                .commit(
                    "other.cold.writer",
                    0,
                    "other-cold-writer",
                    &json!({"v":1}),
                    &[],
                )
                .unwrap();
        } else {
            reopened
                .commit(
                    "other.cold.writer",
                    0,
                    "other-cold-writer",
                    &json!({"v":1}),
                    &[],
                )
                .unwrap();
        }
        let before = f.counts();
        assert!(advance(&reopened, &mut recovered).is_err());
        assert_eq!(
            recovered.progress().phase,
            ArchiveSourceCensusPhase::Interrupted
        );
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn cold_scope_and_later_unrevalidated_ranges_never_restore_continuation() {
    let f = Fixture::new(1);
    let mut original = f.open();
    // Original v1 mutable cuts lack exact own-row snapshots and remain refused.
    let mut legacy = original.pending.take().unwrap().record;
    legacy.format = 1;
    original.pending = Some(Recipe::new(legacy).unwrap());
    f.finish(&mut original);
    let p = original.progress().clone();
    let before = f.counts();
    for wrong in [0, 1, 2] {
        let mut selected = p.clone();
        match wrong {
            0 => selected.project_id = Uuid::new_v4(),
            1 => selected.epoch = Uuid::new_v4(),
            _ => selected.run_id = Uuid::new_v4(),
        }
        assert!(reopen(&f.store, &selected).is_err());
    }
    assert_eq!(f.counts(), before);
    for _ in 0..40 {
        if original.record.as_ref().unwrap().surfaces.is_some() {
            break;
        }
        f.step(&mut original).unwrap();
    }
    assert!(original.record.as_ref().unwrap().surfaces.is_some());
    let before = f.counts();
    assert!(matches!(
        reopen(&f.store, original.progress()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    assert_eq!(f.counts(), before);
}

#[test]
fn cold_lost_page_ack_selects_the_exact_committed_original_and_never_reapplies_it() {
    let f = Fixture::new(70);
    let mut original = f.open();
    f.step(&mut original).unwrap();
    while !original
        .source
        .as_ref()
        .is_some_and(source::CachedSource::ready)
    {
        f.step(&mut original).unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_source_census_observed(&gate, &mut original, |boundary| {
            if boundary == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    drop(gate);
    let pending = original.pending.as_ref().unwrap().record.clone();
    let p = original.progress().clone();
    let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let mut recovered = reopen(&reopened, &p).unwrap();
    verify_without_writes(&f, &reopened, &mut recovered);
    assert_eq!(recovered.record.as_ref(), Some(&pending));
    assert_eq!(recovered.progress().pages, 1);
    assert_eq!(recovered.progress().revision, 2);
}

#[test]
fn cold_original_chain_intent_partial_and_complete_pages_are_regenerated_before_continuation() {
    for saved_pages in [0, 1, u64::MAX] {
        let f = Fixture::new(2);
        let mut original = f.open();
        f.finish(&mut original);
        f.step(&mut original).unwrap();
        while original.progress().original_pages < saved_pages
            && original.progress().phase != ArchiveSourceCensusPhase::OriginalChainCollected
        {
            f.step(&mut original).unwrap();
        }
        let saved = original.progress().clone();
        let record = original.record.clone().unwrap();
        assert!(record.surfaces.is_none());
        let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        let mut recovered = reopen(&reopened, &saved).unwrap();
        verify_without_writes(&f, &reopened, &mut recovered);
        assert_eq!(recovered.record.as_ref(), Some(&record));
        assert_eq!(recovered.progress(), &saved);
        let step = advance(&reopened, &mut recovered).unwrap();
        assert!(!step.recovered);
        assert_eq!(step.progress.run_id, saved.run_id);
        assert_eq!(step.progress.revision, saved.revision + 1);
        assert_eq!(
            recovered.record.as_ref().unwrap().previous_command,
            Some(record.command())
        );
        assert!(matches!(
            publication::activation(&reopened.lock().unwrap()),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
    }
}
#[test]
fn cold_original_range_refuses_a_missing_previously_visited_private_witness() {
    let f = Fixture::new(2);
    f.store
        .commit(
            "original.cold.range.subject",
            0,
            "original-cold-range-subject",
            &json!({"retained": true}),
            &[],
        )
        .unwrap();
    let mut original = f.open();
    f.finish(&mut original);
    for _ in 0..40 {
        if original.progress().phase == ArchiveSourceCensusPhase::OriginalChainCollected {
            break;
        }
        f.step(&mut original).unwrap();
    }
    assert_eq!(
        original.progress().phase,
        ArchiveSourceCensusPhase::OriginalChainCollected
    );
    let saved = original.progress().clone();
    let reopened = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    f.damage(
        "DELETE FROM commands WHERE command_id=?1",
        &format!(
            "execution-continuity:footprint:v1:{}",
            hex::encode(Sha256::digest(b"original-cold-range-subject"))
        ),
    );
    damaged_open_never_publishes(&f);
    let mut recovered = reopen(&reopened, &saved).unwrap();
    let before = f.counts();
    let mut refused = false;
    for _ in 0..100 {
        if advance(&reopened, &mut recovered).is_err() {
            refused = true;
            break;
        }
        assert_eq!(
            recovered.progress().phase,
            ArchiveSourceCensusPhase::Revalidating
        );
    }
    assert!(refused);
    assert_eq!(
        recovered.progress().phase,
        ArchiveSourceCensusPhase::Interrupted
    );
    assert!(advance(&reopened, &mut recovered).is_err());
    assert_eq!(f.counts(), before);
}

fn native_core_fixture(
    store: &Store,
    command: &str,
    instance: Uuid,
    generation: u64,
    revision: u64,
) {
    let owner = application();
    let value = json!({"snapshot":{"revision":revision+1,"coreInstance":instance,"coreGeneration":generation},
        "digest":hex::encode(Sha256::digest(serde_json::to_vec(&("beginCore",command,revision)).unwrap()))});
    store
        .commit_with_inventory(
            "execution.authority.v1",
            revision,
            command,
            &value,
            &[NewEvent::new(
                "application:execution",
                "executionAuthorityChanged",
                json!({"type":"coreStarted","coreGeneration":generation,"coreInstance":instance}),
            )],
            &[],
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner.clone(),
                events: vec![owner],
                companions: Default::default(),
            },
        )
        .unwrap();
}
fn reopen_core(
    store: &Store,
    p: &ArchiveSourceCensusProgress,
    core: Uuid,
    generation: u64,
) -> Result<ArchiveSourceCensusRun> {
    let gate = store.dispatch_guard()?;
    store.reopen_archive_source_census_for_core(
        &gate,
        p.project_id,
        p.epoch,
        p.run_id,
        core,
        generation,
    )
}
#[test]
fn v2_current_core_checkpoint_is_native_guarded_original_and_cold_recoverable() {
    let f = Fixture::new(2);
    let mut original = f.open();
    f.finish(&mut original);
    let saved = original.progress().clone();
    assert_eq!(original.record.as_ref().unwrap().format, 2);
    let instance = Uuid::new_v4();
    native_core_fixture(&f.store, "census-cold-real-core", instance, 1, 0);
    let store = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    assert!(reopen(&store, &saved).is_err());
    let mut recovered = reopen_core(&store, &saved, instance, 1).unwrap();
    verify_without_writes(&f, &store, &mut recovered);
    assert_eq!(recovered.progress(), &saved);
    let pending = recovered.pending.as_ref().unwrap().record.clone();
    assert!(pending.resume.is_some());
    assert_eq!(
        pending.previous_command,
        Some(original.record.as_ref().unwrap().command())
    );
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .step_source_census_observed(&gate, &mut recovered, |boundary| {
            if boundary == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    drop(gate);
    let before = f.counts();
    assert!(advance(&store, &mut recovered).unwrap().recovered);
    assert_eq!(f.counts(), before);
    assert_eq!(recovered.record.as_ref(), Some(&pending));
    let nextstore = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let mut again = reopen_core(&nextstore, recovered.progress(), instance, 1).unwrap();
    verify_without_writes(&f, &nextstore, &mut again);
    assert_eq!(again.record.as_ref(), Some(&pending));
    assert!(again.pending.is_none());
    advance(&nextstore, &mut again).unwrap();
    assert!(again.record.as_ref().unwrap().resume.is_none());
    assert!(matches!(
        publication::activation(&nextstore.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn v2_restart_refuses_wrong_core_unrelated_successor_and_missing_private_startup() {
    for damage in 0..5 {
        let f = Fixture::new(1);
        let mut original = f.open();
        f.finish(&mut original);
        let saved = original.progress().clone();
        let instance = Uuid::new_v4();
        if damage == 2 {
            f.store
                .commit(
                    "unrelated.before.core",
                    0,
                    "unrelated-before-core",
                    &json!({"v":1}),
                    &[],
                )
                .unwrap();
        }
        native_core_fixture(&f.store, "census-cold-real-core", instance, 1, 0);
        if damage == 3 {
            f.store
                .commit(
                    "unrelated.after.core",
                    0,
                    "unrelated-after-core",
                    &json!({"v":1}),
                    &[],
                )
                .unwrap();
        }
        // Wrong-Core and unrelated-write cases must still open successfully.
        let store = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        if damage == 4 {
            f.damage(
                "DELETE FROM commands WHERE command_id=?1",
                &format!(
                    "execution-continuity:footprint:v1:{}",
                    hex::encode(Sha256::digest(b"census-cold-real-core"))
                ),
            );
        }
        if damage == 4 {
            damaged_open_never_publishes(&f);
        }
        let before = f.counts();
        let selected = if damage == 0 {
            Uuid::new_v4()
        } else {
            instance
        };
        let generation = if damage == 1 { 2 } else { 1 };
        assert!(reopen_core(&store, &saved, selected, generation).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn legacy_v1_recipe_bytes_stay_original_and_mutable_recovery_stays_unavailable() {
    let f = Fixture::new(1);
    let mut original = f.open();
    let mut old = original.pending.take().unwrap().record;
    old.format = 1;
    assert!(!serde_json::to_value(&old)
        .unwrap()
        .as_object()
        .unwrap()
        .contains_key("resume"));
    original.pending = Some(Recipe::new(old).unwrap());
    f.finish(&mut original);
    let store = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let mut recovered = reopen(&store, original.progress()).unwrap();
    verify_without_writes(&f, &store, &mut recovered);
    assert_eq!(recovered.record, original.record);
    for _ in 0..40 {
        if recovered.record.as_ref().unwrap().surfaces.is_some() {
            break;
        }
        advance(&store, &mut recovered).unwrap();
    }
    assert!(recovered.record.as_ref().unwrap().surfaces.is_some());
    assert!(matches!(
        reopen(&store, recovered.progress()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}

fn partial_surfaces(f: &Fixture) -> ArchiveSourceCensusRun {
    let mut run = f.open();
    let head = hex::encode(Sha256::digest(b"execution.continuity.head.v1"));
    for _ in 0..60 {
        if let Some(record) = &run.record {
            let value = serde_json::to_value(record).unwrap();
            let page = &value["surfacePage"];
            let is_head =
                |fact: &Value| fact["surface"] == "inventory" && fact["locatorDigest"] == head;
            if is_head(&page["fact"])
                || page["following"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|item| is_head(&item["fact"])))
            {
                assert!(run.progress().deferred_inventory_rows > 0);
                return run;
            }
        }
        f.step(&mut run).unwrap();
    }
    panic!("bounded command surface fixture did not produce a page");
}
fn verify_surface_without_writes(f: &Fixture, store: &Store, run: &mut ArchiveSourceCensusRun) {
    let before = f.counts();
    for _ in 0..512 {
        if run.progress().phase != ArchiveSourceCensusPhase::Revalidating {
            assert_eq!(f.counts(), before);
            return;
        }
        assert!(advance(store, run).unwrap().recovered);
        assert_eq!(f.counts(), before);
    }
    panic!("bounded mutable census fixture did not finish");
}
#[test]
fn v2_mutable_inventory_pages_and_exact_post_cut_controls_survive_native_restart() {
    let f = Fixture::new(1);
    let original = partial_surfaces(&f);
    let saved = original.progress().clone();
    let instance = Uuid::new_v4();
    native_core_fixture(&f.store, "mutable-census-core", instance, 1, 0);
    let store = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let mut recovered = reopen_core(&store, &saved, instance, 1).unwrap();
    verify_surface_without_writes(&f, &store, &mut recovered);
    assert_eq!(recovered.progress(), &saved);
    assert!(recovered.pending.as_ref().unwrap().record.resume.is_some());
    advance(&store, &mut recovered).unwrap();
    assert_eq!(
        recovered.progress().command_surface_rows,
        saved.command_surface_rows
    );
    advance(&store, &mut recovered).unwrap();
    assert!(recovered.progress().command_surface_rows > saved.command_surface_rows);
    let nextstore = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
    let mut twice = reopen_core(&nextstore, recovered.progress(), instance, 1).unwrap();
    verify_surface_without_writes(&f, &nextstore, &mut twice);
    assert_eq!(twice.record, recovered.record);
    assert!(matches!(
        publication::activation(&nextstore.lock().unwrap()),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
}
#[test]
fn v2_mutable_recovery_never_adopts_an_unprotected_post_cut_survivor_or_old_row_relocation() {
    for damage in 0..3 {
        let f = Fixture::new(1);
        let original = partial_surfaces(&f);
        let saved = original.progress().clone();
        let store = Store::open(f.dir.path().join("state.db"), &KEY).unwrap();
        match damage {
            0=>f.damage("INSERT INTO projections(projection_key,revision,value_json) VALUES(?1,1,'{}')","ordinary.archive.v1.census-page.forged"),
            1=>f.damage("UPDATE data_inventory_records SET rowid=(SELECT MAX(rowid)+1 FROM data_inventory_records) WHERE record_kind='command' AND record_id=?1",&format!("execution-continuity:footprint:v1:{}",hex::encode(Sha256::digest(b"census-source-original")))),
            _=>f.damage("DELETE FROM commands WHERE command_id=?1",&format!("execution-continuity:footprint:v1:{}",hex::encode(Sha256::digest(original.record.as_ref().unwrap().command().as_bytes())))),
        }
        damaged_open_never_publishes(&f);
        let before = f.counts();
        let opened = reopen(&store, &saved);
        if let Ok(mut recovered) = opened {
            let mut refused = false;
            for _ in 0..512 {
                if advance(&store, &mut recovered).is_err() {
                    refused = true;
                    break;
                }
                assert_eq!(
                    recovered.progress().phase,
                    ArchiveSourceCensusPhase::Revalidating
                );
            }
            assert!(refused);
            assert_eq!(
                recovered.progress().phase,
                ArchiveSourceCensusPhase::Interrupted
            );
            assert!(advance(&store, &mut recovered).is_err());
        }
        assert_eq!(f.counts(), before);
    }
}
