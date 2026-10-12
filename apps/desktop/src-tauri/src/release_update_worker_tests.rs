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
    joined_worker(&slot.thread);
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
                let broker_free = broker.state.try_lock().is_ok();
                let thread_free = slot.thread.try_lock().is_ok();
                at_exit.store(
                    released && broker_free && thread_free && broker.inspect().is_ok(),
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
        let _ = response.send(inspect.inspect());
    });
    // Status must return while the actual OS thread is still inside TLS cleanup.
    let pending = received.recv_timeout(Duration::from_secs(5));
    let broker_free = broker.state.try_lock().is_ok();
    let thread_free = slot.thread.try_lock().is_ok();
    let held = slot.thread.lock().unwrap();
    let custody =
        held.joining && held.join_owner.is_some() && held.join_observer.is_some() && !held.joined;
    drop(held);
    let stopped = broker.cancel(broker.request).unwrap();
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
    assert!(broker.inspect().unwrap().original_thread_joined);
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

#[test]
fn actual_join_outcome_survives_metadata_contention_without_second_observer() {
    let (entered, received) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let cleanup_released = Arc::new(AtomicBool::new(false));
    let cleanup = Arc::clone(&cleanup_released);
    let original = thread::spawn(move || {
        EXIT.with_borrow_mut(|exit| {
            *exit = Some(OnExit(Some(Box::new(move || {
                let _ = entered.send(());
                cleanup.store(
                    wait.recv_timeout(Duration::from_secs(5)).is_ok(),
                    Ordering::Release,
                );
            }))));
        });
    });
    let state = Mutex::new(ThreadState {
        attempted: true,
        original: Some(original),
        ..ThreadState::default()
    });
    received.recv_timeout(Duration::from_secs(5)).unwrap();
    finished(&state);
    let initial = observe(&state).unwrap();
    assert!(initial.present && !initial.joined && !initial.failed);
    let held = state.lock().unwrap();
    let owner = Arc::clone(held.join_owner.as_ref().unwrap());
    assert!(held.join_observer.is_some());
    release.send(()).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while owner.outcome.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    assert_eq!(owner.outcome.load(Ordering::Acquire), 1);
    assert!(cleanup_released.load(Ordering::Acquire));
    assert!(!held.joined && held.joining);
    assert!(observe(&state).is_err()); // No mutex wait or second join.
    drop(held);
    joined_worker(&state);
    let held = state.lock().unwrap();
    assert!(held.joined && !held.joining && !held.failed);
    assert!(held.original.is_none() && held.join_observer.is_none());
    assert!(Arc::ptr_eq(held.join_owner.as_ref().unwrap(), &owner));
    drop(held);
    for _ in 0..3 {
        assert!(observe(&state).unwrap().joined);
    }
}
