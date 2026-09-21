use super::*;
#[test]
fn selection_read_permit_refuses_parallel_reads_and_releases_on_owner_drop() {
    let lane = Arc::new(AtomicBool::new(false));
    let first = ReadPermit::acquire(Arc::clone(&lane)).unwrap();
    assert!(ReadPermit::acquire(Arc::clone(&lane)).is_err());
    drop(first);
    assert!(ReadPermit::acquire(Arc::clone(&lane)).is_ok());
}
#[test]
fn abandoned_async_waiter_retains_original_blocking_worker_permit_and_app_lock() {
    use fs2::FileExt;
    use std::{fs::File, sync::mpsc, time::Duration};
    let lane = Arc::new(AtomicBool::new(false));
    let permit = ReadPermit::acquire(Arc::clone(&lane)).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("application.lock");
    let original = File::create(&path).unwrap();
    original.try_lock_exclusive().unwrap();
    let application_lock = original.try_clone().unwrap();
    drop(original);
    let contender = File::open(&path).unwrap();
    let (entered, entered_rx) = mpsc::sync_channel(1);
    let (finish, finish_rx) = mpsc::sync_channel(1);
    let (ended, ended_rx) = mpsc::sync_channel(1);
    // Use the same real runtime primitive and ownership transfer as the IPC.
    // No service/provider call is simulated or claimed by this lifetime test.
    let worker = tauri::async_runtime::spawn_blocking(move || {
        let original_permit = permit;
        let original_lock = application_lock;
        entered.send(()).unwrap();
        finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(original_lock);
        drop(original_permit);
        ended.send(()).unwrap();
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    drop(worker);
    assert!(ReadPermit::acquire(Arc::clone(&lane)).is_err());
    assert!(contender.try_lock_exclusive().is_err());
    finish.send(()).unwrap();
    ended_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(ReadPermit::acquire(lane).is_ok());
    contender.try_lock_exclusive().unwrap();
}
#[test]
fn selection_wire_rejects_authority_fields_and_oversized_page_before_read() {
    let original = serde_json::json!({"selection":{"expectedProjectId":uuid::Uuid::new_v4(),"expectedSelectionRevision":1,"expectedTeamId":uuid::Uuid::new_v4()},"expectedTeamRevision":1,"cursor":null,"limit":16});
    let request: SupervisorReviewSelectionRequest =
        serde_json::from_value(original.clone()).unwrap();
    assert!(request.validate_shape().is_ok());
    let mut extra = original.clone();
    extra["actor"] = serde_json::json!("user");
    assert!(serde_json::from_value::<SupervisorReviewSelectionRequest>(extra).is_err());
    let mut oversized = original;
    oversized["limit"] = serde_json::json!(17);
    assert!(
        serde_json::from_value::<SupervisorReviewSelectionRequest>(oversized)
            .unwrap()
            .validate_shape()
            .is_err()
    );
}
