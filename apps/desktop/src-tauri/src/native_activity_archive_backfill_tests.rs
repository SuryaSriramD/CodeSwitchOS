//! Native ledger decisions use real temporary Store/Core/paired locks. The
//! progress descriptor here is synthetic and supplies no migration permission.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_storage::ordinary_archive::ArchiveDomainBackfillPhase;

fn progress(project: Uuid) -> ArchiveDomainBackfillProgress {
    ArchiveDomainBackfillProgress {
        epoch: Uuid::new_v4(),
        manifest_digest: "a".repeat(64),
        project_id: project,
        total_records: 1,
        visited_records: 0,
        witnessed_records: 0,
        blocked_records: 0,
        source_blockers: 0,
        phase: ArchiveDomainBackfillPhase::Partial,
    }
}
fn retain(
    f: &Fixture,
    ledger: &Arc<NativeActivity>,
    p: &ArchiveDomainBackfillProgress,
) -> Result<Original> {
    Original::retain(
        ledger,
        Scope::ArchiveBackfill {
            project: p.project_id,
            epoch: p.epoch,
            manifest_digest: p.manifest_digest.clone(),
        },
        &f.service,
        &f.session,
        &f.blobs,
        &f.lease,
    )
}
#[test]
fn native_backfill_collection_closes_admission_before_resource_binding() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let capture = ledger.collect().unwrap();
    let before = Arc::strong_count(&f.service);
    assert!(retain(&f, &ledger, &progress(Uuid::new_v4())).is_err());
    assert_eq!(Arc::strong_count(&f.service), before);
    assert!(capture.observe().unwrap().entries().is_empty());
}
#[test]
fn native_backfill_step_invalidates_observation_without_store_write_or_settlement() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let mut p = progress(Uuid::new_v4());
    let mut original = retain(&f, &ledger, &p).unwrap();
    let capture = ledger.collect().unwrap();
    let before = capture.observe().unwrap();
    let database = codeswitch_storage::Store::open(
        f.runtime()
            .lock()
            .unwrap()
            .application_directory
            .join("state.db"),
        &[71; 32],
    )
    .unwrap();
    let execution = database.load_projection("execution.authority.v1").unwrap();
    original.before_step(&p).unwrap();
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(
        database.load_projection("execution.authority.v1").unwrap(),
        execution
    );
    p.phase = ArchiveDomainBackfillPhase::CompleteHistoricalCoverage;
    p.visited_records = 1;
    p.witnessed_records = 1;
    original.verify(&p).unwrap();
    let current = capture.observe().unwrap();
    assert_eq!(current.entries()[0].state, State::Held);
    assert!(current.entries()[0].attempted);
    assert!(!current.missing_coverage().is_empty());
}
#[test]
fn native_backfill_descriptor_drift_and_replacement_resources_refuse_before_step() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let p = progress(Uuid::new_v4());
    let mut original = retain(&f, &ledger, &p).unwrap();
    let capture = ledger.collect().unwrap();
    for change in 0..3 {
        let mut changed = p.clone();
        match change {
            0 => changed.project_id = Uuid::new_v4(),
            1 => changed.epoch = Uuid::new_v4(),
            _ => changed.manifest_digest = "b".repeat(64),
        }
        let before = capture.observe().unwrap();
        assert!(original.before_step(&changed).is_err());
        capture.revalidate(&before).unwrap();
    }
    // Explicit private fixture corruption, never a production substitution API.
    let other_ledger = NativeActivity::new();
    let foreign = retain(&f, &other_ledger, &p).unwrap();
    ledger.lock().unwrap().resources.insert(
        (Family::ArchiveBackfill, p.project_id),
        Arc::clone(&foreign.resources),
    );
    assert!(original.before_step(&p).is_err());
}
#[test]
fn native_backfill_drop_retains_exact_resources_and_prevents_same_project_remint() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let p = progress(Uuid::new_v4());
    let original = retain(&f, &ledger, &p).unwrap();
    let held = Arc::downgrade(&original.resources);
    assert!(retain(&f, &ledger, &p).is_err());
    drop(original);
    assert!(held.upgrade().is_some());
    assert!(retain(&f, &ledger, &p).is_err());
    let mut other_epoch = p.clone();
    other_epoch.epoch = Uuid::new_v4();
    assert!(retain(&f, &ledger, &other_epoch).is_err());
    let capture = ledger.collect().unwrap();
    let observed = capture.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(observed.entries()[0].original, p.project_id);
    assert_eq!(observed.entries()[0].state, State::LostRecoveryRequired);
    assert!(observed
        .resources
        .values()
        .any(|r| Arc::ptr_eq(r, &held.upgrade().unwrap())));
}
#[test]
fn native_backfill_ticket_cannot_begin_without_exact_resource_binding() {
    let ledger = NativeActivity::new();
    let mut ticket = ledger
        .admit(Family::ArchiveBackfill, Uuid::new_v4())
        .unwrap();
    assert!(ticket.begin().is_err());
    let f = Fixture::new();
    let p = progress(ticket.original);
    assert!(ticket
        .bind_original(&f.service, &f.session, &f.blobs, &f.lease, Scope::Recovery)
        .is_err());
    ticket
        .bind_original(
            &f.service,
            &f.session,
            &f.blobs,
            &f.lease,
            Scope::ArchiveBackfill {
                project: p.project_id,
                epoch: p.epoch,
                manifest_digest: p.manifest_digest,
            },
        )
        .unwrap();
    ticket.begin().unwrap();
    assert!(ticket.begin().is_err());
}
