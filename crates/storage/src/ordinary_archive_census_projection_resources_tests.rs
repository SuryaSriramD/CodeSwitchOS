use super::*;
use commit_engine::execution_receipts::census_range::projection_resources as reads;
fn publish(f: &Fixture, name: &str, resource: &str) -> u64 {
    let owner = InventoryAttribution {
        ownership: InventoryOwnership {
            application: false,
            projects: {
                let mut ids = vec![f.project.to_string(), Uuid::new_v4().to_string()];
                ids.sort();
                ids
            },
        },
        resources: vec![InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: resource.into(),
            bytes: Some(17),
        }],
    };
    f.store
        .commit_with_inventory(
            name,
            0,
            name,
            &json!({"original":name}),
            &[NewEvent::new(
                f.project.to_string(),
                "resourceFixture",
                json!({"original":name}),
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
        .unwrap()
        .first_sequence
        .unwrap()
}
fn cut(f: &Fixture, run: &ArchiveSourceCensusRun) -> reads::Cut {
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    reads::capture(
        &c,
        &KEY,
        &run.manifest.key(),
        &run.record.as_ref().unwrap().command(),
        &mut |n| b.add(n),
    )
    .unwrap()
}
fn collect(
    f: &Fixture,
    run: &ArchiveSourceCensusRun,
    cut: &reads::Cut,
) -> Result<(reads::Cursor, Vec<Value>)> {
    let mut cursor = cut.initial();
    let mut facts = vec![];
    for _ in 0..20000 {
        if cursor.complete() {
            return Ok((cursor, facts));
        }
        let c = f.store.lock()?;
        let mut b = proof::Budget::new();
        let (next, fact) = reads::read_one(
            &c,
            &KEY,
            cut,
            &cursor,
            &run.record.as_ref().unwrap().command(),
            &mut |n| b.add(n),
        )?;
        cursor = next;
        if let Some(fact) = fact {
            facts.push(serde_json::to_value(fact)?)
        }
    }
    panic!("bounded projection resource fixture did not finish")
}
fn begin(f: &Fixture) -> ArchiveSourceCensusRun {
    let mut run = f.open();
    f.step(&mut run).unwrap();
    run
}
fn finish_events(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::EventRelationsCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("prior stages did not finish")
}
#[test]
fn primary_command_event_shared_references_match_authenticated_owners_in_both_directions() {
    let f = Fixture::new(0);
    publish(&f, "shared-a", "shared-object");
    publish(&f, "shared-b", "shared-object");
    let run = begin(&f);
    let before = f.counts();
    let (cursor, facts) = collect(&f, &run, &cut(&f, &run)).unwrap();
    assert!(cursor.complete());
    assert!(cursor.deferred() > 0);
    assert_eq!(
        facts
            .iter()
            .filter(|v| v["surface"] == "reference" && v["relation"] == "protected")
            .count(),
        6
    );
    assert!(facts.iter().any(|v| v["relation"] == "ownControlPending"));
    assert!(facts.iter().any(|v| v["relation"] == "protectedAnchor"));
    assert_eq!(f.counts(), before);
}
#[test]
fn legitimate_projection_replacement_drops_only_its_previous_references() {
    let f = Fixture::new(0);
    publish(&f, "replace-original", "shared-old");
    f.store
        .commit_with_inventory(
            "replace-original",
            1,
            "replace-second",
            &json!({"current":true}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&f.project.to_string(), 0),
        )
        .unwrap();
    let run = begin(&f);
    let (_, facts) = collect(&f, &run, &cut(&f, &run)).unwrap();
    assert_eq!(
        facts
            .iter()
            .filter(|v| v["surface"] == "reference" && v["relation"] == "protected")
            .count(),
        2
    );
    let c = f.store.lock().unwrap();
    assert_eq!(c.query_row("SELECT count(*) FROM data_inventory_references WHERE record_kind='projection' AND record_id='replace-original'",[],|r|r.get::<_,u64>(0)).unwrap(),0);
}
#[test]
fn missing_original_inventory_and_record_survivors_block_instead_of_disappearing() {
    for (sql, expected) in [
        (
            "DELETE FROM commands WHERE command_id=?1",
            "missingOriginal",
        ),
        (
            "DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",
            "missingInventory",
        ),
        (
            "DELETE FROM projections WHERE projection_key=?1",
            "missingRecord",
        ),
    ] {
        let f = Fixture::new(0);
        publish(&f, "resource-missing", "object");
        publish(&f, "resource-tail", "tail");
        f.damage(sql, "resource-missing");
        let run = begin(&f);
        let before = f.counts();
        let (cursor, facts) = collect(&f, &run, &cut(&f, &run)).unwrap();
        assert!(cursor.blockers() > 0);
        assert!(facts.iter().any(|v| v["relation"] == expected));
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn missing_changed_extra_reference_and_missing_private_proof_refuse() {
    for mode in 0..6 {
        let f = Fixture::new(0);
        publish(&f, "resource-damaged", "object");
        publish(&f, "resource-tail", "tail");
        // Obtain the original cut before corruption. New native controls also
        // authenticate their dependencies and may already refuse a damaged P/Q.
        let run = begin(&f);
        let cut = cut(&f, &run);
        match mode {
            0=>f.damage("DELETE FROM data_inventory_references WHERE record_kind='projection' AND record_id=?1","resource-damaged"),
            1=>f.damage("UPDATE data_inventory_references SET reference_json='{}' WHERE record_kind='projection' AND record_id=?1","resource-damaged"),
            2=>f.damage("UPDATE projections SET value_json='{}' WHERE projection_key=?1","resource-damaged"),
            3=>f.damage("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='projection' AND record_id=?1","resource-damaged"),
            4=>f.damage("DELETE FROM commands WHERE command_id=?1",&format!("execution-continuity:footprint:v1:{}",hex::encode(Sha256::digest(b"resource-damaged")))),
            _=> {let c=f.store.lock().unwrap();c.execute("INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) VALUES('projection','resource-damaged','managedResource','extra',?1)",[serde_json::to_string(&InventoryResource{kind:InventoryResourceKind::ManagedResource,identity:"extra".into(),bytes:Some(1)}).unwrap()]).unwrap();},
        }
        let before = f.counts();
        assert!(collect(&f, &run, &cut).is_err());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn event_inventory_aliases_are_refused_before_sqlite_integer_coercion() {
    for resource_alias in [false, true] {
        let f = Fixture::new(0);
        let sequence = publish(&f, "event-alias", "object");
        let alias = format!("0{sequence}");
        {
            let c = Connection::open(f.dir.path().join("state.db")).unwrap();
            c.pragma_update(None, "key", format!("x'{}'", hex::encode(KEY)))
                .unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            if resource_alias {
                c.execute("INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) SELECT record_kind,?1,resource_kind,resource_id,reference_json FROM data_inventory_references WHERE record_kind='event' AND record_id=?2",params![alias,sequence.to_string()]).unwrap();
            } else {
                c.execute("INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) SELECT record_kind,?1,origin_command_id,content_hash,ownership_json FROM data_inventory_records WHERE record_kind='event' AND record_id=?2",params![alias,sequence.to_string()]).unwrap();
            }
        }
        let run = begin(&f);
        let cut = cut(&f, &run);
        assert!(matches!(
            collect(&f, &run, &cut),
            Err(Error::IntegrityFailed)
        ));
    }
}
#[test]
fn actual_driver_accounts_for_moving_own_heads_without_adopting_them_as_coverage() {
    let f = Fixture::new(0);
    publish(&f, "resource-positive", "object");
    let mut run = f.open();
    finish_events(&f, &mut run);
    let old = serde_json::to_vec(run.record.as_ref().unwrap()).unwrap();
    let mut value: Value = serde_json::from_slice(&old).unwrap();
    assert!(value.get("projectionResources").is_none());
    value["projectionResources"] = Value::Null;
    value["projectionPage"] = Value::Null;
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Record>(value).unwrap()).unwrap(),
        old
    );
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingProjectionResources
    );
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::ProjectionResourcesCollected {
            break;
        }
        f.step(&mut run).unwrap();
    }
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::ProjectionResourcesCollected
    );
    assert!(run.progress().projection_resource_rows > 0);
    assert!(run.progress().deferred_projection_rows > 0);
    let before = f.counts();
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
        cold.projection_resource_rows,
        run.progress().projection_resource_rows
    );
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn projection_stage_and_page_lost_ack_recover_only_original_after_source_loss() {
    for page in [false, true] {
        let f = Fixture::new(0);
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
fn own_locator_scope_and_repeated_proof_budget_are_checked_on_every_read() {
    let f = Fixture::new(0);
    publish(&f, "resource-positive", "object");
    let run = begin(&f);
    let cut = cut(&f, &run);
    let c = f.store.lock().unwrap();
    let command = run.record.as_ref().unwrap().command();
    let mut bytes = 0;
    reads::read_one(&c, &KEY, &cut, &cut.initial(), &command, &mut |n| {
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
    reads::read_one(&c, &KEY, &cut, &cut.initial(), &command, &mut charge).unwrap();
    assert!(matches!(
        reads::read_one(&c, &KEY, &cut, &cut.initial(), &command, &mut charge),
        Err(Error::InvalidInput)
    ));
    assert!(reads::read_one(
        &c,
        &KEY,
        &cut,
        &cut.initial(),
        "resource-positive",
        &mut |_| Ok(())
    )
    .is_err());
    assert!(reads::capture(&c, &KEY, "resource-positive", &command, &mut |_| Ok(())).is_err());
}
