//! Real retained outer download worker; verifier unavailable, no transport.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
fn identity(
    f: &Fixture,
    activity: &Arc<NativeActivity>,
) -> crate::native_activity::release_update::Original {
    crate::native_activity::release_update::Original::retain(
        activity,
        Uuid::new_v4(),
        &f.runtime(),
        ArtifactStageStop::default(),
    )
    .unwrap()
}
fn finished(thread: &Mutex<ThreadState>) {
    let end = Instant::now() + Duration::from_secs(5);
    while !thread
        .lock()
        .unwrap()
        .original
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
fn joined_worker(thread: &Mutex<ThreadState>) {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if worker::observe(thread).unwrap().joined {
            return;
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
#[test]
fn collection_between_download_registration_and_start_refuses_without_transfer() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let identity = identity(&f, &activity);
    let original = crate::native_activity::release_download::Original::retain(
        &activity,
        Uuid::new_v4(),
        &f.runtime(),
        identity.slot(),
        ArtifactStageStop::default(),
    )
    .unwrap();
    let capture = activity.collect().unwrap();
    assert!(original.start().is_err());
    assert!(!original.slot().thread.lock().unwrap().attempted);
    assert!(original.slot().commands.lock().unwrap().is_none());
    assert_eq!(
        original.slot().inspect().unwrap().stage,
        DownloadStage::RecoveryRequired
    );
    assert_eq!(capture.observe().unwrap().entries().len(), 2);
}
#[test]
fn actual_download_handle_is_installed_before_latch_and_missing_identity_never_transfers() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let identity = identity(&f, &activity);
    let original = crate::native_activity::release_download::Original::retain(
        &activity,
        Uuid::new_v4(),
        &f.runtime(),
        identity.slot(),
        ArtifactStageStop::default(),
    )
    .unwrap();
    let slot = Arc::clone(original.slot());
    let observed = Arc::new(AtomicBool::new(false));
    let at_start = Arc::clone(&observed);
    let at_slot = Arc::clone(&slot);
    worker::START_HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |thread| {
            assert!(thread.attempted && thread.original.is_some());
            assert!(at_slot.status.lock().unwrap().receipt.is_none());
            assert!(!at_slot.identity.verification.lock().unwrap().attempted);
            at_start.store(true, Ordering::Release);
        }))
    });
    original.start().unwrap();
    finished(&slot.thread);
    joined_worker(&slot.thread);
    let view = slot.inspect().unwrap();
    assert!(observed.load(Ordering::Acquire) && view.original_thread_joined);
    assert_eq!(view.stage, DownloadStage::RecoveryRequired);
    assert!(view.receipt.is_none() && view.preparation.is_none());
    assert!(original.start().is_err());
}

struct OnExit(Option<Box<dyn FnOnce()>>);
impl Drop for OnExit {
    fn drop(&mut self) {
        if let Some(work) = self.0.take() {
            work();
        }
    }
}
thread_local! {static EXIT:std::cell::RefCell<Option<OnExit>>=const{std::cell::RefCell::new(None)};}
#[test]
fn download_join_releases_thread_and_outer_broker_during_actual_tls_teardown() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = Arc::new(ReleaseUpdateBroker::new(Arc::clone(&activity)));
    let identity = identity(&f, &activity);
    let original = crate::native_activity::release_download::Original::retain(
        &activity,
        broker.download_request,
        &f.runtime(),
        identity.slot(),
        broker.download_stop.clone(),
    )
    .unwrap();
    let slot = Arc::clone(original.slot());
    {
        let mut state = broker.download.lock().unwrap();
        state.attempted = true;
        state.original = Some(original);
    }
    let (entered, received) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let (exited, exit_observed) = mpsc::sync_channel(1);
    let weak = Arc::downgrade(&broker);
    let weak_slot = Arc::downgrade(&slot);
    let reentered = Arc::new(AtomicBool::new(false));
    let at_exit = Arc::clone(&reentered);
    let handle = thread::spawn(move || {
        EXIT.with_borrow_mut(|exit| {
            *exit = Some(OnExit(Some(Box::new(move || {
                let _ = entered.send(());
                let released = wait.recv_timeout(Duration::from_secs(5)).is_ok();
                let broker = weak.upgrade().unwrap();
                let slot = weak_slot.upgrade().unwrap();
                let broker_free = broker.download.try_lock().is_ok();
                let thread_free = slot.thread.try_lock().is_ok();
                at_exit.store(
                    released && broker_free && thread_free && broker.inspect_download().is_ok(),
                    Ordering::Release,
                );
                let _ = exited.send(());
            }))))
        });
    });
    {
        let mut state = slot.thread.lock().unwrap();
        state.attempted = true;
        state.original = Some(handle);
    }
    received.recv_timeout(Duration::from_secs(5)).unwrap();
    finished(&slot.thread);
    let inspect = Arc::clone(&broker);
    let (response, received) = mpsc::sync_channel(1);
    let observing = thread::spawn(move || {
        let _ = response.send(inspect.inspect_download());
    });
    // Status must return while the actual OS thread is still inside TLS cleanup.
    let pending = received.recv_timeout(Duration::from_secs(5));
    let broker_free = broker.download.try_lock().is_ok();
    let thread_free = slot.thread.try_lock().is_ok();
    let held = slot.thread.lock().unwrap();
    let custody =
        held.joining && held.join_owner.is_some() && held.join_observer.is_some() && !held.joined;
    drop(held);
    let stopped = broker.stop_download(broker.download_request).unwrap();
    assert!(!stopped.original_thread_joined && !stopped.installation_available);
    release.send(()).unwrap();
    exit_observed.recv_timeout(Duration::from_secs(5)).unwrap();
    observing.join().unwrap();
    let pending = pending
        .expect("status blocked on original TLS teardown")
        .unwrap();
    assert!(!pending.original_thread_joined);
    assert!(custody && broker_free && thread_free && reentered.load(Ordering::Acquire));
    joined_worker(&slot.thread);
    assert!(broker.inspect_download().unwrap().original_thread_joined);
}
