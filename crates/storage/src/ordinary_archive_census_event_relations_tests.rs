use super::*;
use commit_engine::execution_receipts::census_range::event_relations as reads;
fn publish(f: &Fixture, name: &str) -> (u64, String) {
    let event = NewEvent::new(
        f.project.to_string(),
        "censusEventFixture",
        json!({"value":name}),
    );
    let result = f
        .store
        .commit_with_inventory(
            name,
            0,
            name,
            &json!({"held":name}),
            &[event],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 1),
        )
        .unwrap();
    let sequence = result.first_sequence.unwrap();
    let id = f
        .store
        .lock()
        .unwrap()
        .query_row(
            "SELECT event_id FROM events WHERE sequence=?1",
            [sequence],
            |r| r.get(0),
        )
        .unwrap();
    (sequence, id)
}
fn cut(f: &Fixture) -> reads::Cut {
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    reads::capture(&c, &KEY, &mut |n| b.add(n)).unwrap()
}
fn collect(f: &Fixture, cut: &reads::Cut) -> Result<(reads::Cursor, Vec<Value>)> {
    let mut cursor = cut.initial();
    let mut values = vec![];
    for _ in 0..20000 {
        if cursor.complete() {
            return Ok((cursor, values));
        }
        let c = f.store.lock()?;
        let mut b = proof::Budget::new();
        let (next, value) = reads::read_one(&c, &KEY, cut, &cursor, &mut |n| b.add(n))?;
        cursor = next;
        if let Some(value) = value {
            values.push(serde_json::to_value(value)?);
        }
    }
    panic!("bounded fixture event relation range did not finish")
}
fn finish_surfaces(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..10000 {
        if run.progress().phase == ArchiveSourceCensusPhase::CommandSurfacesCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("fixture did not finish prior authentic stages")
}
#[test]
fn actual_driver_intent_pages_and_terminal_observation_keep_acknowledged_originals() {
    let f = Fixture::new(0);
    let (sequence, id) = publish(&f, "event-positive");
    assert!(f.store.acknowledge_outbox(&id).unwrap());
    assert!(!f.store.acknowledge_outbox(&id).unwrap());
    // The actual writer retains the acknowledged event/outbox row. No current
    // cleanup API deletes it or turns missing rows into an acknowledged result.
    assert_eq!(
        f.store.event_ownership(sequence).unwrap(),
        Some(crate::InventoryOwnership::project(f.project.to_string()))
    );
    let mut run = f.open();
    let original = run.progress().run_id;
    finish_surfaces(&f, &mut run);
    let old = serde_json::to_vec(run.record.as_ref().unwrap()).unwrap();
    let mut value: Value = serde_json::from_slice(&old).unwrap();
    assert!(value.get("eventRelations").is_none());
    assert!(value.get("eventPage").is_none());
    value["eventRelations"] = Value::Null;
    value["eventPage"] = Value::Null;
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Record>(value).unwrap()).unwrap(),
        old
    );
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingEventRelations
    );
    assert!(run.record.as_ref().unwrap().event_page.is_none());
    assert_eq!(run.progress().event_relation_rows, 0);
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::EventRelationsCollected {
            break;
        }
        f.step(&mut run).unwrap();
    }
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::EventRelationsCollected
    );
    assert_eq!(run.progress().run_id, original);
    assert!(run.progress().event_relation_rows > 0);
    assert_eq!(run.progress().event_relation_blockers, 0);
    assert!(run.progress().deferred_event_inventory_rows > 0);
    let before = f.counts();
    {
        let c = f.store.lock().unwrap();
        let mut budget = proof::Budget::new();
        assert!(event_relations::next(&c, &KEY, &run, &mut budget)
            .unwrap()
            .is_none());
    }
    assert_eq!(f.counts(), before);
    let gate = f.store.dispatch_guard().unwrap();
    let cold = f
        .store
        .inspect_archive_source_census(&gate, f.project, run.progress().epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(cold.event_relation_rows, run.progress().event_relation_rows);
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn independent_missing_survivors_remain_blockers_instead_of_an_empty_relation() {
    for (mode, expected) in [
        (0, "missingEvent"),
        (1, "missingInventory"),
        (2, "missingOutbox"),
        (3, "missingOriginal"),
        (4, "missingReceipt"),
    ] {
        let f = Fixture::new(0);
        let (seq, _) = publish(&f, "event-missing");
        publish(&f, "event-tail");
        match mode {
            0 => f.damage("DELETE FROM events WHERE sequence=?1", &seq.to_string()),
            1 => f.damage(
                "DELETE FROM data_inventory_records WHERE record_kind='event' AND record_id=?1",
                &seq.to_string(),
            ),
            2 => f.damage(
                "DELETE FROM outbox WHERE event_sequence=?1",
                &seq.to_string(),
            ),
            3 => f.damage("DELETE FROM commands WHERE command_id=?1", "event-missing"),
            _ => f.damage(
                "DELETE FROM commands WHERE command_id=?1",
                &format!(
                    "execution-continuity:receipt:v1:{}",
                    hex::encode(Sha256::digest(b"event-missing"))
                ),
            ),
        }
        let cut = cut(&f);
        let before = f.counts();
        let (cursor, values) = collect(&f, &cut).unwrap();
        assert!(cursor.blockers() > 0);
        assert!(
            values.iter().any(|v| v["relation"] == expected),
            "missing {expected}: {values:?}"
        );
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn changed_schema_bytes_ordinal_footprint_attribution_and_delivery_identity_refuse() {
    for mode in 0..6 {
        let f = Fixture::new(0);
        let (seq, _) = publish(&f, "event-damaged");
        publish(&f, "event-tail");
        match mode {
            0=>{let c=Connection::open(f.dir.path().join("state.db")).unwrap();c.pragma_update(None,"key",format!("x'{}'",hex::encode(KEY))).unwrap();c.pragma_update(None,"ignore_check_constraints",true).unwrap();assert_eq!(c.execute("UPDATE events SET schema_version=2 WHERE sequence=?1",[seq]).unwrap(),1);},
            1=>f.damage("UPDATE events SET payload_json='{}' WHERE sequence=?1",&seq.to_string()),
            2=>f.damage("UPDATE data_inventory_records SET content_hash=printf('%064d',0) WHERE record_kind='event' AND record_id=?1",&seq.to_string()),
            3=>f.damage("UPDATE outbox SET delivery_id='changed-delivery' WHERE event_sequence=?1",&seq.to_string()),
            4=>f.damage("DELETE FROM commands WHERE command_id=?1", &format!("execution-continuity:footprint:v1:{}", hex::encode(Sha256::digest(b"event-damaged")))),
            _=>f.damage("UPDATE data_inventory_records SET origin_command_id='event-tail' WHERE record_kind='event' AND record_id=?1", &seq.to_string()),
        }
        let cut = cut(&f);
        let before = f.counts();
        assert!(matches!(collect(&f, &cut), Err(Error::IntegrityFailed)));
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn raw_inventory_only_orphan_and_signed_outbox_survivors_are_never_filtered_away() {
    let f = Fixture::new(0);
    publish(&f, "event-positive");
    {
        let c = Connection::open(f.dir.path().join("state.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('event','777777','absent-original',?1,'{}')",["0".repeat(64)]).unwrap();
        for n in [-7, 0] {
            c.execute(
                "INSERT INTO outbox(rowid,delivery_id,event_sequence) VALUES(?1,?2,?1)",
                params![n, format!("signed-{n}")],
            )
            .unwrap();
        }
    }
    let cut = cut(&f);
    let before = f.counts();
    let (cursor, values) = collect(&f, &cut).unwrap();
    assert!(cursor.blockers() >= 3);
    assert!(values
        .iter()
        .any(|v| v["surface"] == "inventory" && v["relation"] == "missingEvent"));
    for n in [-7, 0] {
        assert!(values.iter().any(|v| v["surface"] == "outbox"
            && v["rowid"] == n
            && v["relation"] == "invalidEventIdentity"));
    }
    assert_eq!(f.counts(), before);
}
#[test]
fn maximum_coordinate_refuses_without_publishing_a_stage() {
    let f = Fixture::new(0);
    let (_, id) = publish(&f, "event-positive");
    f.damage(
        "UPDATE outbox SET rowid=9223372036854775807 WHERE delivery_id=?1",
        &id,
    );
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    assert!(matches!(
        reads::capture(&c, &KEY, &mut |n| b.add(n)),
        Err(Error::InvalidInput)
    ));
    drop(c);
    assert_eq!(f.counts(), before);
}
#[test]
fn repeated_event_original_public_proof_reads_spend_the_same_budget() {
    let f = Fixture::new(0);
    publish(&f, "event-positive");
    let cut = cut(&f);
    let before = f.counts();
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
    assert!(matches!(
        reads::read_one(&c, &KEY, &cut, &cut.initial(), &mut |n| if n == 0 {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }),
        Err(Error::InvalidInput)
    ));
    drop(c);
    assert_eq!(f.counts(), before);
}
#[test]
fn original_stage_and_page_lost_ack_remain_receipt_first_after_source_loss() {
    for page in [false, true] {
        let f = Fixture::new(0);
        publish(&f, "event-positive");
        let mut run = f.open();
        finish_surfaces(&f, &mut run);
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
        let recovered = f.step(&mut run).unwrap();
        assert!(recovered.recovered);
        assert_eq!(run.record.as_ref().unwrap().command(), original);
        assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
        assert!(f.step(&mut run).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn actual_ack_after_cut_interrupts_instead_of_relabeling_the_original_observation() {
    let f = Fixture::new(0);
    let (_, id) = publish(&f, "event-positive");
    let mut run = f.open();
    finish_surfaces(&f, &mut run);
    f.step(&mut run).unwrap();
    assert!(f.store.acknowledge_outbox(&id).unwrap());
    let before = f.counts();
    assert!(f.step(&mut run).is_err());
    assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
    assert_eq!(f.counts(), before);
}
