use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::integration_candidate::ApplicationReviewRequest;
use std::{
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};
fn request() -> Request {
    Request::fixture(
        crate::integration_candidates::ReviewReadRequest {
            request: ApplicationReviewRequest {
                command_id: Uuid::new_v4(),
                project_id: Uuid::new_v4(),
                candidate_id: Uuid::new_v4(),
                expected_revision: 1,
                expected_merge_digest: "a".repeat(64),
            },
            read_id: Uuid::new_v4(),
        },
        crate::integration_candidates::ReadKind::Inspect,
        None,
        None,
    )
}
fn fresh(activity: &Arc<NativeActivity>, request: Request) -> Arc<Task> {
    match admit(activity, request).unwrap() {
        Admission::New(task) => task,
        _ => panic!("not fresh"),
    }
}
fn joined(task: &Task) -> TaskView {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.observe(true) {
            if view.joined.is_some() {
                return view;
            }
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
}
#[test]
fn original_registration_precedes_resources_and_absent_followup_cannot_remint() {
    let activity = NativeActivity::new();
    let r = request();
    let task = fresh(&activity, r.clone());
    assert!(task.resources().is_err());
    cancel(&activity, r.original()).unwrap();
    assert!(task.stop.is_cancelled());
    assert!(matches!(
        admit(&activity, r.clone()).unwrap(),
        Admission::Existing(_)
    ));
    let mut changed = r.original().clone();
    changed.request.project_id = Uuid::new_v4();
    assert!(admit(
        &activity,
        Request::fixture(
            changed,
            crate::integration_candidates::ReadKind::Inspect,
            None,
            None
        )
    )
    .is_err());
    assert!(admit(
        &activity,
        Request::fixture(
            r.original().clone(),
            crate::integration_candidates::ReadKind::Open,
            None,
            None
        )
    )
    .is_err());
    activity
        .inner
        .lock()
        .unwrap()
        .candidate_reads
        .remove(&task.key());
    assert!(admit(&activity, task.request.clone()).is_err());
}
#[test]
fn actual_worker_handle_precedes_callback_and_lost_reply_keeps_original() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let r = request();
    let task = fresh(&activity, r.clone());
    task.bind(&runtime).unwrap();
    let (send, recv) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let observed = Arc::downgrade(&task);
    task.spawn(move || {
        let task = observed.upgrade().unwrap();
        assert!(task.state.lock().unwrap().handle.is_some());
        send.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        (Ok(()), None)
    })
    .unwrap();
    drop(task.reply());
    recv.recv_timeout(Duration::from_secs(3)).unwrap();
    let duplicate = match admit(&activity, r).unwrap() {
        Admission::Existing(t) => t,
        _ => panic!("reminted"),
    };
    assert!(Arc::ptr_eq(&duplicate, &task));
    let collection = activity.collect().unwrap();
    assert!(admit(&activity, request()).is_err());
    release.send(()).unwrap();
    let view = joined(&task);
    assert!(!view.heavy_resources_shed);
    assert!(task.resources().is_ok());
    assert_eq!(
        collection
            .observe_candidate_reads()
            .unwrap()
            .owners()
            .count(),
        1
    );
}
#[test]
fn collection_after_binding_refuses_actual_callback_and_keeps_original_resources() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = fresh(&activity, request());
    task.bind(&runtime).unwrap();
    let _collection = activity.collect().unwrap();
    let called = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&called);
    assert!(task
        .spawn(move || {
            count.fetch_add(1, Ordering::SeqCst);
            (Ok(()), None)
        })
        .is_err());
    assert_eq!(called.load(Ordering::SeqCst), 0);
    assert!(task.resources().is_ok());
}
#[test]
fn stop_does_not_need_runtime_broker_or_poisoned_ledger_status() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let r = request();
    let task = fresh(&activity, r.clone());
    task.bind(&runtime).unwrap();
    let _runtime = runtime.lock().unwrap();
    let broken = Arc::clone(&activity);
    assert!(std::thread::spawn(move || {
        let _guard = broken.inner.lock().unwrap();
        panic!("fixture poison");
    })
    .join()
    .is_err());
    assert!(cancel(&activity, r.original()).unwrap());
    assert!(task.stop.is_cancelled());
    assert!(admit(&activity, r).is_err());
}
#[test]
fn source_replacement_refuses_before_callback_and_never_rebinds() {
    for kind in 0..4 {
        let f = Fixture::new();
        let other = Fixture::new();
        let runtime = f.runtime();
        let activity = NativeActivity::new();
        let task = fresh(&activity, request());
        task.bind(&runtime).unwrap();
        {
            let mut r = runtime.lock().unwrap();
            match kind {
                0 => r.service = Arc::clone(&other.service),
                1 => r.execution_session = Arc::clone(&other.session),
                2 => r.blobs = Arc::clone(&other.blobs),
                _ => r._application_lock = other.lease.try_clone().unwrap(),
            }
        }
        let called = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&called);
        task.spawn(move || {
            observed.store(true, Ordering::Release);
            (Ok(()), None)
        })
        .unwrap();
        assert_eq!(joined(&task).joined, Some(true));
        let mut reply = Box::pin(task.reply());
        assert!(matches!(
            reply.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(_))
        ));
        assert!(!called.load(Ordering::Acquire));
        assert!(task.bind(&runtime).is_err());
        assert!(task.resources().is_ok());
    }
}
#[test]
fn panic_is_recovery_even_after_actual_join_and_never_a_completion_marker() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = fresh(&activity, request());
    task.bind(&runtime).unwrap();
    task.spawn(|| panic!("original failed")).unwrap();
    let view = joined(&task);
    assert!(view.returned);
    assert!(!view.heavy_resources_shed);
    assert!(task.resources().is_ok());
    assert!(task.spawn(|| (Ok(()), None)).is_err());
}
#[test]
fn active_owner_bound_counts_unbound_unknown_and_no_second_registration() {
    let activity = NativeActivity::new();
    for _ in 0..ACTIVE_LIMIT {
        fresh(&activity, request());
    }
    assert!(admit(&activity, request()).is_err());
    assert_eq!(
        activity.inner.lock().unwrap().candidate_reads.len(),
        ACTIVE_LIMIT
    );
}
fn assert_tls_observation_during_original_join(hold_state: bool) {
    struct OnExit {
        original: Weak<Task>,
        entered: mpsc::SyncSender<()>,
        release: mpsc::Receiver<()>,
        observed: mpsc::SyncSender<Result<TaskView>>,
        end: Instant,
    }
    impl Drop for OnExit {
        fn drop(&mut self) {
            // A TLS panic aborts the whole test process. Preserve the exact
            // single observation result for assertion on the owning test.
            let result = (|| {
                self.entered.send(()).map_err(|_| UNAVAILABLE.to_string())?;
                self.release
                    .recv_timeout(self.end.saturating_duration_since(Instant::now()))
                    .map_err(|_| UNAVAILABLE.to_string())?;
                if Instant::now() >= self.end {
                    return Err(UNAVAILABLE.to_string());
                }
                self.original.upgrade().ok_or(UNAVAILABLE)?.observe(false)
            })();
            // This one-result buffer cannot block. Dropping the test receiver
            // on failure must not cause a second panic in thread destruction.
            let _ = self.observed.send(result);
        }
    }
    thread_local! {static EXIT: std::cell::RefCell<Option<OnExit>>=const{std::cell::RefCell::new(None)};}
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = fresh(&activity, request());
    task.bind(&runtime).unwrap();
    let original = Arc::downgrade(&task);
    let (entered, entered_rx) = mpsc::sync_channel(1);
    let (release, release_rx) = mpsc::sync_channel(1);
    let (observed, observed_rx) = mpsc::sync_channel(1);
    let end = Instant::now() + Duration::from_secs(5);
    task.spawn(move || {
        EXIT.with_borrow_mut(|v| {
            *v = Some(OnExit {
                original,
                entered,
                release: release_rx,
                observed,
                end,
            })
        });
        let _timer = codeswitch_workspace::ReviewDeadline::new(
            Instant::now() + Duration::from_secs(30),
            VolumeCancellation::default(),
            None,
        )
        .unwrap();
        (Ok(()), None)
    })
    .unwrap();
    entered_rx
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .unwrap();
    assert!(Instant::now() < end);
    // This task joins synchronously in observe(true), so retain one observer
    // while the owning test controls the original worker's TLS destructor.
    // Scoped ownership joins the fixture observer even if readiness, TLS or
    // deadline assertions unwind. TLS still has the same absolute deadline,
    // and local state guards unwind before scope cleanup can wait for it.
    std::thread::scope(|scope| {
        let original = Arc::clone(&task);
        let (completed, completed_rx) = mpsc::sync_channel(1);
        let observer = scope.spawn(move || {
            let result: Result<TaskView> = (|| loop {
                if Instant::now() >= end {
                    return Err(UNAVAILABLE.to_string());
                }
                if let Ok(view) = original.observe(true) {
                    if view.joined.is_some() && view.original_timers_joined {
                        if Instant::now() >= end {
                            return Err(UNAVAILABLE.to_string());
                        }
                        return Ok(view);
                    }
                }
                std::thread::yield_now();
            })();
            let _ = completed.send(result);
        });
        loop {
            let joining = task
                .state
                .try_lock()
                .map(|state| state.joining && state.handle.is_none() && state.joined.is_none())
                .unwrap_or(false);
            assert!(Instant::now() < end);
            if joining {
                break;
            }
            std::thread::yield_now();
        }
        // The original join must not retain either production lock. Release this
        // temporary ledger guard before the one TLS observation, whose ledger
        // acquisition is blocking. Only the state mutex is held in the refusal
        // control because that acquisition is explicitly nonblocking.
        assert!(activity.inner.try_lock().is_ok());
        let state = hold_state.then(|| task.state.try_lock().unwrap());
        release.send(()).unwrap();
        let observed = observed_rx.recv_timeout(end.saturating_duration_since(Instant::now()));
        drop(state);
        let completed = completed_rx.recv_timeout(end.saturating_duration_since(Instant::now()));
        // Join the retained fixture observer after its single result, before
        // asserting the result of the original worker's TLS observation.
        let result = completed.unwrap();
        observer.join().unwrap();
        assert!(Instant::now() < end);
        let view = result.unwrap();
        if hold_state {
            assert_eq!(observed.unwrap(), Err(UNAVAILABLE.to_string()));
        } else {
            observed.unwrap().unwrap();
        }
        assert_eq!(view.joined, Some(true));
        assert!(view.original_timers_joined);
        // No fixed read-completion marker: timers/resources stay retained even when
        // their threads ended. A generic return cannot shed this owner.
        assert!(task.resources().is_ok());
    });
    assert!(Instant::now() < end);
}

#[test]
fn worker_and_timer_join_happen_outside_task_and_ledger_locks() {
    assert_tls_observation_during_original_join(false);
}

#[test]
fn original_tls_observation_reports_fixture_contention_without_panicking() {
    assert_tls_observation_during_original_join(true);
}

#[test]
fn orphan_entry_remains_a_collection_blocker_and_no_resource_cycle_survives() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = fresh(&activity, request());
    task.bind(&runtime).unwrap();
    let weak = Arc::downgrade(&task);
    let key = task.key();
    drop(task);
    let retained = activity
        .inner
        .lock()
        .unwrap()
        .candidate_reads
        .remove(&key)
        .unwrap();
    assert!(activity
        .collect()
        .unwrap()
        .observe_candidate_reads()
        .is_err());
    drop(retained);
    drop(activity);
    assert!(weak.upgrade().is_none());
}

#[test]
fn replaced_and_dropped_original_reply_wakers_reenter_after_locks_are_released() {
    struct WakeOwner {
        task: Weak<Task>,
        owner: Weak<NativeActivity>,
        dropped: Arc<AtomicUsize>,
        unlocked: Arc<std::sync::atomic::AtomicBool>,
        awakened: Arc<AtomicUsize>,
    }
    impl std::task::Wake for WakeOwner {
        fn wake(self: Arc<Self>) {
            self.awakened.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl Drop for WakeOwner {
        fn drop(&mut self) {
            let task = self.task.upgrade().unwrap();
            let owner = self.owner.upgrade().unwrap();
            if task.state.try_lock().is_err() || owner.inner.try_lock().is_err() {
                self.unlocked.store(false, Ordering::SeqCst);
            }
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let task = fresh(&activity, request());
    task.bind(&runtime).unwrap();
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    task.spawn(move || {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        (Ok(()), None)
    })
    .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let dropped = Arc::new(AtomicUsize::new(0));
    let awakened = Arc::new(AtomicUsize::new(0));
    let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut reply = task.reply();
    for expected in 0..2 {
        let waker = Waker::from(Arc::new(WakeOwner {
            task: Arc::downgrade(&task),
            owner: Arc::downgrade(&activity),
            dropped: Arc::clone(&dropped),
            unlocked: Arc::clone(&unlocked),
            awakened: Arc::clone(&awakened),
        }));
        assert!(Pin::new(&mut reply)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        assert_eq!(dropped.load(Ordering::SeqCst), expected);
    }
    drop(reply);
    let observed_unlocked = unlocked.load(Ordering::SeqCst);
    let observed_drops = dropped.load(Ordering::SeqCst);
    release.send(()).unwrap();
    assert_eq!(joined(&task).joined, Some(true));
    assert!(observed_unlocked);
    assert_eq!(observed_drops, 2);
    assert_eq!(awakened.load(Ordering::SeqCst), 0);
    assert!(task.resources().is_ok());
}
