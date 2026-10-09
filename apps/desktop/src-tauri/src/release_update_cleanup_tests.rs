//! Actual retained desktop slots with no production publisher/tool activity.
//! Child cleanup behavior is covered by the native disposable-process fixtures.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use std::sync::mpsc;

fn retained(f: &Fixture) -> (Arc<ReleaseUpdateBroker>, Arc<RetainedIdentity>) {
    let broker = Arc::new(ReleaseUpdateBroker::new(NativeActivity::new()));
    let original = Original::retain(
        &broker.activity,
        broker.request,
        &f.runtime(),
        broker.stop.clone(),
    )
    .unwrap();
    let slot = Arc::clone(original.slot());
    {
        let mut state = broker.state.lock().unwrap();
        state.attempted = true;
        state.original = Some(original);
    }
    (broker, slot)
}

#[test]
fn repeated_stop_keeps_same_original_without_constructing_missing_verifier_or_worker() {
    let f = Fixture::new();
    let (broker, slot) = retained(&f);
    for _ in 0..3 {
        let status = broker.cancel(broker.request).unwrap();
        assert_eq!(status.request_id, slot.request);
        assert_eq!(status.stage, Stage::StoppedRecoveryRequired);
        assert!(!status.activity_settled && !status.installation_available);
        assert!(!status.original_thread_joined);
        assert!(status.observation.is_none());
        assert!(Arc::ptr_eq(
            broker
                .state
                .lock()
                .unwrap()
                .original
                .as_ref()
                .unwrap()
                .slot(),
            &slot
        ));
        let verification = slot.verification.lock().unwrap();
        assert!(!verification.attempted && verification.original.is_none());
        drop(verification);
        let thread = slot.thread.lock().unwrap();
        assert!(!thread.attempted && thread.original.is_none() && !thread.joined);
    }
    assert!(slot.stop.is_cancelled());
    assert!(slot.matches_sources(&f.service, &f.session, &f.blobs));
}

#[test]
fn cleanup_request_never_waits_for_verifier_status_or_thread_mutex() {
    let f = Fixture::new();
    let (broker, slot) = retained(&f);
    let verification = slot.verification.lock().unwrap();
    let status = slot.status.lock().unwrap();
    let thread = slot.thread.lock().unwrap();
    let (send, receive) = mpsc::sync_channel(1);
    let original = Arc::clone(&broker);
    let caller = std::thread::spawn(move || {
        let _ = send.send(original.cancel(original.request));
    });
    let response = receive.recv_timeout(Duration::from_secs(5));
    // Release every original lock and join even if responsiveness failed.
    drop(thread);
    drop(status);
    drop(verification);
    caller.join().unwrap();
    let response = response.unwrap().unwrap();
    assert_eq!(response.stage, Stage::StoppedRecoveryRequired);
    assert!(!response.activity_settled && !response.original_thread_joined);
    assert!(slot.stop.is_cancelled());
    assert!(slot.verification.lock().unwrap().original.is_none());
    assert!(!slot.thread.lock().unwrap().attempted);
    assert!(Arc::ptr_eq(
        broker
            .state
            .lock()
            .unwrap()
            .original
            .as_ref()
            .unwrap()
            .slot(),
        &slot
    ));
}

#[test]
fn poisoned_missing_verifier_stays_negative_and_cannot_remint_cleanup_work() {
    let f = Fixture::new();
    let (broker, slot) = retained(&f);
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _held = slot.verification.lock().unwrap();
        panic!("fixture lost original verifier handoff");
    }));
    for _ in 0..2 {
        let response = broker.cancel(broker.request).unwrap();
        assert_eq!(response.stage, Stage::StoppedRecoveryRequired);
        assert!(!response.activity_settled && !response.installation_available);
    }
    assert!(slot.verification.is_poisoned());
    assert!(slot
        .verification
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .original
        .is_none());
    assert!(!slot.thread.lock().unwrap().attempted);
    assert!(slot.stop.is_cancelled());
}
