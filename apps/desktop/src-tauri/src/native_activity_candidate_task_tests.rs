use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::integration_candidate::ApplicationReviewRequest;
use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};
fn request() -> Request {
    Request::Review(ApplicationReviewRequest {
        command_id: Uuid::new_v4(),
        project_id: Uuid::new_v4(),
        candidate_id: Uuid::new_v4(),
        expected_revision: 1,
        expected_merge_digest: "a".repeat(64),
    })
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
    cancel(&activity, &r).unwrap();
    assert!(task.stop.is_cancelled());
    assert!(matches!(
        admit(&activity, r.clone()).unwrap(),
        Admission::Existing(_)
    ));
    let Request::Review(mut changed) = r else {
        unreachable!()
    };
    changed.project_id = Uuid::new_v4();
    assert!(admit(&activity, Request::Review(changed)).is_err());
    activity
        .inner
        .lock()
        .unwrap()
        .candidate_tasks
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
        let state = task.state.lock().unwrap();
        assert!(state.handle.is_some() || state.joining);
        assert!(state.observer.is_some());
        drop(state);
        send.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        Ok(None)
    })
    .unwrap();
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
            .observe_candidate_tasks()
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
            Ok(None)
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
    assert!(cancel(&activity, &r).unwrap());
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
        assert!(task
            .spawn(|| panic!("foreign resources cannot run"))
            .is_err());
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
    assert!(task.spawn(|| Ok(None)).is_err());
}
#[test]
fn active_owner_bound_counts_unbound_unknown_and_no_second_registration() {
    let activity = NativeActivity::new();
    for _ in 0..ACTIVE_LIMIT {
        fresh(&activity, request());
    }
    assert!(admit(&activity, request()).is_err());
    assert_eq!(
        activity.inner.lock().unwrap().candidate_tasks.len(),
        ACTIVE_LIMIT
    );
}
fn assert_tls_observation_during_original_join(hold_ledger: bool) {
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
        Ok(None)
    })
    .unwrap();
    entered_rx
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .unwrap();
    assert!(Instant::now() < end);
    loop {
        let joining = task
            .state
            .try_lock()
            .map(|state| state.joining && state.native_joined.is_none())
            .unwrap_or(false);
        assert!(Instant::now() < end);
        if joining {
            break;
        }
        std::thread::yield_now();
    }
    // The retained observer is now joining this original handle while its TLS
    // destructor waits. Do not poll observe(true) across the TLS observation.
    // A deliberate ledger holder is the negative control for the old race.
    let ledger = hold_ledger.then(|| activity.inner.try_lock().unwrap());
    release.send(()).unwrap();
    let observed = observed_rx
        .recv_timeout(end.saturating_duration_since(Instant::now()))
        .unwrap();
    assert!(Instant::now() < end);
    if hold_ledger {
        assert_eq!(observed, Err(UNAVAILABLE.to_string()));
    } else {
        observed.unwrap();
    }
    drop(ledger);
    let view = loop {
        if let Ok(view) = task.observe(true) {
            if view.joined.is_some() {
                assert!(Instant::now() < end);
                break view;
            }
        }
        assert!(Instant::now() < end);
        std::thread::yield_now();
    };
    assert_eq!(view.joined, Some(true));
    assert!(view.original_timers_joined);
    // No positive publication marker: timers/resources stay retained even when
    // their threads ended. A generic return cannot shed this owner.
    assert!(task.resources().is_ok());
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
        .candidate_tasks
        .remove(&key)
        .unwrap();
    assert!(activity
        .collect()
        .unwrap()
        .observe_candidate_tasks()
        .is_err());
    drop(retained);
    drop(activity);
    assert!(weak.upgrade().is_none());
}

struct TlsCleanup {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Drop for TlsCleanup {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.recv_timeout(Duration::from_secs(10));
    }
}
thread_local! {
    static CLEANUP: std::cell::RefCell<Option<TlsCleanup>> = const { std::cell::RefCell::new(None) };
}
struct ReleaseOnDrop(Option<mpsc::Sender<()>>);
impl ReleaseOnDrop {
    fn release(&mut self) {
        if let Some(sender) = self.0.take() {
            let _ = sender.send(());
        }
    }
}
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
}
#[test]
fn original_tls_join_keeps_duplicate_admission_and_stop_responsive_without_new_work() {
    let f = Fixture::new();
    let runtime = f.runtime();
    let activity = NativeActivity::new();
    let original_request = request();
    let task = fresh(&activity, original_request.clone());
    task.bind(&runtime).unwrap();
    let (entered, arrival) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut release = ReleaseOnDrop(Some(release));
    let calls = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&calls);
    task.spawn(move || {
        called.fetch_add(1, Ordering::AcqRel);
        CLEANUP.with(|slot| {
            *slot.borrow_mut() = Some(TlsCleanup {
                entered,
                release: wait,
            })
        });
        let _timer = codeswitch_workspace::ReviewDeadline::new(
            Instant::now() + Duration::from_secs(30),
            VolumeCancellation::default(),
            None,
        )
        .unwrap();
        Ok(None)
    })
    .unwrap();
    arrival.recv_timeout(Duration::from_secs(5)).unwrap();
    let observed = Arc::clone(&activity);
    let original = Arc::clone(&task);
    let r = original_request.clone();
    let (send, receive) = mpsc::channel();
    let observing = std::thread::spawn(move || {
        let end = Instant::now() + Duration::from_secs(2);
        assert!(cancel(&observed, &r).unwrap());
        loop {
            let same = match admit(&observed, r.clone()).unwrap() {
                Admission::Existing(held) => Arc::ptr_eq(&held, &original),
                _ => panic!("original was re-created"),
            };
            if let Ok(view) = original.observe(true) {
                send.send((same, view)).unwrap();
                break;
            }
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
    });
    let (same, view) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
    observing.join().unwrap();
    assert!(same && view.returned && view.joined.is_none());
    assert!(!view.heavy_resources_shed && !view.original_timers_joined);
    assert!(task.stop.is_cancelled());
    assert!(runtime.try_lock().is_ok());
    assert_eq!(calls.load(Ordering::Acquire), 1);
    let inner = activity.inner.lock().unwrap();
    assert!(inner
        .candidate_tasks
        .get(&task.key())
        .is_some_and(|held| Arc::ptr_eq(held, &task)));
    release.release();
    // The observer records real native/timer joins without acquiring the held
    // ledger. Publication contention cannot lose or repeat either actual join.
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let state = task.state.lock().unwrap();
        if state.native_joined == Some(true) && state.native_timers_joined {
            break;
        }
        drop(state);
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert!(task.observe(true).is_err());
    assert!(task.state.lock().unwrap().joined.is_none());
    assert!(task.state.lock().unwrap().native_joined == Some(true));
    drop(inner);
    let completed = joined(&task);
    assert_eq!(completed.joined, Some(true));
    assert!(completed.original_timers_joined && !completed.heavy_resources_shed);
    assert!(task.resources().is_ok());
    assert!(task
        .spawn(|| panic!("original callback must not run twice"))
        .is_err());
    assert_eq!(calls.load(Ordering::Acquire), 1);
}
