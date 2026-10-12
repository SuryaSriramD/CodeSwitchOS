use super::*;
use commit_engine::execution_receipts::census_range::blob_owners;
fn publish(f: &Fixture, name: &str, reference: &BlobRef) {
    let mut projects = vec![f.project.to_string(), Uuid::new_v4().to_string()];
    projects.sort();
    let owner = InventoryAttribution {
        ownership: InventoryOwnership {
            application: false,
            projects,
        },
        resources: vec![InventoryResource::blob(reference)],
    };
    f.store
        .commit_with_inventory(
            name,
            0,
            name,
            &json!({"body":reference}),
            &[NewEvent::new(
                f.project.to_string(),
                "blobFixture",
                json!({"body":reference}),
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
fn with_blobs(f: &Fixture, run: &mut ArchiveSourceCensusRun) -> Result<ArchiveSourceCensusStep> {
    let gate = f.store.dispatch_guard()?;
    f.store
        .step_archive_source_census_with_blobs(&gate, run, &f.blobs)
}
fn requests(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..20000 {
        if run.progress().phase == ArchiveSourceCensusPhase::RequestRelationsCollected {
            return;
        }
        with_blobs(f, run).unwrap();
    }
    panic!("bounded fixture did not finish request relations")
}
#[test]
fn actual_driver_pages_physical_entries_and_shared_positive_owners_without_cleanup_authority() {
    let f = Fixture::new(0);
    let shared = f.blobs.put(b"retained shared content").unwrap();
    let orphan = f
        .blobs
        .put(b"unattributed content remains protected")
        .unwrap();
    publish(&f, "blob-owner-one", &shared);
    publish(&f, "blob-owner-two", &shared);
    std::fs::write(
        f.dir.path().join("blobs/unknown-file"),
        b"unknown physical entry",
    )
    .unwrap();
    let mut run = f.open();
    requests(&f, &mut run);
    let old = serde_json::to_vec(run.record.as_ref().unwrap()).unwrap();
    let mut value: Value = serde_json::from_slice(&old).unwrap();
    assert!(value.get("files").is_none());
    value["files"] = Value::Null;
    value["filePage"] = Value::Null;
    assert_eq!(
        serde_json::to_vec(&serde_json::from_value::<Record>(value).unwrap()).unwrap(),
        old
    );
    with_blobs(&f, &mut run).unwrap();
    assert_eq!(
        run.progress().phase,
        ArchiveSourceCensusPhase::CollectingPhysicalEntries
    );
    let mut entries = 0;
    let mut owners = 0;
    let mut unresolved = 0;
    let mut pages = 0;
    for _ in 0..64 {
        if run.progress().phase == ArchiveSourceCensusPhase::PhysicalEntriesCollected {
            break;
        }
        let revision = run.progress().revision;
        with_blobs(&f, &mut run).unwrap();
        assert_eq!(run.progress().revision, revision + 1);
        let page = serde_json::to_value(&run.record.as_ref().unwrap().file_page).unwrap();
        match page["fact"]["kind"].as_str().unwrap() {
            "entry" => entries += 1,
            "owner" => {
                owners += 1;
                assert_eq!(page["fact"]["fact"]["authenticated"], true);
                assert_eq!(
                    page["fact"]["fact"]["ownership"]["projects"]
                        .as_array()
                        .unwrap()
                        .len(),
                    2
                );
            }
            "ownershipUnresolved" => unresolved += 1,
            "end" => assert_eq!(
                run.progress().phase,
                ArchiveSourceCensusPhase::PhysicalEntriesCollected
            ),
            other => panic!("unexpected physical observation: {other}"),
        }
        pages += 1;
    }
    assert_eq!((entries, owners, unresolved, pages), (3, 6, 3, 13));
    let progress = run.progress();
    assert_eq!(
        progress.phase,
        ArchiveSourceCensusPhase::PhysicalEntriesCollected
    );
    assert_eq!(progress.physical_entries, 3);
    assert_eq!(progress.authenticated_physical_entries, 2);
    assert_eq!(progress.unattributed_physical_entries, 2);
    assert_eq!(progress.physical_owner_facts, 6);
    let before = f.counts();
    assert!(!with_blobs(&f, &mut run).unwrap().recovered);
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
    assert_eq!(cold.physical_entries, 3);
    assert_eq!(cold.physical_owner_facts, 6);
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
    assert_eq!(f.counts(), before);
    assert_eq!(
        f.blobs.get(&orphan).unwrap(),
        b"unattributed content remains protected"
    );
    assert_eq!(
        std::fs::read_dir(f.dir.path().join("blobs"))
            .unwrap()
            .count(),
        3
    );
}
#[test]
fn physical_intent_and_entry_lost_ack_recover_the_original_then_refuse_directory_drift() {
    for page in [false, true] {
        let f = Fixture::new(0);
        f.blobs.put(b"original physical entry").unwrap();
        let mut run = f.open();
        requests(&f, &mut run);
        if page {
            with_blobs(&f, &mut run).unwrap();
        }
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_source_census_with_blobs_observed(&gate, &mut run, Some(&f.blobs), |boundary| {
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
        f.blobs.put(b"intervening extra entry").unwrap();
        let before = f.counts();
        assert!(with_blobs(&f, &mut run).unwrap().recovered);
        assert_eq!(run.record.as_ref().unwrap().command(), original);
        assert_eq!(
            serde_json::to_vec(run.record.as_ref().unwrap()).unwrap(),
            record
        );
        assert_eq!(f.counts(), before);
        assert!(with_blobs(&f, &mut run).is_err());
        assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
        assert_eq!(f.counts(), before);
        assert_eq!(
            std::fs::read_dir(f.dir.path().join("blobs"))
                .unwrap()
                .count(),
            2
        );
    }
}
#[test]
fn indexed_owner_pages_require_exact_reference_and_private_original_proof() {
    for corruption in 0..3 {
        let f = Fixture::new(0);
        let body = f.blobs.put(b"original indexed owner").unwrap();
        publish(&f, "blob-owner-proof", &body);
        f.store
            .commit_with_inventory(
                "blob-owner-tail",
                0,
                "blob-owner-tail",
                &json!({"tail":true}),
                &[],
                &[],
                &[],
                &CommitInventory::project(&f.project.to_string(), 0),
            )
            .unwrap();
        let before = f.counts();
        let mut after = None;
        let mut owners = 0;
        for _ in 0..8 {
            let c = f.store.lock().unwrap();
            let mut budget = proof::Budget::new();
            let Some(fact) =
                blob_owners::next(&c, &KEY, &body, after.as_ref(), &mut |n| budget.add(n)).unwrap()
            else {
                break;
            };
            assert!(fact.authenticated);
            after = Some(fact.cursor);
            owners += 1;
        }
        assert_eq!(owners, 3);
        assert_eq!(f.counts(), before);
        if corruption == 0 {
            let private = format!(
                "execution-continuity:footprint:v1:{}",
                hex::encode(Sha256::digest(b"blob-owner-proof"))
            );
            f.damage("DELETE FROM commands WHERE command_id=?1", &private);
        } else {
            let c = f.store.lock().unwrap();
            if corruption == 1 {
                assert_eq!(c.execute("UPDATE data_inventory_references SET reference_json='{}' WHERE resource_kind='blob' AND resource_id=?1 AND record_kind='command'", [&body.hash]).unwrap(), 1);
            } else {
                assert_eq!(c.execute("UPDATE data_inventory_records SET ownership_json='{}' WHERE record_kind='command' AND record_id=?1", ["blob-owner-proof"]).unwrap(), 1);
            }
        }
        let before = f.counts();
        let c = f.store.lock().unwrap();
        assert!(blob_owners::next(&c, &KEY, &body, None, &mut |_| Ok(())).is_err());
        drop(c);
        assert_eq!(f.counts(), before);
    }
}
