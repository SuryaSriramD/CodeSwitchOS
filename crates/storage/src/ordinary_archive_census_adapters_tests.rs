use super::*;
use commit_engine::execution_receipts::census_range::surfaces as reads;

fn start(f: &Fixture, run: &mut ArchiveSourceCensusRun) {
    for _ in 0..512 {
        if run.progress().phase == ArchiveSourceCensusPhase::CollectingCommandSurfaces {
            return;
        }
        f.step(run).unwrap();
    }
    panic!("fixture did not reach command adapters");
}
fn all(f: &Fixture, run: &mut ArchiveSourceCensusRun) -> Vec<Value> {
    start(f, run);
    let mut facts = vec![];
    for _ in 0..4096 {
        if run.progress().phase == ArchiveSourceCensusPhase::CommandSurfacesCollected {
            return facts;
        }
        f.step(run).unwrap();
        let page = serde_json::to_value(&run.record.as_ref().unwrap().surface_page).unwrap();
        facts.extend(
            page.get("following")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|item| item.get("adapter").is_some())
                .cloned(),
        );
        if page.get("adapter").is_some() {
            facts.push(page);
        }
    }
    panic!("fixture did not finish command adapters");
}
fn by_command<'a>(pages: &'a [Value], command: &str) -> &'a Value {
    let digest = hex::encode(Sha256::digest(command.as_bytes()));
    &pages
        .iter()
        .find(|p| p["fact"]["locatorDigest"] == digest)
        .unwrap()["adapter"]["detail"]
}
#[test]
fn actual_pages_keep_narrow_exclusions_frozen_sources_controls_and_pending_joins_separate() {
    let f = Fixture::new(0);
    f.store
        .commit(
            "ordinary-setting",
            0,
            "plain-setting",
            &json!({"enabled":true}),
            &[],
        )
        .unwrap();
    let update = ProjectionUpdate {
        key: "ordinary.archive.v1.future-private-relation".into(),
        expected_revision: 0,
        value: json!({"v":1}),
    };
    let owner = application();
    f.store
        .commit_with_inventory(
            "setting-with-companion",
            0,
            "archive-companion",
            &json!({"v":1}),
            &[],
            std::slice::from_ref(&update),
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner.clone(),
                companions: [(update.key.clone(), owner.clone())].into_iter().collect(),
                events: vec![],
            },
        )
        .unwrap();
    f.store
        .commit_with_inventory(
            "setting-with-event",
            0,
            "archive-event",
            &json!({"v":1}),
            &[NewEvent::new(
                f.project.to_string(),
                "ordinary.archive.publication.v1",
                json!({"v":1}),
            )],
            &[],
            &[],
            &CommitInventory {
                primary: owner.clone(),
                command: owner.clone(),
                companions: Default::default(),
                events: vec![owner],
            },
        )
        .unwrap();
    let mut run = f.open();
    let pages = all(&f, &mut run);
    assert_eq!(
        by_command(&pages, "plain-setting"),
        "noArchiveWritesOrPublicationEvent"
    );
    assert_eq!(by_command(&pages, "archive-companion"), "pending");
    assert_eq!(by_command(&pages, "archive-event"), "pending");
    assert_eq!(
        by_command(&pages, "census-source-original")["frozenSource"]["namespace"],
        "journal"
    );
    assert_eq!(
        by_command(&pages, "census-source-original")["frozenSource"]["revision"],
        1
    );
    assert!(pages
        .iter()
        .any(|p| p["adapter"]["detail"].get("censusControl").is_some()));
    assert!(run.progress().command_surface_blockers >= 2);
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
        cold.command_surface_blockers,
        run.progress().command_surface_blockers
    );
    assert_eq!(before, f.counts());
    assert!(publication::activation(&f.store.lock().unwrap()).is_err());
}
#[test]
fn archive_namespace_selects_native_decoder_and_cannot_bless_a_synthetic_recipe() {
    for family in ["census-run", "blob-intent", "mutation-blob-intent"] {
        let f = Fixture::new(0);
        let name = format!(
            "ordinary.archive.v1.{family}.{}.{}",
            Uuid::new_v4(),
            Uuid::new_v4()
        );
        f.store
            .commit_with_inventory(
                &name,
                0,
                "not-a-native-recipe",
                &json!({"format":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: application(),
                    command: application(),
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        let mut run = f.open();
        start(&f, &mut run);
        let mut refused = false;
        for _ in 0..4096 {
            let before = f.counts();
            match f.step(&mut run) {
                Ok(_) => assert_ne!(
                    run.progress().phase,
                    ArchiveSourceCensusPhase::CommandSurfacesCollected
                ),
                Err(_) => {
                    assert_eq!(before, f.counts());
                    refused = true;
                    break;
                }
            }
        }
        assert!(refused, "synthetic {family} recipe was not refused");
    }
}
#[test]
fn adapter_original_rechecks_same_cut_identity_private_witness_and_every_read_budget() {
    let f = Fixture::new(0);
    f.store
        .commit(
            "bounded-adapter",
            0,
            "bounded-adapter",
            &json!({"value":1}),
            &[],
        )
        .unwrap();
    let c = f.store.lock().unwrap();
    let cut = reads::capture(&c, &KEY, &mut |_| Ok(())).unwrap();
    let mut cursor = cut.initial();
    let target = hex::encode(Sha256::digest("bounded-adapter"));
    let selected = loop {
        let (next, fact) = reads::read_one(&c, &KEY, &cut, &cursor, &mut |_| Ok(())).unwrap();
        cursor = next;
        if let Some(fact) = fact {
            let value = serde_json::to_value(&fact).unwrap();
            if value["surface"] == "command" && value["locatorDigest"] == target {
                break fact;
            }
        }
        assert!(!cursor.complete());
    };
    let mut bytes = 0;
    let first = selected
        .adapter_original(&c, &KEY, &cut, &mut |n| {
            bytes += n;
            Ok(())
        })
        .unwrap()
        .unwrap();
    assert!(!first.concerns_archive);
    assert_eq!(first.command, "bounded-adapter");
    assert!(bytes > 0);
    let mut remaining = bytes;
    let mut charge = |n| {
        remaining = remaining.checked_sub(n).ok_or(Error::InvalidInput)?;
        Ok(())
    };
    assert!(selected
        .adapter_original(&c, &KEY, &cut, &mut charge)
        .unwrap()
        .is_some());
    assert!(selected
        .adapter_original(&c, &KEY, &cut, &mut charge)
        .is_err());
    assert!(selected
        .adapter_original(&c, &[7; 32], &cut, &mut |_| Ok(()))
        .is_err());
    drop(c);
    let private = format!(
        "execution-continuity:footprint:v1:{}",
        hex::encode(Sha256::digest("bounded-adapter"))
    );
    f.damage("DELETE FROM commands WHERE command_id=?1", &private);
    let c = f.store.lock().unwrap();
    assert!(selected
        .adapter_original(&c, &KEY, &cut, &mut |_| Ok(()))
        .is_err());
}

#[test]
fn typed_page_lost_ack_recovers_original_before_source_loss_and_never_resumes_writes() {
    let f = Fixture::new(0);
    let mut run = f.open();
    start(&f, &mut run);
    let mut selected = false;
    for _ in 0..4096 {
        let candidate = {
            let c = f.store.lock().unwrap();
            let mut b = proof::Budget::new();
            surfaces::next(&c, &KEY, &run, &mut b).unwrap().unwrap()
        };
        let page = serde_json::to_value(&candidate.surface_page).unwrap();
        if std::iter::once(&page)
            .chain(
                page.get("following")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .any(|item| item["adapter"]["detail"].get("frozenSource").is_some())
        {
            selected = true;
            break;
        }
        f.step(&mut run).unwrap();
    }
    assert!(selected);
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
    let page = serde_json::to_value(&run.pending.as_ref().unwrap().record.surface_page).unwrap();
    drop(gate);
    f.damage(
        "DELETE FROM commands WHERE command_id=?1",
        "census-source-original",
    );
    let before = f.counts();
    let recovered = f.step(&mut run).unwrap();
    assert!(recovered.recovered);
    assert_eq!(run.record.as_ref().unwrap().command(), original);
    assert_eq!(
        serde_json::to_value(&run.record.as_ref().unwrap().surface_page).unwrap(),
        page
    );
    assert_eq!(run.progress().phase, ArchiveSourceCensusPhase::Interrupted);
    assert!(f.step(&mut run).is_err());
    assert_eq!(before, f.counts());
}

#[test]
fn legacy_adapter_omission_keeps_exact_bytes_and_cannot_resume_as_current_coverage() {
    let f = Fixture::new(0);
    let mut run = f.open();
    start(&f, &mut run);
    let mut legacy = serde_json::to_value(run.record.as_ref().unwrap()).unwrap();
    legacy["surfaces"]
        .as_object_mut()
        .unwrap()
        .remove("adapterFormat");
    let legacy_bytes = serde_json::to_vec(&legacy).unwrap();
    let decoded: Record = serde_json::from_value(legacy).unwrap();
    decoded.validate().unwrap();
    assert_eq!(
        serde_json::to_vec(&serde_json::to_value(&decoded).unwrap()).unwrap(),
        legacy_bytes
    );
    run.record = Some(decoded);
    let before = f.counts();
    let c = f.store.lock().unwrap();
    let mut b = proof::Budget::new();
    assert!(matches!(
        surfaces::next(&c, &KEY, &run, &mut b),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    drop(c);
    assert_eq!(before, f.counts());
}

pub(super) fn occupied_fixture() -> (Fixture, Uuid, Uuid, Uuid) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    let project = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let turn = Uuid::new_v4();
    let request = Uuid::new_v4();
    store.commit(SourceNamespace::Journal.key(),0,"census-source-original",&json!({"conversations":[{"id":conversation,"projectId":project,"title":"Original","updatedAt":1,"turns":[{"id":turn,"commandId":request,"phase":"completed","prompt":"original"}]}]}),&[]).unwrap();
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
    let f = Fixture {
        dir,
        store,
        blobs,
        project,
    };
    (f, request, project, turn)
}
#[test]
fn actual_frozen_request_page_joins_original_to_captured_global_claim_root() {
    let (f, request, project, turn) = occupied_fixture();
    let mut run = f.open();
    let pages = all(&f, &mut run);
    let requests: Vec<_> = pages
        .iter()
        .filter_map(|p| p["adapter"]["detail"].get("occupiedRequest"))
        .collect();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["identity"]["requestId"], request.to_string());
    assert_eq!(requests[0]["identity"]["projectId"], project.to_string());
    assert_eq!(requests[0]["identity"]["turnId"], turn.to_string());
    assert_eq!(requests[0]["publicationDigest"], Value::Null);
    assert!(requests[0]["rootDigest"].as_str().is_some_and(hash));
    assert!(
        run.progress().command_surface_blockers > 0,
        "one positive join is not global request coverage"
    );
}
