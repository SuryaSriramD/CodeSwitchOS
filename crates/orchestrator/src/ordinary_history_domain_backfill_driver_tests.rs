use super::*;
#[test]
fn native_driver_uses_original_resources_and_completed_fixed_witnesses_on_resume() {
    let f = Fixture::new();
    let mut run = f
        .service
        .open_ordinary_history_domain_backfill_run(&f.core, &f.blobs, f.project, validate)
        .unwrap();
    let epoch = run.progress().epoch;
    let first = run.step().unwrap();
    assert_eq!(first.progress.witnessed_records, 1);
    assert!(!first.receipt.unwrap().receipt.duplicate);
    let mut resumed = f
        .service
        .open_ordinary_history_domain_backfill_run(&f.core, &f.blobs, f.project, validate)
        .unwrap();
    assert_eq!(resumed.progress().epoch, epoch);
    assert!(resumed.step().unwrap().receipt.unwrap().receipt.duplicate);
}
#[test]
fn native_driver_rechecks_current_core_before_every_step() {
    let f = Fixture::new();
    let mut run = f
        .service
        .open_ordinary_history_domain_backfill_run(&f.core, &f.blobs, f.project, validate)
        .unwrap();
    f.service.begin_execution_lifecycle().unwrap();
    assert!(run.step().is_err());
    assert_eq!(run.progress().witnessed_records, 0);
}
#[test]
fn native_driver_records_failed_actual_validator_as_blocked_not_witnessed() {
    fn reject(_: &OrdinaryHistoryDomainBackfillSource<'_>) -> Result<()> {
        Err(invalid("unproven actual DTO"))
    }
    let f = Fixture::new();
    let mut run = f
        .service
        .open_ordinary_history_domain_backfill_run(&f.core, &f.blobs, f.project, reject)
        .unwrap();
    let result = run.step().unwrap();
    assert_eq!(result.progress.blocked_records, 1);
    assert_eq!(result.progress.witnessed_records, 0);
    assert!(result.receipt.is_none());
}
