//! Disposable native resource fixtures. Production trust is absent; these never
//! inspect an app, spawn a tool, access an account, back up or install anything.
use super::*;
use crate::native_activity::{resources::tests::Fixture, Family, State};
use std::time::Instant;

fn joined(broker: &ReleaseUpdateBroker) -> Status {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let status = broker.inspect().unwrap();
        if status.original_thread_joined {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "original verification worker did not join"
        );
        thread::yield_now();
    }
}
#[test]
fn setup_native_uuid_and_foreign_stop_do_not_create_activity_or_authority() {
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let before = broker.inspect().unwrap();
    assert!(!before.request_id.is_nil());
    assert_eq!(before.stage, Stage::NotStarted);
    assert!(broker.cancel(Uuid::new_v4()).is_err());
    assert!(!broker.stop.is_cancelled());
    assert_eq!(broker.inspect().unwrap().request_id, before.request_id);
    let capture = activity.collect().unwrap();
    assert!(capture.observe().unwrap().entries().is_empty());
    assert!(
        !before.activity_settled && !before.download_available && !before.installation_available
    );
}
#[test]
fn default_publisher_refusal_joins_original_thread_but_never_retires_or_restarts_scope() {
    assert!(!InstalledIdentityVerifier::production_publisher_provisioned());
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let runtime = fixture.runtime();
    let first = broker.begin(&runtime).unwrap();
    let final_status = joined(&broker);
    assert_eq!(final_status.stage, Stage::PublisherUnprovisioned);
    assert!(final_status.observation.is_none());
    let slot = Arc::clone(
        broker
            .state
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .slot(),
    );
    assert!(slot.verification.lock().unwrap().attempted);
    assert!(slot.verification.lock().unwrap().original.is_none());
    for _ in 0..3 {
        let duplicate = broker.begin(&runtime).unwrap();
        assert_eq!(duplicate.request_id, first.request_id);
        assert!(duplicate.original_thread_joined);
        assert_eq!(duplicate.stage, Stage::PublisherUnprovisioned);
    }
    let capture = activity.collect().unwrap();
    let observation = capture.observe().unwrap();
    assert_eq!(observation.entries().len(), 1);
    assert_eq!(observation.entries()[0].family, Family::ReleaseIdentity);
    assert_eq!(observation.entries()[0].state, State::Held);
    assert!(observation.entries()[0].attempted);
    assert!(!observation.missing_coverage().is_empty());
    assert!(
        !final_status.activity_settled
            && !final_status.download_available
            && !final_status.installation_available
    );
}
#[test]
fn collection_refuses_before_accessing_poisoned_runtime_and_lost_start_cannot_remint() {
    let fixture = Fixture::new();
    let runtime = fixture.runtime();
    let activity = NativeActivity::new();
    let capture = activity.collect().unwrap();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _guard = runtime.lock().unwrap();
        panic!("fixture native runtime unavailable");
    }));
    assert!(broker.begin(&runtime).is_err());
    assert!(capture.observe().unwrap().entries().is_empty());
    assert_eq!(broker.inspect().unwrap().stage, Stage::RecoveryRequired);
    capture.reopen().unwrap();
    assert_eq!(
        broker.begin(&fixture.runtime()).unwrap().stage,
        Stage::RecoveryRequired
    );
    assert!(activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}
#[test]
fn dropped_controller_keeps_same_native_slot_in_ledger_and_another_uuid_cannot_bypass() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    broker.begin(&fixture.runtime()).unwrap();
    joined(&broker);
    let original_id = broker.request;
    let retained = Arc::downgrade(
        broker
            .state
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .slot(),
    );
    drop(broker);
    let slot = retained
        .upgrade()
        .expect("ledger keeps original physical/native owners");
    assert_eq!(slot.request_id(), original_id);
    assert!(slot.stop.is_cancelled());
    let replacement = ReleaseUpdateBroker::new(Arc::clone(&activity));
    assert_ne!(replacement.request, original_id);
    assert!(replacement.begin(&fixture.runtime()).is_err());
    let capture = activity.collect().unwrap();
    let observed = capture.observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
    assert_eq!(observed.entries()[0].original, original_id);
    assert_eq!(observed.entries()[0].state, State::LostRecoveryRequired);
    drop(observed);
    drop(capture);
    drop(replacement);
    drop(slot);
    drop(activity);
    assert!(
        retained.upgrade().is_none(),
        "no slot/ledger reference cycle"
    );
}
fn retained(fixture: &Fixture, activity: &Arc<NativeActivity>) -> Original {
    Original::retain(
        activity,
        Uuid::new_v4(),
        &fixture.runtime(),
        ArtifactStageStop::default(),
    )
    .unwrap()
}
#[test]
fn terminal_metadata_without_original_thread_never_substitutes_for_join_or_restarts() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let original = retained(&fixture, &activity);
    let slot = original.slot();
    slot.thread.lock().unwrap().attempted = true; // Lost native enqueue acknowledgment.
    slot.report(Stage::VerifiedAwaitingRollout, None);
    let status = slot.inspect().unwrap();
    assert_eq!(status.stage, Stage::RecoveryRequired);
    assert!(!status.original_thread_joined);
    assert!(slot.start().is_err());
    assert!(slot.verification.lock().unwrap().original.is_none());
}
#[test]
fn actual_worker_panic_is_joined_but_poison_keeps_original_slot_and_no_positive_view() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let original = retained(&fixture, &activity);
    let slot = original.slot();
    let weak = Arc::downgrade(slot);
    {
        let mut state = slot.thread.lock().unwrap();
        state.attempted = true;
        state.original = Some(thread::spawn(move || {
            let slot = weak.upgrade().unwrap();
            let _panic_stop = PanicStop(Arc::downgrade(&slot));
            let _guard = slot.verification.lock().unwrap();
            panic!("fixture lost worker");
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let status = slot.inspect().unwrap();
        if status.original_thread_joined {
            assert_eq!(status.stage, Stage::RecoveryRequired);
            assert!(status.observation.is_none());
            break;
        }
        assert!(Instant::now() < deadline);
        thread::yield_now();
    }
    assert!(slot.verification.is_poisoned());
    assert!(slot.stop.is_cancelled());
    assert!(slot.start().is_err());
    let observed = activity.collect().unwrap().observe().unwrap();
    assert_eq!(observed.entries().len(), 1);
}
#[test]
fn original_stop_is_available_before_worker_setup_and_never_changes_request_identity() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = ReleaseUpdateBroker::new(Arc::clone(&activity));
    let request = broker.request;
    broker.cancel(request).unwrap();
    broker.begin(&fixture.runtime()).unwrap();
    let status = joined(&broker);
    assert_eq!(status.request_id, request);
    assert_eq!(status.stage, Stage::StoppedRecoveryRequired);
    assert!(status.observation.is_none());
    let state = broker.state.lock().unwrap();
    assert!(
        !state
            .original
            .as_ref()
            .unwrap()
            .slot()
            .verification
            .lock()
            .unwrap()
            .attempted
    );
}

#[test]
fn stop_acknowledges_while_original_begin_waits_on_locked_runtime() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let broker = Arc::new(ReleaseUpdateBroker::new(Arc::clone(&activity)));
    let runtime = fixture.runtime();
    let locked_runtime = runtime.lock().unwrap();
    let original = Arc::clone(&broker);
    let original_runtime = Arc::clone(&runtime);
    let start = thread::spawn(move || original.begin(&original_runtime));
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if matches!(broker.state.try_lock(), Err(TryLockError::WouldBlock)) {
            break;
        }
        assert!(Instant::now() < deadline, "original begin never entered");
        thread::yield_now();
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let original = Arc::clone(&broker);
    let cancel = thread::spawn(move || {
        sender.send(original.cancel(original.request)).unwrap();
    });
    let requested = receiver.recv_timeout(Duration::from_secs(3));
    // Always release and join the actual blocked caller, including when testing
    // a regression. No fixture thread is abandoned on an assertion failure.
    drop(locked_runtime);
    start.join().unwrap().unwrap();
    cancel.join().unwrap();
    let requested = requested
        .expect("Stop waited for original runtime extraction")
        .unwrap();
    assert_eq!(requested.request_id, broker.request);
    assert_eq!(requested.stage, Stage::StoppedRecoveryRequired);
    assert!(!requested.original_thread_joined);
    assert!(requested.observation.is_none());
    assert!(!requested.activity_settled && !requested.installation_available);
    let final_status = joined(&broker);
    assert_eq!(final_status.stage, Stage::StoppedRecoveryRequired);
    let state = broker.state.lock().unwrap();
    assert!(
        !state
            .original
            .as_ref()
            .unwrap()
            .slot()
            .verification
            .lock()
            .unwrap()
            .attempted
    );
    let captured = activity.collect().unwrap().observe().unwrap();
    assert_eq!(captured.entries().len(), 1);
    assert_eq!(captured.entries()[0].state, State::Held);
}
