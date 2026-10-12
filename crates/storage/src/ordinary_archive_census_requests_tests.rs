use super::*;
fn through_search(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::SearchRelationsCollected {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("actual driver did not finish prior bounded ranges");
}
#[test]
fn actual_driver_collects_exact_reverse_request_tree_without_releasing_archive_gate() {
    let (f, request, _, _) = adapter_tests::occupied_fixture();
    let mut run = f.open();
    through_search(&f, &mut run);
    let old = serde_json::to_vec(run.record.as_ref().unwrap()).unwrap();
    let mut value: Value = serde_json::from_slice(&old).unwrap();
    assert!(value.get("requests").is_none());
    value["requests"] = Value::Null;
    value["requestPage"] = Value::Null;
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Record>(value).unwrap()).unwrap(),
        old
    );
    f.step(&mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingRequestRelations
    );
    assert!(run.record.as_ref().unwrap().request_page.is_none());
    let mut rows = 0;
    let mut pages = 0;
    let mut leaves = vec![];
    for _ in 0..64 {
        if run.progress().phase == ArchiveSourceCensusPhase::RequestRelationsCollected {
            break;
        }
        let before = run.progress().request_relation_nodes;
        f.step(&mut run).unwrap();
        let added = run.progress().request_relation_nodes - before;
        assert!((1..=64).contains(&added));
        rows += added;
        pages += 1;
        let page = serde_json::to_value(&run.record.as_ref().unwrap().request_page).unwrap();
        for fact in page["facts"].as_array().unwrap() {
            if let Some(leaf) = fact["value"].get("leaf") {
                assert_eq!(leaf["relation"], "nativeRequest");
                leaves.push(leaf["value"]["requestId"].as_str().unwrap().to_string());
            }
        }
    }
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::RequestRelationsCollected
    );
    assert_eq!(rows, 257);
    assert_eq!(pages, 5);
    assert_eq!(leaves, vec![request.to_string()]);
    assert_eq!(run.progress().request_relation_nodes, 257);
    assert_eq!(run.progress().request_relation_leaves, 1);
    assert_eq!(run.progress().request_relation_blockers, 0);
    let before = f.counts();
    assert!(!f.step(&mut run).unwrap().recovered);
    assert_eq!(before, f.counts());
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
    assert_eq!(cold.request_relation_nodes, 257);
    assert_eq!(cold.request_relation_leaves, 1);
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(before, f.counts());
}
#[test]
fn reverse_stage_and_page_lost_ack_recover_original_before_root_loss_without_new_owner() {
    for page in [false, true] {
        let (f, _, _, _) = adapter_tests::occupied_fixture();
        let mut run = f.open();
        through_search(&f, &mut run);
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
        let record = serde_json::to_vec(&run.pending.as_ref().unwrap().record).unwrap();
        drop(gate);
        f.damage(
            "DELETE FROM commands WHERE command_id=?1",
            &run.manifest.root_command,
        );
        let before = f.counts();
        assert!(f.step(&mut run).unwrap().recovered);
        assert_eq!(run.record.as_ref().unwrap().command(), original);
        assert_eq!(
            serde_json::to_vec(run.record.as_ref().unwrap()).unwrap(),
            record
        );
        assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
        assert!(f.step(&mut run).is_err());
        assert_eq!(before, f.counts());
    }
}
