use super::super::driver::*;
use super::*;
fn open(f: &Fixture) -> ArchiveDomainBackfillRun {
    let gate = f.store.dispatch_guard().unwrap();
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
    f.store
        .step_archive_domain_backfill_run(&gate, &f.blobs, run, |_, _, _, _, _| Ok(true))
}
#[test]
fn original_manifest_and_witnesses_resume_without_new_claim_or_republication() {
    let f = Fixture::new();
    let mut run = open(&f);
    let epoch = run.progress().epoch;
    let manifest = run.progress().manifest_digest.clone();
    let before = f.counts();
    let first = step(&f, &mut run).unwrap();
    assert_eq!(first.progress.visited_records, 1);
    assert_eq!(first.progress.witnessed_records, 1);
    assert!(!first.receipt.unwrap().receipt.duplicate);
    assert_eq!(f.counts(), (before.0 + 6, before.1, before.2));
    let after = f.counts();
    let mut resumed = open(&f);
    assert_eq!(resumed.progress().epoch, epoch);
    assert_eq!(resumed.progress().manifest_digest, manifest);
    let gate = f.store.dispatch_guard().unwrap();
    let receipt = f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut resumed, |_, _, _, _, _| {
            panic!("completed fixed witness is receipt-only")
        })
        .unwrap();
    assert!(receipt.receipt.unwrap().receipt.duplicate);
    assert_eq!(f.counts(), after);
}
#[test]
fn callback_blocked_is_explicit_and_fresh_historical_scan_can_retry_same_origin() {
    let f = Fixture::new();
    let mut run = open(&f);
    let before = f.counts();
    let gate = f.store.dispatch_guard().unwrap();
    let result = f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut run, |_, _, _, _, _| Ok(false))
        .unwrap();
    assert_eq!(result.progress.phase, ArchiveDomainBackfillPhase::Blocked);
    assert_eq!(result.progress.blocked_records, 1);
    assert_eq!(result.progress.witnessed_records, 0);
    assert!(result.receipt.is_none());
    assert_eq!(f.counts(), before);
    drop(gate);
    let mut resumed = open(&f);
    assert_eq!(resumed.progress().epoch, run.progress().epoch);
    assert!(
        !step(&f, &mut resumed)
            .unwrap()
            .receipt
            .unwrap()
            .receipt
            .duplicate
    );
}
#[test]
fn unrelated_local_or_external_commit_interrupts_instead_of_rebinding_snapshot() {
    for external in [false, true] {
        let f = Fixture::new();
        let mut run = open(&f);
        let other;
        let writer = if external {
            other = Store::open(f._dir.path().join("backfill.db"), &KEY).unwrap();
            &other
        } else {
            &f.store
        };
        writer
            .commit(
                "unrelated.driver.fixture",
                0,
                "unrelated-driver",
                &json!({"change":true}),
                &[],
            )
            .unwrap();
        let before = f.counts();
        assert!(step(&f, &mut run).is_err());
        assert_eq!(
            run.progress().phase,
            ArchiveDomainBackfillPhase::Interrupted
        );
        assert_eq!(run.progress().visited_records, 0);
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn exact_rolled_back_attempt_can_retry_without_reopening_legacy_source() {
    for point in [
        observation::CommitBoundary::ProjectionStaged,
        observation::CommitBoundary::BeforeCommit,
    ] {
        let f = Fixture::new();
        let mut run = open(&f);
        let before = f.counts();
        let gate = f.store.dispatch_guard().unwrap();
        assert!(f
            .store
            .step_domain_backfill_observed(
                &gate,
                &f.blobs,
                &mut run,
                |_, _, _, _, _| Ok(true),
                |seen| if seen == point {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            )
            .is_err());
        assert_eq!(f.counts(), before);
        drop(gate);
        assert!(
            !step(&f, &mut run)
                .unwrap()
                .receipt
                .unwrap()
                .receipt
                .duplicate
        );
        assert_eq!(run.progress().witnessed_records, 1);
    }
}
#[test]
fn lost_ack_keeps_pending_receipt_and_never_reexecutes_callback() {
    let f = Fixture::new();
    let mut run = open(&f);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_domain_backfill_observed(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| Ok(true),
            |seen| if seen == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        )
        .is_err());
    assert_eq!(run.progress().visited_records, 0);
    let before = f.counts();
    let result = f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut run, |_, _, _, _, _| {
            panic!("original receipt only")
        })
        .unwrap();
    assert!(result.receipt.unwrap().receipt.duplicate);
    assert_eq!(run.progress().visited_records, 1);
    assert_eq!(f.counts(), before);
}
#[test]
fn lost_ack_then_private_loss_recovers_original_but_interrupts_remaining_pass() {
    let f = Fixture::new();
    let intent = f.intent();
    let identity = intent.identity().clone();
    let mut run = open(&f);
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_domain_backfill_observed(
            &gate,
            &f.blobs,
            &mut run,
            |_, _, _, _, _| Ok(true),
            |seen| if seen == observation::CommitBoundary::Committed {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        )
        .is_err());
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [intent.prepared.origin.source_key()],
        )
        .unwrap();
    }
    let before = f.counts();
    let result = f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut run, |_, _, _, _, _| {
            panic!("original receipt only")
        })
        .unwrap();
    assert!(result.receipt.unwrap().receipt.duplicate);
    assert_eq!(
        result.progress.phase,
        ArchiveDomainBackfillPhase::Interrupted
    );
    assert_eq!(f.counts(), before);
    assert!(matches!(
        f.store
            .read_archive_domain_origin_backfill_receipt(
                &gate,
                &identity,
                &ArchiveRequestDomain::SourceSettlement
            )
            .unwrap(),
        ArchiveRecordRead::Present(_)
    ));
    drop(gate);
    assert!(step(&f, &mut run).is_err());
    let reopened = Store::open(f._dir.path().join("backfill.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    assert!(matches!(
        reopened
            .read_archive_domain_origin_backfill_receipt(
                &gate,
                &identity,
                &ArchiveRequestDomain::SourceSettlement
            )
            .unwrap(),
        ArchiveRecordRead::Present(_)
    ));
    assert_eq!(f.counts(), before);
}
#[test]
fn absent_witness_is_recovery_and_missing_protected_original_is_an_error() {
    let f = Fixture::new();
    let intent = f.intent();
    let gate = f.store.dispatch_guard().unwrap();
    assert!(matches!(
        f.store
            .read_archive_domain_origin_backfill_receipt(
                &gate,
                intent.identity(),
                &ArchiveRequestDomain::SourceSettlement
            )
            .unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    drop(gate);
    let mut run = open(&f);
    step(&f, &mut run).unwrap();
    {
        let c = f.store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute(
            "DELETE FROM commands WHERE projection_key=?1",
            [intent.identity().request_key()],
        )
        .unwrap();
    }
    let gate = f.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .read_archive_domain_origin_backfill_receipt(
            &gate,
            intent.identity(),
            &ArchiveRequestDomain::SourceSettlement
        )
        .is_err());
}
#[test]
fn run_never_moves_to_another_store_or_dispatch_guard() {
    let f = Fixture::new();
    let mut run = open(&f);
    let other = Fixture::new();
    let gate = other.store.dispatch_guard().unwrap();
    assert!(f
        .store
        .step_archive_domain_backfill_run(&gate, &f.blobs, &mut run, |_, _, _, _, _| Ok(true))
        .is_err());
    assert!(other
        .store
        .step_archive_domain_backfill_run(&gate, &other.blobs, &mut run, |_, _, _, _, _| Ok(true))
        .is_err());
    assert_eq!(run.progress().visited_records, 0);
}

#[test]
fn multiple_domains_advance_only_known_own_transactions_without_reparsing_sources() {
    let f = Fixture::with_domains(3);
    let mut run = open(&f);
    assert_eq!(run.progress().total_records, 3);
    let manifest = run.progress().manifest_digest.clone();
    let epoch = run.progress().epoch;
    let mut originals = BTreeSet::new();
    for visited in 1..=3 {
        let result = step(&f, &mut run).unwrap();
        assert_eq!(result.progress.visited_records, visited);
        assert_eq!(result.progress.witnessed_records, visited);
        assert_eq!(result.progress.blocked_records, 0);
        assert_eq!(result.progress.manifest_digest, manifest);
        assert_eq!(result.progress.epoch, epoch);
        assert_eq!(
            result.progress.phase,
            if visited < 3 {
                ArchiveDomainBackfillPhase::Partial
            } else {
                ArchiveDomainBackfillPhase::CompleteHistoricalCoverage
            }
        );
        let receipt = result.receipt.unwrap();
        assert!(!receipt.receipt.duplicate);
        assert!(originals.insert(receipt.identity.request_id));
    }
    let before = f.counts();
    assert!(step(&f, &mut run).unwrap().receipt.is_none());
    assert_eq!(f.counts(), before);
    // A new process-owned pass authenticates the same frozen source identity;
    // durable completion comes from each original witness, not the old cursor.
    let mut resumed = open(&f);
    for _ in 0..3 {
        let receipt = step(&f, &mut resumed).unwrap().receipt.unwrap();
        assert!(receipt.receipt.duplicate);
        assert!(originals.remove(&receipt.identity.request_id));
    }
    assert!(originals.is_empty());
    assert_eq!(f.counts(), before);
}
