use super::*;
use commit_engine::execution_receipts::census_range::search as reads;
fn publish(f: &Fixture, name: &str) -> u64 {
    f.store
        .commit_with_inventory(
            name,
            0,
            name,
            &json!({"held":name}),
            &[NewEvent::new(
                f.project.to_string(),
                "searchFixture",
                json!({"original":name}),
            )],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 1),
        )
        .unwrap()
        .first_sequence
        .unwrap()
}
fn cut(f: &Fixture) -> reads::Cut {
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    reads::capture(&c, &KEY, &mut |n| b.add(n)).unwrap()
}
fn collect(f: &Fixture, cut: &reads::Cut) -> Result<(reads::Cursor, Vec<Value>)> {
    let mut cursor = cut.initial();
    let mut facts = vec![];
    for _ in 0..20000 {
        if cursor.complete() {
            return Ok((cursor, facts));
        }
        let c = f.store.lock()?;
        let mut b = proof::Budget::new();
        let (next, fact) = reads::read_one(&c, &KEY, cut, &cursor, &mut |n| b.add(n))?;
        cursor = next;
        if let Some(fact) = fact {
            facts.push(serde_json::to_value(fact)?)
        }
    }
    panic!("bounded logical search fixture did not finish")
}
fn finish_events(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::ProjectionResourcesCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("fixture did not finish prior stages")
}
#[test]
fn logical_search_is_bidirectional_and_original_authenticated() {
    let f = Fixture::new(0);
    let sequence = publish(&f, "search-positive");
    let before = f.counts();
    let (cursor, facts) = collect(&f, &cut(&f)).unwrap();
    assert!(cursor.count() >= 2);
    assert_eq!(cursor.blockers(), 0);
    for surface in ["event", "search"] {
        assert!(facts.iter().any(|v| v["surface"] == surface
            && v["rowid"] == sequence
            && v["relation"] == "protected"));
    }
    assert_eq!(f.counts(), before);
}
#[test]
fn missing_search_or_event_and_signed_orphans_are_not_empty_success() {
    for (sql, expected) in [
        ("DELETE FROM event_search WHERE rowid=?1", "missingSearch"),
        ("DELETE FROM events WHERE sequence=?1", "missingEvent"),
    ] {
        let f = Fixture::new(0);
        let sequence = publish(&f, "search-missing");
        publish(&f, "search-tail");
        f.damage(sql, &sequence.to_string());
        let (cursor, facts) = collect(&f, &cut(&f)).unwrap();
        assert!(cursor.blockers() > 0);
        assert!(facts.iter().any(|v| v["relation"] == expected));
    }
    let f = Fixture::new(0);
    publish(&f, "search-positive");
    {
        let c = f.store.lock().unwrap();
        for sequence in [-7, 0, 777777] {
            c.execute("INSERT INTO event_search(rowid,project_id,kind,body) VALUES(?1,'unknown','unknown','{}')",[sequence]).unwrap();
        }
    }
    let (cursor, facts) = collect(&f, &cut(&f)).unwrap();
    assert_eq!(cursor.blockers(), 3);
    for sequence in [-7, 0] {
        assert!(facts
            .iter()
            .any(|v| v["rowid"] == sequence && v["relation"] == "invalidEventIdentity"));
    }
    assert!(facts
        .iter()
        .any(|v| v["rowid"] == 777777 && v["relation"] == "missingEvent"));
}
#[test]
fn equal_logical_bytes_cannot_replace_event_schema_original_or_footprint_proof() {
    for mode in 0..6 {
        let f = Fixture::new(0);
        let sequence = publish(&f, "search-damaged");
        publish(&f, "search-tail");
        match mode {
            0 => f.damage(
                "UPDATE event_search SET body='{}' WHERE rowid=?1",
                &sequence.to_string(),
            ),
            1 => f.damage(
                "UPDATE event_search SET project_id='unknown' WHERE rowid=?1",
                &sequence.to_string(),
            ),
            2 => f.damage(
                "UPDATE event_search SET kind='changed' WHERE rowid=?1",
                &sequence.to_string(),
            ),
            3 => {
                let c = Connection::open(f.dir.path().join("state.db")).unwrap();
                c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
                    .unwrap();
                c.pragma_update(None, "ignore_check_constraints", true)
                    .unwrap();
                assert_eq!(
                    c.execute(
                        "UPDATE events SET schema_version=2 WHERE sequence=?1",
                        [sequence]
                    )
                    .unwrap(),
                    1
                );
            }
            4 => {
                f.damage(
                    "UPDATE events SET payload_json='{}' WHERE sequence=?1",
                    &sequence.to_string(),
                );
                f.damage(
                    "UPDATE event_search SET body='{}' WHERE rowid=?1",
                    &sequence.to_string(),
                );
            }
            _ => f.damage(
                "DELETE FROM commands WHERE command_id=?1",
                &format!(
                    "execution-continuity:footprint:v1:{}",
                    hex::encode(Sha256::digest(b"search-damaged"))
                ),
            ),
        }
        let cut = cut(&f);
        let before = f.counts();
        assert!(matches!(collect(&f, &cut), Err(Error::IntegrityFailed)));
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn actual_driver_publishes_search_pages_and_keeps_cold_activation_blocked() {
    let f = Fixture::new(0);
    publish(&f, "search-positive");
    let mut run = f.open();
    finish_events(&f, &mut run);
    let old = serde_json::to_vec(run.record.as_ref().unwrap()).unwrap();
    let mut value: Value = serde_json::from_slice(&old).unwrap();
    assert!(value.get("search").is_none());
    value["search"] = Value::Null;
    value["searchPage"] = Value::Null;
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Record>(value).unwrap()).unwrap(),
        old
    );
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingSearchRelations
    );
    for _ in 0..20 {
        if run.progress().phase == ArchiveSourceCensusPhase::SearchRelationsCollected {
            break;
        }
        f.step(&mut run).unwrap();
    }
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::SearchRelationsCollected
    );
    assert!(run.progress().search_relation_rows >= 2);
    assert_eq!(run.progress().search_relation_blockers, 0);
    let search_rows = run.progress().search_relation_rows;
    // Search completion now leads to the actual reverse-request stage. The
    // terminal idempotent read must be tested after that bounded lane settles.
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingRequestRelations
    );
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::RequestRelationsCollected
    );
    assert_eq!(run.progress().request_relation_nodes, 1);
    assert_eq!(run.progress().request_relation_leaves, 0);
    assert_eq!(run.progress().search_relation_rows, search_rows);
    let before = f.counts();
    f.step(&mut run).unwrap();
    assert_eq!(f.counts(), before);
    let gate = f.store.dispatch_guard().unwrap();
    let cold = f
        .store
        .inspect_archive_source_census(
            &gate,
            f.project,
            run.progress().epoch,
            run.progress().run_id,
        )
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(
        cold.search_relation_rows,
        run.progress().search_relation_rows
    );
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
}
#[test]
fn search_stage_and_page_lost_ack_recover_only_the_original_after_source_loss() {
    for page in [false, true] {
        let f = Fixture::new(0);
        publish(&f, "search-positive");
        let mut run = f.open();
        finish_events(&f, &mut run);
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
        let original = run.pending.as_ref().unwrap().command.clone();
        drop(gate);
        f.damage(
            "DELETE FROM commands WHERE command_id=?1",
            "census-source-original",
        );
        let before = f.counts();
        assert!(f.step(&mut run).unwrap().recovered);
        assert_eq!(run.record.as_ref().unwrap().command(), original);
        assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
        assert!(f.step(&mut run).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn repeated_search_reads_consume_budget_and_maximum_coordinate_refuses() {
    let f = Fixture::new(0);
    publish(&f, "search-positive");
    let cut = cut(&f);
    let c = f.store.lock().unwrap();
    let mut bytes = 0;
    reads::read_one(&c, &KEY, &cut, &cut.initial(), &mut |n| {
        bytes += n;
        Ok(())
    })
    .unwrap();
    assert!(bytes > 0);
    let mut remaining = bytes;
    let mut charge = |n| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    reads::read_one(&c, &KEY, &cut, &cut.initial(), &mut charge).unwrap();
    assert!(matches!(
        reads::read_one(&c, &KEY, &cut, &cut.initial(), &mut charge),
        Err(Error::InvalidInput)
    ));
    c.execute("INSERT INTO event_search(rowid,project_id,kind,body) VALUES(9223372036854775807,'unknown','unknown','{}')",[]).unwrap();
    let mut b = proof::Budget::new();
    assert!(matches!(
        reads::capture(&c, &KEY, &mut |n| b.add(n)),
        Err(Error::InvalidInput)
    ));
}
