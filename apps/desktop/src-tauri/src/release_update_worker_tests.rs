//! Actual original outer workers and inert/denied production verification only.
//! No tool/app/source bundle is inspected, downloaded, copied or installed.
use super::*;
use crate::native_activity::resources::tests::Fixture;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};
fn identity(f: &Fixture, activity: &Arc<NativeActivity>) -> Original {
    Original::retain(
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
        thread::yield_now();
    }
}
#[test]
fn collection_between_identity_registration_and_start_refuses_without_verification() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let original = identity(&f, &activity);
    let capture = activity.collect().unwrap();
    assert!(original.start().is_err());
    assert!(!original.slot().thread.lock().unwrap().attempted);
    assert!(!original.slot().verification.lock().unwrap().attempted);
    assert_eq!(
        original.slot().inspect().unwrap().stage,
        Stage::RecoveryRequired
    );
    assert_eq!(capture.observe().unwrap().entries().len(), 1);
}
#[test]
fn actual_identity_handle_is_installed_before_latch_and_verification() {
    assert!(!InstalledIdentityVerifier::production_publisher_provisioned());
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let original = identity(&f, &activity);
    let slot = Arc::clone(original.slot());
    let observed = Arc::new(AtomicBool::new(false));
    let at_start = Arc::clone(&observed);
    let at_slot = Arc::clone(&slot);
    START_HOOK.with_borrow_mut(|hook| {
        *hook = Some(Box::new(move |thread| {
            assert!(thread.attempted && thread.original.is_some() && !thread.joined);
            assert!(!at_slot.verification.lock().unwrap().attempted);
            at_start.store(true, Ordering::Release);
        }))
    });
    original.start().unwrap();
    finished(&slot.thread);
    assert!(slot.inspect().unwrap().original_thread_joined);
    assert!(observed.load(Ordering::Acquire));
    assert!(original.start().is_err());
    assert_eq!(slot.inspect().unwrap().stage, Stage::PublisherUnprovisioned);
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
fn identity_join_releases_thread_and_broker_mutexes_during_actual_tls_teardown() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let broker = Arc::new(ReleaseUpdateBroker::new(activity));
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
                let broker_free = broker.state.try_lock().is_ok();
                let thread_free = slot.thread.try_lock().is_ok();
                at_exit.store(
                    broker_free && thread_free && broker.inspect().is_ok(),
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
    let joining = thread::spawn(move || inspect.inspect());
    let end = Instant::now() + Duration::from_secs(5);
    while !slot.thread.try_lock().is_ok_and(|state| state.joining) {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    let broker_free = broker.state.try_lock().is_ok();
    let thread_free = slot.thread.try_lock().is_ok();
    release.send(()).unwrap();
    assert!(joining.join().unwrap().unwrap().original_thread_joined);
    assert!(broker_free && thread_free && reentered.load(Ordering::Acquire));
}
#[test]
fn lost_or_inflight_join_never_infers_completed_original() {
    let state = Mutex::new(ThreadState {
        attempted: true,
        joining: true,
        ..ThreadState::default()
    });
    let view = observe(&state).unwrap();
    assert!(view.attempted && !view.present && !view.joined);
    assert!(state.lock().unwrap().joining);
    let state = Mutex::new(ThreadState {
        attempted: true,
        ..ThreadState::default()
    });
    let view = observe(&state).unwrap();
    assert!(view.attempted && !view.present && !view.joined);
}
