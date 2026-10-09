use super::*;
use commit_engine::execution_receipts::census_range;

fn finish_originals(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..256 {
        if run.progress().phase == ArchiveSourceCensusPhase::OriginalChainCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("original-chain fixture did not finish bounded pages");
}
fn read_cut(f: &Fixture) -> census_range::RangeCut {
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    census_range::capture(&c, &KEY, &mut |n| b.add(n)).unwrap()
}

#[test]
fn actual_driver_publishes_stage_intent_then_multiple_exact_original_pages() {
    let f = Fixture::new(1);
    for i in 0..70 {
        f.store
            .commit(
                &format!("original-chain-fixture.{i}"),
                0,
                &format!("original-chain-{i}"),
                &json!({"ordinal":i}),
                &[],
            )
            .unwrap();
    }
    let mut run = f.open();
    f.finish(&mut run);
    let source_command = run.record.as_ref().unwrap().command();
    let prior_source_count = run.progress().facts;
    assert_eq!(run.progress().originals, 0);
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingOriginals
    );
    assert!(run.record.as_ref().unwrap().original_page.is_none());
    assert_eq!(
        run.record.as_ref().unwrap().previous_command.as_deref(),
        Some(source_command.as_str())
    );
    let through = run
        .record
        .as_ref()
        .unwrap()
        .originals
        .as_ref()
        .unwrap()
        .terminal_sequence();
    assert!(through > 64);
    let original_run = run.progress().run_id;
    finish_originals(&f, &mut run);
    assert_eq!(run.progress().run_id, original_run);
    assert_eq!(run.progress().facts, prior_source_count);
    assert_eq!(run.progress().originals, through);
    assert!(run.progress().original_pages >= 2);
    let before = f.counts();
    {
        let c = f.store.lock().unwrap();
        let mut budget = proof::Budget::new();
        assert!(originals::next(&c, &KEY, &run, &mut budget)
            .unwrap()
            .is_none());
    }
    assert_eq!(
        f.counts(),
        before,
        "finished range cannot publish another original"
    );
    let gate = f.store.dispatch_guard().unwrap();
    let cold = f
        .store
        .inspect_archive_source_census(&gate, f.project, run.progress().epoch, original_run)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(cold.originals, through);
    let old = f
        .store
        .observe_archive_domain_origins(&gate, &f.blobs)
        .unwrap();
    assert!(
        !old.blockers().is_empty(),
        "own controls remain unclosed global obligations"
    );
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(f.counts(), before);
}

#[test]
fn source_only_record_bytes_omit_new_fields_and_old_receipt_stays_exact() {
    let f = Fixture::new(1);
    let mut run = f.open();
    f.finish(&mut run);
    let record = run.record.as_ref().unwrap();
    let actual = serde_json::to_string(record).unwrap();
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Old<'a> {
        format: u32,
        manifest: &'a Manifest,
        publication: Uuid,
        revision: u64,
        previous_command: &'a Option<String>,
        cursor: &'a Cursor,
        page: &'a Option<pages::Page>,
    }
    let old = Old {
        format: record.format,
        manifest: &record.manifest,
        publication: record.publication,
        revision: record.revision,
        previous_command: &record.previous_command,
        cursor: &record.cursor,
        page: &record.page,
    };
    assert_eq!(actual, serde_json::to_string(&old).unwrap());
    assert!(!actual.contains("originals"));
    let copy: Record = serde_json::from_str(&actual).unwrap();
    copy.validate().unwrap();
    assert_eq!(copy, *record);
}

#[test]
fn lost_stage_or_page_ack_recovers_before_missing_original_source_without_remint() {
    for page in [false, true] {
        let f = Fixture::new(1);
        let mut run = f.open();
        f.finish(&mut run);
        if page {
            f.step(&mut run).unwrap();
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_source_census_observed(&gate, &mut run, |boundary| {
                if boundary == observation::CommitBoundary::Committed {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let command = run.pending.as_ref().unwrap().command.clone();
        let revision = run.pending.as_ref().unwrap().record.revision;
        drop(gate);
        f.damage(
            "DELETE FROM commands WHERE command_id=?1",
            "census-source-original",
        );
        let before = f.counts();
        let recovered = f.step(&mut run).unwrap();
        assert!(recovered.recovered);
        assert_eq!(recovered.progress.revision, revision);
        assert_eq!(
            recovered.progress.phase,
            ArchiveSourceCensusPhase::Interrupted
        );
        assert_eq!(run.record.as_ref().unwrap().command(), command);
        assert!(f.step(&mut run).is_err());
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn every_selected_original_requires_q_p_footprint_and_unchanged_event_schema() {
    for damage in ["p", "q", "footprint", "event"] {
        let f = Fixture::new(1);
        f.store
            .commit(
                "range-event",
                0,
                "range-event-original",
                &json!({"value":1}),
                &[NewEvent {
                    project_id: f.project.to_string(),
                    kind: "range-event".into(),
                    payload: json!({"value":1}),
                }],
            )
            .unwrap();
        let cut = read_cut(&f);
        let command = if damage == "p" {
            "range-event-original".into()
        } else if damage == "q" {
            format!(
                "execution-continuity:receipt:v1:{}",
                hex::encode(Sha256::digest(b"range-event-original"))
            )
        } else {
            format!(
                "execution-continuity:footprint:v1:{}",
                hex::encode(Sha256::digest(b"range-event-original"))
            )
        };
        if damage == "event" {
            let c = Connection::open(f.dir.path().join("state.db")).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
                .unwrap();
            c.pragma_update(None, "ignore_check_constraints", true)
                .unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE events SET schema_version=2 WHERE kind='range-event'",
                    []
                )
                .unwrap(),
                1
            );
        } else {
            f.damage("DELETE FROM commands WHERE command_id=?1", &command);
        }
        let before = f.counts();
        let c = f.store.lock().unwrap();
        let mut b = proof::Budget::new();
        assert!(
            census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).is_err(),
            "{damage}"
        );
        drop(c);
        assert_eq!(f.counts(), before);
    }
}

#[test]
fn exact_terminal_original_and_duplicate_sequence_cannot_be_replaced_by_latest() {
    let f = Fixture::new(1);
    let cut = read_cut(&f);
    let c = f.store.lock().unwrap();
    let terminal:String=c.query_row("SELECT command_id FROM commands WHERE projection_key='execution.continuity.head.v1' AND CAST(json_extract(result_json,'$.revision') AS INTEGER)=?1",[cut.terminal_sequence()],|r|r.get(0)).unwrap();
    drop(c);
    let raw = Connection::open(f.dir.path().join("state.db")).unwrap();
    raw.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
        .unwrap();
    assert_eq!(raw.execute("INSERT INTO commands(command_id,projection_key,request_hash,result_json,projection_json,recorded_at) SELECT 'duplicate-range-q',projection_key,request_hash,result_json,projection_json,recorded_at FROM commands WHERE command_id=?1",[terminal]).unwrap(),1);
    drop(raw);
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    assert!(
        census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).is_err()
    );
    drop(c);
    assert_eq!(f.counts(), before);
}

#[test]
fn repeated_exact_range_reads_charge_again_and_final_zero_refuses_without_writes() {
    let f = Fixture::new(1);
    let cut = read_cut(&f);
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut spent = 0usize;
    census_range::read_page(&c, &KEY, &cut, &cut.initial(), 1, &mut |n| {
        spent = spent.checked_add(n).unwrap();
        Ok(())
    })
    .unwrap();
    assert!(spent > 0);
    let mut remaining = spent;
    let mut charge = |n: usize| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    census_range::read_page(&c, &KEY, &cut, &cut.initial(), 1, &mut charge).unwrap();
    assert!(matches!(
        census_range::read_page(&c, &KEY, &cut, &cut.initial(), 1, &mut charge),
        Err(Error::InvalidInput)
    ));
    let mut charged = 0usize;
    assert!(matches!(
        census_range::read_page(&c, &KEY, &cut, &cut.initial(), 1, &mut |n| {
            charged += n;
            if n == 0 && charged >= spent {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        }),
        Err(Error::InvalidInput)
    ));
    drop(c);
    assert_eq!(f.counts(), before);
}

#[test]
fn historical_cut_does_not_adopt_later_originals_or_continue_after_foreign_write() {
    let f = Fixture::new(1);
    let mut run = f.open();
    f.finish(&mut run);
    f.step(&mut run).unwrap();
    let cut = run
        .record
        .as_ref()
        .unwrap()
        .originals
        .as_ref()
        .unwrap()
        .cut()
        .clone();
    // A valid unrelated protected write is after the historical cut. It never
    // upgrades that selected range into a live continuation or full census.
    f.store
        .commit(
            "later-global-owner",
            0,
            "later-global-original",
            &json!({"held":true}),
            &[],
        )
        .unwrap();
    let before = f.counts();
    assert!(f.step(&mut run).is_err());
    assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
    assert_eq!(f.counts(), before);
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    let (cursor, _) =
        census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).unwrap();
    assert!(cut.complete(&cursor).unwrap());
    drop(c);
    assert_eq!(f.counts(), before);
}

#[test]
fn empty_or_legacy_chain_preserves_original_anchor_kind_without_global_readiness() {
    for legacy in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chain.db");
        if legacy {
            let old = crate::commit_engine::legacy_fixture::LegacyFixture::new(&path, &KEY, 8);
            old.commit(
                "old-unmapped",
                0,
                "old-unmapped-original",
                &json!({"private":"retained"}),
                &[],
            );
            drop(old.finish());
        }
        let store = Store::open(&path, &KEY).unwrap();
        let c = store.lock().unwrap();
        let mut b = proof::Budget::new();
        let cut = census_range::capture(&c, &KEY, &mut |n| b.add(n)).unwrap();
        assert_eq!(cut.terminal_sequence(), 0);
        assert!(cut.complete(&cut.initial()).unwrap());
        assert_eq!(
            serde_json::to_value(&cut).unwrap()["anchorKind"],
            if legacy {
                "legacyUnproven"
            } else {
                "freshStore"
            }
        );
        assert!(
            census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).is_err()
        );
        drop(c);
        store
            .commit(
                "new-after-anchor",
                0,
                "new-after-anchor",
                &json!({"value":1}),
                &[],
            )
            .unwrap();
        let c = store.lock().unwrap();
        let mut b = proof::Budget::new();
        let cut = census_range::capture(&c, &KEY, &mut |n| b.add(n)).unwrap();
        let (cursor, facts) =
            census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).unwrap();
        assert_eq!(facts.len(), 1);
        assert!(cut.complete(&cursor).unwrap());
        assert_eq!(
            serde_json::to_value(&cut).unwrap()["anchorKind"],
            if legacy {
                "legacyUnproven"
            } else {
                "freshStore"
            }
        );
    }
}

#[test]
fn changed_execution_source_is_required_and_unknown_stage_write_never_retries() {
    let f = Fixture::new(1);
    let revision = f
        .store
        .load_projection("execution.authority.v1")
        .unwrap()
        .map_or(0, |p| p.revision);
    f.store
        .commit(
            "execution.authority.v1",
            revision,
            "range-execution",
            &json!({"generation":revision+1,"privateRoot":"/private/fixture"}),
            &[],
        )
        .unwrap();
    let cut = read_cut(&f);
    let content = format!(
        "execution-continuity:content:v1:{}",
        hex::encode(Sha256::digest(b"range-execution"))
    );
    f.damage("DELETE FROM commands WHERE command_id=?1", &content);
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    assert!(
        census_range::read_page(&c, &KEY, &cut, &cut.initial(), 64, &mut |n| b.add(n)).is_err()
    );
    drop(c);
    assert_eq!(f.counts(), before);

    let f = Fixture::new(1);
    let mut run = f.open();
    f.finish(&mut run);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_source_census_observed(&gate, &mut run, |boundary| {
            if boundary == observation::CommitBoundary::ProjectionStaged {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        })
        .is_err());
    let command = run.pending.as_ref().unwrap().command.clone();
    drop(gate);
    let before = f.counts();
    assert!(f.step(&mut run).is_err());
    assert_eq!(run.pending.as_ref().unwrap().command, command);
    assert_eq!(f.counts(), before);
}
