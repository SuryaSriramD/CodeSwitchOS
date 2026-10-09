//! Actual original thread/ledger fixtures with disposable Store resources.
//! Empty production trust refuses before app reads, tool spawn or HTTP/DNS.
use super::*;
use crate::native_activity::{resources::tests::Fixture, Family, State};
use std::time::Instant;
fn identity_ready(broker: &ReleaseUpdateBroker, fixture: &Fixture) {
    assert!(!InstalledIdentityVerifier::production_publisher_provisioned());
    broker.begin(&fixture.runtime()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let value = broker.inspect().unwrap();
        if value.original_thread_joined {
            assert_eq!(value.stage, Stage::PublisherUnprovisioned);
            return;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
}
fn joined(broker: &ReleaseUpdateBroker) -> DownloadStatus {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let value = broker.inspect_download().unwrap();
        if value.original_thread_joined {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "original transfer worker did not join"
        );
        thread::yield_now();
    }
}
fn slot(broker: &ReleaseUpdateBroker) -> Arc<RetainedDownload> {
    Arc::clone(
        broker
            .download
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .slot(),
    )
}
#[test]
fn missing_verification_spends_one_original_download_without_runtime_or_activity() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let before = broker.inspect_download().unwrap();
    assert_eq!(before.stage, DownloadStage::NotStarted);
    assert!(broker.begin_download(&fixture.runtime()).is_err());
    let after = broker.begin_download(&fixture.runtime()).unwrap();
    assert_eq!(after.request_id, before.request_id);
    assert_eq!(after.stage, DownloadStage::RecoveryRequired);
    assert!(!after.original_thread_joined && !after.installation_available);
    assert!(activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}
#[test]
fn refused_actual_worker_joins_once_but_keeps_original_resources_and_no_transport_receipt() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    identity_ready(&broker, &fixture);
    let first = broker.begin_download(&fixture.runtime()).unwrap();
    let value = joined(&broker);
    assert_eq!(value.stage, DownloadStage::RecoveryRequired);
    assert!(value.receipt.is_none());
    assert!(!value.activity_settled && !value.installation_available);
    let original = slot(&broker);
    assert!(original.thread.lock().unwrap().attempted);
    assert!(original.start().is_err());
    for _ in 0..3 {
        let duplicate = broker.begin_download(&fixture.runtime()).unwrap();
        assert_eq!(duplicate.request_id, first.request_id);
        assert!(duplicate.original_thread_joined);
    }
    assert!(broker.recover_download(first.request_id).is_err());
    let capture = activity.collect().unwrap();
    let observed = capture.observe().unwrap();
    assert_eq!(observed.entries().len(), 2);
    let entry = observed
        .entries()
        .iter()
        .find(|entry| entry.family == Family::ReleaseDownload)
        .unwrap();
    assert_eq!(entry.state, State::Held);
    assert!(entry.attempted);
    assert_eq!(entry.original, first.request_id);
    assert!(!observed.missing_coverage().is_empty());
}
#[test]
fn collection_blocks_download_before_poisoned_runtime_and_does_not_remint_after_reopen() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    identity_ready(&broker, &fixture);
    let capture = activity.collect().unwrap();
    let runtime = fixture.runtime();
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = runtime.lock().unwrap();
        panic!("disposable poisoned runtime");
    }));
    assert!(broker.begin_download(&runtime).is_err());
    assert_eq!(capture.observe().unwrap().entries().len(), 1);
    capture.reopen().unwrap();
    assert_eq!(
        broker.begin_download(&fixture.runtime()).unwrap().stage,
        DownloadStage::RecoveryRequired
    );
    assert_eq!(
        activity
            .collect()
            .unwrap()
            .observe()
            .unwrap()
            .entries()
            .len(),
        1
    );
}
#[test]
fn foreign_resource_snapshot_cannot_bind_original_identity_to_a_new_download() {
    let fixture = Fixture::new();
    let foreign = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    identity_ready(&broker, &fixture);
    assert!(broker.begin_download(&foreign.runtime()).is_err());
    assert!(broker.download.lock().unwrap().original.is_none());
    let capture = activity.collect().unwrap();
    let observed = capture.observe().unwrap();
    let entry = observed
        .entries()
        .iter()
        .find(|entry| entry.family == Family::ReleaseDownload)
        .unwrap();
    assert!(!entry.attempted);
    assert_eq!(entry.state, State::LostRecoveryRequired);
}
#[test]
fn dropped_controller_keeps_original_download_and_has_no_ledger_resource_cycle() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    identity_ready(&broker, &fixture);
    broker.begin_download(&fixture.runtime()).unwrap();
    joined(&broker);
    let original = Arc::downgrade(&slot(&broker));
    let request = broker.download_request;
    drop(broker);
    let retained = original
        .upgrade()
        .expect("ledger must retain lost original");
    assert!(retained.stop.is_cancelled());
    assert_eq!(retained.request_id(), request);
    let identity = Arc::clone(&retained.identity);
    assert!(crate::native_activity::release_download::Original::retain(
        &activity,
        Uuid::new_v4(),
        &fixture.runtime(),
        &identity,
        ArtifactStageStop::default()
    )
    .is_err());
    drop(identity);
    drop(retained);
    drop(activity);
    assert!(original.upgrade().is_none());
}
#[test]
fn terminal_display_without_original_thread_cannot_restart_or_claim_join() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    identity_ready(&broker, &fixture);
    let identity = Arc::clone(
        broker
            .state
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .slot(),
    );
    let original = crate::native_activity::release_download::Original::retain(
        &activity,
        broker.download_request,
        &fixture.runtime(),
        &identity,
        broker.download_stop.clone(),
    )
    .unwrap();
    let retained = original.slot();
    retained.thread.lock().unwrap().attempted = true;
    retained.status.lock().unwrap().stage = DownloadStage::StagedAwaitingVerification;
    let value = retained.inspect().unwrap();
    assert_eq!(value.stage, DownloadStage::RecoveryRequired);
    assert!(!value.original_thread_joined && !value.activity_settled);
    assert!(retained.start().is_err());
}
#[test]
fn stop_is_original_only_and_remains_immediate_during_runtime_extraction() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = Arc::new(ReleaseUpdateBroker::new(Arc::clone(&activity)));
    identity_ready(&broker, &fixture);
    assert!(broker.stop_download(Uuid::new_v4()).is_err());
    assert!(!broker.download_stop.is_cancelled());
    let runtime = fixture.runtime();
    let locked_runtime = runtime.lock().unwrap();
    let begin_broker = Arc::clone(&broker);
    let begin_runtime = Arc::clone(&runtime);
    let begin = thread::spawn(move || begin_broker.begin_download(&begin_runtime));
    let deadline = Instant::now() + Duration::from_secs(3);
    while !matches!(broker.download.try_lock(), Err(TryLockError::WouldBlock)) {
        if Instant::now() >= deadline {
            break;
        }
        thread::yield_now();
    }
    let entered = matches!(broker.download.try_lock(), Err(TryLockError::WouldBlock));
    let (sender, receiver) = mpsc::channel();
    let stop_broker = Arc::clone(&broker);
    let stop = thread::spawn(move || {
        sender
            .send(stop_broker.stop_download(stop_broker.download_request))
            .unwrap()
    });
    let result = receiver.recv_timeout(Duration::from_secs(3));
    drop(locked_runtime); // Join both real callers even on regression failure.
    begin.join().unwrap().unwrap();
    stop.join().unwrap();
    assert!(entered, "original download begin never entered");
    let value = result
        .expect("Stop blocked behind runtime extraction")
        .unwrap();
    assert_eq!(value.request_id, broker.download_request);
    assert_eq!(value.stage, DownloadStage::StopRequested);
    assert!(value.receipt.is_none() && !value.original_thread_joined);
    assert_eq!(joined(&broker).stage, DownloadStage::StopRequested);
}
