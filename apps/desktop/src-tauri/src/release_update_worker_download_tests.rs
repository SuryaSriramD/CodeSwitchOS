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
    let weak = Arc::downgrade(&broker);
    let weak_slot = Arc::downgrade(&slot);
    let reentered = Arc::new(AtomicBool::new(false));
    let at_exit = Arc::clone(&reentered);
    let handle = thread::spawn(move || {
        EXIT.with_borrow_mut(|exit| {
            *exit = Some(OnExit(Some(Box::new(move || {
                let _ = entered.send(());
                let _ = wait.recv_timeout(Duration::from_secs(5));
                let broker = weak.upgrade().unwrap();
                let slot = weak_slot.upgrade().unwrap();
                let broker_free = broker.download.try_lock().is_ok();
                let thread_free = slot.thread.try_lock().is_ok();
                at_exit.store(
                    broker_free && thread_free && broker.inspect_download().is_ok(),
                    Ordering::Release,
                );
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
    let joining = thread::spawn(move || inspect.inspect_download());
    let end = Instant::now() + Duration::from_secs(5);
    while !slot.thread.try_lock().is_ok_and(|state| state.joining) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    let broker_free = broker.download.try_lock().is_ok();
    let thread_free = slot.thread.try_lock().is_ok();
    release.send(()).unwrap();
    assert!(joining.join().unwrap().unwrap().original_thread_joined);
    assert!(broker_free && thread_free && reentered.load(Ordering::Acquire));
}
