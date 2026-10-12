use super::*;
use commit_engine::execution_receipts::census_range::surfaces as reads;
fn chain(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    f.finish(run);
    for _ in 0..256 {
        if run.progress().phase == ArchiveSourceCensusPhase::OriginalChainCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("fixture did not finish original range");
}
fn cut(f: &Fixture) -> reads::Cut {
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    reads::capture(&c, &KEY, &mut |n| b.add(n)).unwrap()
}
fn facts(f: &Fixture, cut: &reads::Cut) -> (reads::Cursor, Vec<serde_json::Value>) {
    let mut cursor = cut.initial();
    let mut facts = vec![];
    for _ in 0..4096 {
        if cursor.complete() {
            return (cursor, facts);
        }
        let c = f.store.lock().unwrap();
        let mut b = proof::Budget::new();
        let (next, fact) = reads::read_one(&c, &KEY, cut, &cursor, &mut |n| b.add(n)).unwrap();
        cursor = next;
        if let Some(fact) = fact {
            facts.push(serde_json::to_value(fact).unwrap());
        }
    }
    panic!("fixture range exceeded bounded original row set")
}
#[test]
fn actual_driver_publishes_fixed_intent_and_finishes_all_three_surfaces_with_blockers_visible() {
    let f = Fixture::new(0);
    let mut run = f.open();
    chain(&f, &mut run);
    let original = run.progress().run_id;
    let chain_rows = run.progress().originals;
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingCommandSurfaces
    );
    assert!(run.record.as_ref().unwrap().surface_page.is_none());
    assert_eq!(run.progress().command_surface_rows, 0);
    let mut publications = 0;
    let mut observed_rows = 0;
    let mut saw_batch = false;
    for _ in 0..4096 {
        if run.progress().phase == ArchiveSourceCensusPhase::CommandSurfacesCollected {
            break;
        }
        let prior_rows = run.progress().command_surface_rows;
        f.step(&mut run).unwrap();
        let rows = run.progress().command_surface_rows - prior_rows;
        assert!(rows <= 8, "each publication retains a bounded row batch");
        saw_batch |= rows > 1;
        observed_rows += rows;
        publications += 1;
    }
    assert!(
        saw_batch,
        "the actual driver must coalesce native control writes"
    );
    assert!(publications < observed_rows);
    assert_eq!(observed_rows, run.progress().command_surface_rows);
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CommandSurfacesCollected
    );
    assert_eq!(run.progress().run_id, original);
    assert_eq!(run.progress().originals, chain_rows);
    assert!(run.progress().command_surface_rows > chain_rows);
    assert!(
        run.progress().command_surface_blockers > 0,
        "uninventoried legacy source never gains attribution"
    );
    assert!(
        run.progress().deferred_inventory_rows > 0,
        "projection/event relations never disappear"
    );
    let before = f.counts();
    {
        let c = f.store.lock().unwrap();
        let mut b = proof::Budget::new();
        assert!(surfaces::next(&c, &KEY, &run, &mut b).unwrap().is_none());
    }
    assert_eq!(f.counts(), before);
    let gate = f.store.dispatch_guard().unwrap();
    let cold = f
        .store
        .inspect_archive_source_census(&gate, f.project, run.progress().epoch, original)
        .unwrap();
    assert_eq!(cold.phase, ArchiveSourceCensusPhase::Revalidating);
    assert_eq!(
        cold.command_surface_rows,
        run.progress().command_surface_rows
    );
    match f.store.observe_archive_domain_origins(&gate, &f.blobs) {
        Ok(old) => assert!(!old.blockers().is_empty()),
        Err(Error::InvalidInput | Error::IntegrityFailed) => (),
        Err(error) => panic!("unexpected old-census error: {error}"),
    }
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn signed_zero_and_negative_command_coordinates_are_included_not_used_as_authority() {
    let f = Fixture::new(0);
    f.store
        .commit("signed.first", 0, "signed-first", &json!({"value":1}), &[])
        .unwrap();
    f.store
        .commit(
            "signed.second",
            0,
            "signed-second",
            &json!({"value":2}),
            &[],
        )
        .unwrap();
    f.damage(
        "UPDATE commands SET rowid=-7 WHERE command_id=?1",
        "signed-first",
    );
    f.damage(
        "UPDATE commands SET rowid=0 WHERE command_id=?1",
        "signed-second",
    );
    let cut = cut(&f);
    let before = f.counts();
    let (_, values) = facts(&f, &cut);
    for id in [-7, 0] {
        assert!(values.iter().any(|v| v["surface"] == "command"
            && v["rowid"] == id
            && v["relation"] == "continuityOnly"));
    }
    assert_eq!(f.counts(), before);
}
#[test]
fn maximum_coordinate_refuses_before_stage_publication() {
    let f = Fixture::new(0);
    f.damage(
        "UPDATE commands SET rowid=9223372036854775807 WHERE command_id=?1",
        "census-source-original",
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
fn command_inventory_and_commit_only_orphans_remain_explicit_missing_originals() {
    for remove in [
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
    ] {
        let f = Fixture::new(0);
        let owner = application();
        f.store
            .commit_with_inventory(
                "surface-orphan",
                0,
                "surface-orphan",
                &json!({"value":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: owner.clone(),
                    command: owner,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        // A later valid terminal keeps the cut distinct from the damaged row.
        f.store
            .commit("surface-tail", 0, "surface-tail", &json!({"value":2}), &[])
            .unwrap();
        f.damage("DELETE FROM commands WHERE command_id=?1", "surface-orphan");
        f.damage(remove, "surface-orphan");
        let cut = cut(&f);
        let before = f.counts();
        // Read the actual survivor directly at its surface cursor, since its Q
        // also correctly reports a missing original earlier in the command pass.
        let (_, values) = facts(&f, &cut);
        let locator = hex::encode(Sha256::digest(b"surface-orphan"));
        assert!(values
            .iter()
            .any(|v| v["locatorDigest"] == locator && v["relation"] == "missingOriginal"));
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn changed_public_inventory_or_q_cannot_be_recorded_as_authenticated_relation() {
    for sql in ["UPDATE commands SET projection_json='{}' WHERE command_id=?1","UPDATE data_inventory_records SET content_hash=printf('%064d',0) WHERE record_kind='command' AND record_id=?1"] {
        let f=Fixture::new(0);let owner=application();
        f.store.commit_with_inventory("surface-damage",0,"surface-damage",&json!({"value":1}),&[],&[],&[],&CommitInventory{primary:owner.clone(),command:owner,companions:Default::default(),events:vec![]}).unwrap();
        f.store.commit("surface-tail",0,"surface-tail",&json!({"value":2}),&[]).unwrap();
        f.damage(sql,"surface-damage");let cut=cut(&f);let before=f.counts();let mut cursor=cut.initial();let mut refused=false;
        for _ in 0..4096 {
            if cursor.complete(){break}
            let c=f.store.lock().unwrap();let mut b=proof::Budget::new();
            match reads::read_one(&c,&KEY,&cut,&cursor,&mut|n|b.add(n)){Ok((next,_))=>cursor=next,Err(Error::IntegrityFailed)=>{refused=true;break},Err(e)=>panic!("unexpected fixture refusal: {e}")}
        }
        assert!(refused);assert_eq!(f.counts(),before);
    }
}
#[test]
fn every_repeated_real_row_and_proof_read_spends_shared_budget_and_final_failure_is_not_swallowed()
{
    let f = Fixture::new(0);
    let cut = cut(&f);
    let cursor = cut.initial();
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut bytes = 0;
    reads::read_one(&c, &KEY, &cut, &cursor, &mut |n| {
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
    reads::read_one(&c, &KEY, &cut, &cursor, &mut charge).unwrap();
    assert!(matches!(
        reads::read_one(&c, &KEY, &cut, &cursor, &mut charge),
        Err(Error::InvalidInput)
    ));
    assert!(
        reads::read_one(&c, &KEY, &cut, &cursor, &mut |n| if n == 0 {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        })
        .is_err()
    );
    drop(c);
    assert_eq!(f.counts(), before);
}
#[test]
fn unknown_stage_or_page_ack_recovers_exact_original_before_source_loss_without_remint() {
    for page in [false, true] {
        let f = Fixture::new(0);
        let mut run = f.open();
        chain(&f, &mut run);
        if page {
            f.step(&mut run).unwrap();
        }
        let gate = f.store.dispatch_guard().unwrap();
        let result = f
            .store
            .step_source_census_observed(&gate, &mut run, |boundary| {
                if boundary == observation::CommitBoundary::Committed {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            });
        assert!(result.is_err());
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
fn foreign_change_behind_cursor_interrupts_same_owner_and_old_optional_bytes_stay_exact() {
    let f = Fixture::new(0);
    let mut run = f.open();
    chain(&f, &mut run);
    let old = run.record.as_ref().unwrap();
    let mut value = serde_json::to_value(old).unwrap();
    assert!(value.get("surfaces").is_none());
    assert!(value.get("surfacePage").is_none());
    value["surfaces"] = serde_json::Value::Null;
    value["surfacePage"] = serde_json::Value::Null;
    let decoded: Record = serde_json::from_value(value).unwrap();
    assert_eq!(
        serde_json::to_vec(old).unwrap(),
        serde_json::to_vec(&decoded).unwrap()
    );
    f.step(&mut run).unwrap();
    f.step(&mut run).unwrap();
    f.store
        .commit(
            "aaa-behind-cursor",
            0,
            "aaa-behind-cursor",
            &json!({"value":1}),
            &[],
        )
        .unwrap();
    let before = f.counts();
    assert!(f.step(&mut run).is_err());
    assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
    assert_eq!(f.counts(), before);
}
