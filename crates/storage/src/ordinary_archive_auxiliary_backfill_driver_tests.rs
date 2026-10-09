use super::*;
fn open(f: &Fixture) -> ArchiveDomainBackfillRun {
    let gate = f.store.dispatch_guard().unwrap();
    // Genuine inventoried metadata anchor; this storage-only fixture callback
    // does not claim an authenticated native owner or an empty activity domain.
    if f.store
        .load_projection("project.activity.commit-head.v1")
        .unwrap()
        .is_none()
    {
        let owner = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        let name = "project.activity.registry.v1";
        f.store
            .commit_with_inventory_with_dispatch(
                &gate,
                "project.activity.commit-head.v1",
                0,
                "aux-driver-activity",
                &json!({"registryRevision":1}),
                &[],
                &[ProjectionUpdate {
                    key: name.into(),
                    expected_revision: 0,
                    value: json!({"fixture":true}),
                }],
                &[],
                &CommitInventory {
                    primary: owner.clone(),
                    command: owner.clone(),
                    companions: BTreeMap::from([(name.into(), owner)]),
                    events: vec![],
                },
            )
            .unwrap();
    }
    let writers = f.store.observe_direct_chat_writer_keys(&gate).unwrap();
    let activity = f
        .store
        .authenticated_projection_from_latest_primary_with_dispatch(
            &gate,
            "project.activity.commit-head.v1",
            "project.activity.registry.v1",
        )
        .unwrap();
    f.store
        .open_archive_domain_backfill_run(&gate, &f.blobs, f.project, writers, activity)
        .unwrap()
}
fn step(f: &Fixture, run: &mut ArchiveDomainBackfillRun) -> Result<ArchiveDomainBackfillStep> {
    let gate = f.store.dispatch_guard()?;
    f.store.step_archive_domain_backfill_with_auxiliary(
        &gate,
        &f.blobs,
        run,
        |_, _, _, _, _| panic!("not a request-owned auxiliary"),
        |_| Ok(true),
    )
}
fn multiple() -> Fixture {
    let project = Uuid::new_v4();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let mut handoffs = serde_json::Map::new();
    for id in [a, b] {
        handoffs.insert(id.to_string(),json!({"id":id,"projectId":project,"sourceId":Uuid::new_v4(),"targetProvider":"claude","digest":"b".repeat(64),"verification":{"commandId":null},"commands":{},"activatedConversation":null}));
    }
    let first = json!({"conversations":[],"handoffs":handoffs,"failoverPolicies":{(project.to_string()):policy(&[(Uuid::new_v4(),false)])}});
    let mut last = first.clone();
    for id in [a, b] {
        last["handoffs"][id.to_string()]["commands"] =
            json!({(Uuid::new_v4().to_string()):"cancel"});
    }
    Fixture::sources(project, vec![first, last])
}
#[test]
fn original_pass_steps_three_auxiliaries_and_resume_uses_fixed_receipts_only() {
    let f = multiple();
    let mut run = open(&f);
    let before = f.count();
    let (epoch, manifest) = (run.progress().epoch, run.progress().manifest_digest.clone());
    assert_eq!(run.progress().total_records, 3);
    assert_eq!(run.progress().source_blockers, 0);
    for n in 1..=3 {
        let result = step(&f, &mut run).unwrap();
        assert!(result.receipt.is_none());
        assert!(!result.auxiliary_receipt.unwrap().receipt.duplicate);
        assert_eq!(result.progress.visited_records, n);
        assert_eq!(result.progress.witnessed_records, n);
        assert_eq!(result.progress.epoch, epoch);
        assert_eq!(result.progress.manifest_digest, manifest);
    }
    assert_eq!(
        run.progress().phase,
        ArchiveDomainBackfillPhase::CompleteHistoricalCoverage
    );
    assert_eq!(f.count(), before + 18);
    let count = f.count();
    let mut resumed = open(&f);
    let gate = f.store.dispatch_guard().unwrap();
    for _ in 0..3 {
        let result = f
            .store
            .step_archive_domain_backfill_with_auxiliary(
                &gate,
                &f.blobs,
                &mut resumed,
                |_, _, _, _, _| panic!("no request"),
                |_| panic!("receipt only"),
            )
            .unwrap();
        assert!(result.auxiliary_receipt.unwrap().receipt.duplicate);
    }
    assert_eq!(f.count(), count);
    assert!(f
        .store
        .read_archive_activation_with_dispatch(&gate)
        .unwrap()
        .is_none());
}
#[test]
fn old_request_only_callback_keeps_auxiliary_blocked_until_actual_validator_is_supplied() {
    let f = Fixture::new();
    let mut run = open(&f);
    let count = f.count();
    let gate = f.store.dispatch_guard().unwrap();
    let result = f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut run, |_, _, _, _, _| {
            panic!("no fake request")
        })
        .unwrap();
    assert_eq!(result.progress.phase, ArchiveDomainBackfillPhase::Blocked);
    assert_eq!(result.progress.blocked_records, 1);
    assert_eq!(result.progress.witnessed_records, 0);
    assert!(result.receipt.is_none() && result.auxiliary_receipt.is_none());
    assert_eq!(f.count(), count);
    drop(gate);
    let mut resumed = open(&f);
    assert!(
        !step(&f, &mut resumed)
            .unwrap()
            .auxiliary_receipt
            .unwrap()
            .receipt
            .duplicate
    );
}
#[test]
fn own_confirmed_rollback_preserves_same_attempt_without_census_rebuild() {
    for fault in [
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
    ] {
        let f = Fixture::new();
        let mut run = open(&f);
        let count = f.count();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_domain_backfill_with_auxiliary_observed(
                &gate,
                &f.blobs,
                &mut run,
                |_, _, _, _, _| Ok(false),
                |_| Ok(true),
                |seen| if seen == fault {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        assert_eq!(f.count(), count);
        assert_eq!(run.progress().visited_records, 0);
        drop(gate);
        let result = step(&f, &mut run).unwrap();
        assert!(!result.auxiliary_receipt.unwrap().receipt.duplicate);
        assert_eq!(f.count(), count + 6);
    }
}
#[test]
fn lost_reply_retains_original_pending_receipt_without_second_callback_or_writes() {
    let f = Fixture::new();
    let mut run = open(&f);
    let gate = f.store.dispatch_guard().unwrap();
    let mut calls = 0;
    assert!(f
        .store
        .step_domain_backfill_with_auxiliary_observed(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| Ok(false),
            |_| {
                calls += 1;
                Ok(true)
            },
            |seen| if seen == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        )
        .is_err());
    assert_eq!(calls, 1);
    assert_eq!(run.progress().visited_records, 0);
    let count = f.count();
    let result = f
        .store
        .step_archive_domain_backfill_with_auxiliary(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| panic!("no request"),
            |_| panic!("original only"),
        )
        .unwrap();
    assert!(result.auxiliary_receipt.unwrap().receipt.duplicate);
    assert_eq!(f.count(), count);
    assert_eq!(
        run.progress().phase,
        ArchiveDomainBackfillPhase::CompleteHistoricalCoverage
    );
}
#[test]
fn lost_reply_then_private_loss_returns_receipt_but_interrupts_remaining_original_pass() {
    let f = multiple();
    let mut run = open(&f);
    let intent = f.intent();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_domain_backfill_with_auxiliary_observed(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| Ok(false),
            |_| Ok(true),
            |seen| if seen == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        )
        .is_err());
    f.store
        .lock()
        .unwrap()
        .execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [intent.origin.source_key()],
        )
        .unwrap();
    let count = f.count();
    let result = f
        .store
        .step_archive_domain_backfill_with_auxiliary(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| panic!("no request"),
            |_| panic!("receipt before sources"),
        )
        .unwrap();
    assert!(result.auxiliary_receipt.unwrap().receipt.duplicate);
    assert_eq!(
        result.progress.phase,
        ArchiveDomainBackfillPhase::Interrupted
    );
    assert_eq!(f.count(), count);
    drop(gate);
    assert!(step(&f, &mut run).is_err());
    assert_eq!(f.count(), count);
}
#[test]
fn unrelated_local_or_external_write_never_becomes_the_next_original_stamp() {
    for external in [false, true] {
        let f = multiple();
        let mut run = open(&f);
        step(&f, &mut run).unwrap();
        let other;
        let writer = if external {
            other = Store::open(f.dir.path().join("aux.db"), &KEY).unwrap();
            &other
        } else {
            &f.store
        };
        writer
            .commit(
                "unrelated.aux-driver",
                0,
                "unrelated-aux-driver",
                &json!({"changed":true}),
                &[],
            )
            .unwrap();
        let count = f.count();
        assert!(step(&f, &mut run).is_err());
        assert_eq!(
            run.progress().phase,
            ArchiveDomainBackfillPhase::Interrupted
        );
        assert_eq!(run.progress().visited_records, 1);
        assert_eq!(f.count(), count);
    }
}
#[test]
fn missing_selected_body_or_foreign_dispatch_cannot_advance_a_cached_pass() {
    let f = Fixture::new();
    let mut run = open(&f);
    let intent = f.intent();
    let body = &intent.census.records()[intent.index].record().body;
    std::fs::remove_file(
        f.dir
            .path()
            .join("blobs")
            .join(format!("{}.blob", body.hash)),
    )
    .unwrap();
    let count = f.count();
    assert!(step(&f, &mut run).is_err());
    assert_eq!(run.progress().visited_records, 0);
    assert_eq!(f.count(), count);
    let other = Fixture::new();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_archive_domain_backfill_with_auxiliary(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| Ok(true),
            |_| Ok(true)
        )
        .is_err());
}
