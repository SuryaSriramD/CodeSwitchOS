//! Disposable encrypted Store/source fixtures and actual retained threads.
//! No user profile, application startup, provider, backup or installer runs.
use super::super::resources::tests::Fixture;
use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use std::{
    fs,
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

struct CaptureFixture {
    native: Fixture,
    source: tempfile::TempDir,
    runtime: Arc<Mutex<DesktopRuntime>>,
    activity: Arc<NativeActivity>,
    request: CaptureProjectBaselineRequest,
}
impl CaptureFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let source = tempfile::tempdir().unwrap();
        git2::Repository::init(source.path()).unwrap();
        fs::write(source.path().join("asset.bin"), b"original capture bytes").unwrap();
        let project = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Capture custody fixture".into(),
                    root_path: source
                        .path()
                        .canonicalize()
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        let request = CaptureProjectBaselineRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: project.id.parse().unwrap(),
            expected_selection_revision: 0,
            selected_paths: vec!["asset.bin".into()],
        };
        let runtime = native.runtime();
        Self {
            native,
            source,
            runtime,
            activity: NativeActivity::new(),
            request,
        }
    }
    fn admission(&self) -> Admission {
        match prepare(&self.activity, self.request.clone(), || {
            Ok(Arc::clone(&self.runtime))
        })
        .unwrap()
        {
            Prepared::New(a) => a,
            _ => panic!("fresh fixture already had an original"),
        }
    }
}
fn poll(reply: &mut Reply) -> Poll<CaptureResult> {
    Pin::new(reply).poll(&mut Context::from_waker(Waker::noop()))
}
fn outcome(reply: &mut Reply) -> CaptureResult {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Poll::Ready(result) = poll(reply) {
            return result;
        }
        assert!(Instant::now() < until, "original did not report");
        std::thread::yield_now();
    }
}
fn joined(task: &Task) -> TaskView {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.observe(true) {
            if view.original_thread_joined.is_some() {
                return view;
            }
        }
        assert!(Instant::now() < until, "original did not join");
        std::thread::yield_now();
    }
}
fn retry(task: &Arc<Task>) -> Reply {
    match task.retry_or_result().unwrap() {
        Retry::Waiting(reply) => reply,
        Retry::Result(_) => panic!("original did not retain retry"),
    }
}
// Fixture teardown only: end the exact waiting thread by dropping all original
// senders, then join outside every lock. This does not mint production release.
fn cleanup(task: Arc<Task>, activity: Arc<NativeActivity>) {
    let handle = task.state.lock().unwrap().handle.take();
    drop(activity);
    drop(task);
    if let Some(handle) = handle {
        handle.join().unwrap();
    }
}
#[test]
fn lost_ipc_reply_keeps_same_worker_resources_and_exact_original_result() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let original = Arc::downgrade(&task);
    let mut reply = admission
        .spawn(move |job| {
            assert!(original
                .upgrade()
                .unwrap()
                .state
                .lock()
                .unwrap()
                .handle
                .is_some());
            count.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            job.run()
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(poll(&mut reply).is_pending());
    drop(reply);
    let duplicate = match prepare(&f.activity, f.request.clone(), || {
        Ok(Arc::clone(&f.runtime))
    })
    .unwrap()
    {
        Prepared::Existing(t) => t,
        _ => panic!("reminted"),
    };
    assert!(Arc::ptr_eq(&task, &duplicate));
    assert!(duplicate.retry_or_result().is_err());
    let collection = f.activity.collect().unwrap();
    let before = collection.observe_project_captures().unwrap();
    assert_eq!(before.members[0].view.state, State::Held);
    release.send(()).unwrap();
    assert_eq!(joined(&task).state, State::ReturnedRecoveryRequired);
    let Retry::Result(result) = duplicate.retry_or_result().unwrap() else {
        panic!("replayed")
    };
    let view = result.unwrap();
    assert_eq!(view.selection_revision, 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(collection.revalidate_project_captures(&before).is_err());
    let observed = collection.observe_project_captures().unwrap();
    assert!(!observed.activity.missing_coverage().is_empty());
    collection.revalidate_project_captures(&observed).unwrap();
    assert!(Arc::ptr_eq(task.resources.service(), &f.native.service));
    assert!(Arc::ptr_eq(task.resources.blobs(), &f.native.blobs));
}
#[test]
fn uncertain_commit_or_unwind_retries_only_same_publication_without_recapture() {
    for mode in ["before", "after", "panic_after", "after_lost_publication"] {
        let f = CaptureFixture::new();
        let admission = f.admission();
        let task = Arc::clone(&admission.task);
        let attempts = Arc::new(AtomicUsize::new(0));
        let calls = Arc::clone(&attempts);
        let original_snapshot = Arc::new(Mutex::new(None));
        let retained = Arc::clone(&original_snapshot);
        let mut reply = admission
            .spawn(move |job| {
                job.run_test(|service, session, publication, request| {
                    let index = calls.fetch_add(1, Ordering::SeqCst);
                    let mut pin = retained.lock().unwrap();
                    if let Some(original) = pin.as_ref() {
                        assert_eq!(original, &publication.record().snapshot_id);
                    } else {
                        *pin = Some(publication.record().snapshot_id.clone());
                    }
                    drop(pin);
                    if index == 0 {
                        if mode != "before" {
                            service.commit_project_baseline(
                                session,
                                publication,
                                request.expected_project_id,
                            )?;
                        }
                        assert_ne!(mode, "panic_after", "synthetic lost original after commit");
                        return Err(codeswitch_orchestrator::Error::Persistence(
                            "lost original ACK".into(),
                        ));
                    }
                    service.commit_project_baseline(
                        session,
                        publication,
                        request.expected_project_id,
                    )
                })
            })
            .unwrap();
        assert!(outcome(&mut reply).is_err());
        drop(reply);
        if mode == "after_lost_publication" {
            // A completed exact ACK is sufficient even after the native
            // in-memory publication is lost; it never prepares from the source.
            task.capture.lock().unwrap().clear_publication_for_test();
        }
        fs::write(
            f.source.path().join("asset.bin"),
            b"changed after original capture",
        )
        .unwrap();
        let mut next = retry(&task);
        let view = outcome(&mut next).unwrap();
        drop(next);
        assert_eq!(view.selection_revision, 1);
        assert_eq!(
            view.selected.unwrap().snapshot_id,
            *original_snapshot.lock().unwrap().as_ref().unwrap()
        );
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            if mode == "after_lost_publication" {
                1
            } else {
                2
            }
        );
        assert_eq!(joined(&task).original_thread_joined, Some(true));
    }
}
#[test]
fn missing_pending_publication_never_recaptures_even_on_explicit_retry() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&attempts);
    let mut reply = admission
        .spawn(move |job| {
            job.run_test(|_, _, _, _| {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(codeswitch_orchestrator::Error::Persistence(
                    "lost ACK".into(),
                ))
            })
        })
        .unwrap();
    assert!(outcome(&mut reply).is_err());
    drop(reply);
    // Lose only the original in-memory publication; the authenticated durable
    // stage still exists. It cannot become a replacement preparation grant.
    task.capture.lock().unwrap().clear_publication_for_test();
    fs::write(
        f.source.path().join("asset.bin"),
        b"must not become new capture",
    )
    .unwrap();
    let mut second = retry(&task);
    assert!(outcome(&mut second).is_err());
    drop(second);
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    assert!(f
        .native
        .service
        .project_baseline_view()
        .unwrap()
        .selected
        .is_none());
    cleanup(task, f.activity);
}
#[test]
fn absent_original_after_preparation_failure_stays_spent() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let attempts = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&attempts);
    let mut reply = admission
        .spawn(move |job| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 {
                drop(job);
                return Err("before first prepare".into());
            }
            job.run()
        })
        .unwrap();
    assert!(outcome(&mut reply).is_err());
    drop(reply);
    assert!(f
        .native
        .service
        .pending_project_baselines(&f.native.session)
        .unwrap()
        .is_empty());
    let mut next = retry(&task);
    assert!(outcome(&mut next).is_err());
    drop(next);
    assert!(f
        .native
        .service
        .pending_project_baselines(&f.native.session)
        .unwrap()
        .is_empty());
    assert!(f
        .native
        .service
        .project_baseline_view()
        .unwrap()
        .selected
        .is_none());
    cleanup(task, f.activity);
}
#[test]
fn collection_refuses_before_resources_and_after_original_handle_install() {
    let f = CaptureFixture::new();
    let collection = f.activity.collect().unwrap();
    assert!(prepare(&f.activity, f.request.clone(), || panic!(
        "collection extracted resources"
    ))
    .is_err());
    collection.reopen().unwrap();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let activity = Arc::clone(&f.activity);
    let count = Arc::new(AtomicUsize::new(0));
    let calls = Arc::clone(&count);
    let refusal = admission.spawn_with(
        move |_| {
            calls.fetch_add(1, Ordering::SeqCst);
            panic!("started after collection")
        },
        move |work| {
            let handle = std::thread::spawn(work);
            let _collection = activity.collect().unwrap();
            Ok(handle)
        },
    );
    assert!(refusal.is_err());
    let view = joined(&task);
    assert!(view.thread_attached && !view.start_released);
    assert_eq!(view.state, State::LostRecoveryRequired);
    assert_eq!(count.load(Ordering::SeqCst), 0);
}
#[test]
fn wrong_request_or_lost_registration_cannot_remint_original() {
    let f = CaptureFixture::new();
    assert!(prepare(&f.activity, f.request.clone(), || Err(
        "runtime unavailable".into()
    ))
    .is_err());
    assert!(prepare(&f.activity, f.request.clone(), || panic!(
        "lost original retried runtime"
    ))
    .is_err());
    let mut other = f.request.clone();
    other.command_id = Uuid::new_v4().to_string();
    assert!(prepare(&f.activity, other, || panic!(
        "different UUID bypassed unknown original"
    ))
    .is_err());
    let collection = f.activity.collect().unwrap();
    assert!(collection.observe_project_captures().is_err());
    let g = CaptureFixture::new();
    let admission = g.admission();
    let mut changed = g.request.clone();
    changed.selected_paths.push("other".into());
    assert!(prepare(&g.activity, changed, || panic!(
        "changed original extracted runtime"
    ))
    .is_err());
    drop(admission);
}
#[test]
fn service_core_blob_base_or_capture_state_replacement_refuses_original_start() {
    for change in 0..7 {
        let f = CaptureFixture::new();
        let other = Fixture::new();
        let admission = f.admission();
        let task = Arc::clone(&admission.task);
        {
            let mut runtime = f.runtime.lock().unwrap();
            match change {
                0 => runtime.service = Arc::clone(&other.service),
                1 => runtime.execution_session = Arc::clone(&other.session),
                2 => runtime.blobs = Arc::clone(&other.blobs),
                3 => runtime._application_lock = other.lease.try_clone().unwrap(),
                4 => runtime.capture_state = Arc::new(Mutex::new(CaptureState::default())),
                5 => runtime.capture_busy = Arc::new(AtomicBool::new(false)),
                _ => {
                    f.native.service.begin_execution_lifecycle().unwrap();
                }
            }
        }
        assert!(admission
            .spawn(|_| panic!("replacement allowed capture"))
            .is_err());
        assert!(!task.observe(false).unwrap().thread_attached);
        assert_eq!(
            task.observe(false).unwrap().state,
            State::LostRecoveryRequired
        );
    }
}
#[test]
fn spawn_failure_and_callback_panic_remain_original_recovery() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    assert!(admission
        .spawn_with(
            |_| panic!("spawn failure callback"),
            |_| Err(std::io::ErrorKind::Other.into())
        )
        .is_err());
    assert_eq!(
        task.observe(false).unwrap().state,
        State::LostRecoveryRequired
    );
    assert!(prepare(&f.activity, f.request.clone(), || Ok(Arc::clone(
        &f.runtime
    )))
    .is_ok());
    assert!(matches!(
        task.retry_or_result().unwrap(),
        Retry::Result(Err(_))
    ));
    let g = CaptureFixture::new();
    let admission = g.admission();
    let task = Arc::clone(&admission.task);
    let mut reply = admission
        .spawn(|_| panic!("original callback panic"))
        .unwrap();
    assert!(outcome(&mut reply).is_err());
    drop(reply);
    assert_eq!(task.observe(false).unwrap().state, State::Held);
    cleanup(task, g.activity);
}
#[test]
fn request_and_lifetime_capacity_bounds_cannot_evict_uncertain_originals() {
    let f = CaptureFixture::new();
    let mut request = f.request.clone();
    request.selected_paths = vec!["x".repeat(REQUEST_BYTES)];
    assert!(prepare(&f.activity, request, || panic!(
        "oversized request captured runtime"
    ))
    .is_err());
    for revision in 0..RETAINED_LIMIT {
        let mut request = f.request.clone();
        request.command_id = Uuid::new_v4().to_string();
        request.expected_selection_revision = revision as u64;
        let Prepared::New(admission) =
            prepare(&f.activity, request, || Ok(Arc::clone(&f.runtime))).unwrap()
        else {
            panic!("duplicate")
        };
        let task = Arc::clone(&admission.task);
        let mut reply = admission.spawn(ProjectCaptureJob::run).unwrap();
        assert!(outcome(&mut reply).is_ok());
        drop(reply);
        assert_eq!(joined(&task).state, State::ReturnedRecoveryRequired);
    }
    assert!(prepare(&f.activity, f.request.clone(), || panic!(
        "full original set captured runtime"
    ))
    .is_err());
    assert_eq!(
        f.activity.lock().unwrap().project_captures.len(),
        RETAINED_LIMIT
    );
}
#[test]
fn task_custody_has_no_runtime_or_ledger_cycle_and_pending_bytes_survive() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let mut reply = admission
        .spawn(|job| {
            job.run_test(|_, _, _, _| {
                Err(codeswitch_orchestrator::Error::Persistence(
                    "lost ACK".into(),
                ))
            })
        })
        .unwrap();
    assert!(outcome(&mut reply).is_err());
    drop(reply);
    let weak_activity = Arc::downgrade(&f.activity);
    let weak_runtime = Arc::downgrade(&f.runtime);
    drop(f.runtime);
    assert!(weak_runtime.upgrade().is_none());
    let handle = task.state.lock().unwrap().handle.take().unwrap();
    let capture = Arc::clone(&task.capture);
    drop(f.activity);
    assert!(weak_activity.upgrade().is_none());
    drop(task);
    handle.join().unwrap();
    assert!(capture.lock().unwrap().has_publication_for_test());
}
struct Teardown(Option<Box<dyn FnOnce()>>);
impl Drop for Teardown {
    fn drop(&mut self) {
        if let Some(f) = self.0.take() {
            f();
        }
    }
}
thread_local! { static TEARDOWN: std::cell::RefCell<Option<Teardown>> = const { std::cell::RefCell::new(None) }; }
// Exact test-only handoff after the collector has released both guards. A
// concurrent poll of Task.state would itself race the production try_lock.
thread_local! {
    static JOIN_UNLOCKED: std::cell::RefCell<Option<mpsc::SyncSender<()>>> = const {
        std::cell::RefCell::new(None)
    };
}
pub(super) fn notify_join_unlocked() {
    JOIN_UNLOCKED.with(|slot| {
        if let Some(notify) = slot.borrow_mut().take() {
            let _ = notify.send(());
        }
    });
}
#[test]
fn actual_tls_teardown_joins_outside_task_and_ledger_locks() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let receiver = Mutex::new(Some(wait));
    let entered = Mutex::new(Some(entered));
    let reply = admission
        .spawn(move |job| {
            let wait = receiver.lock().unwrap().take().unwrap();
            let entered = entered.lock().unwrap().take().unwrap();
            TEARDOWN.with(|slot| {
                *slot.borrow_mut() = Some(Teardown(Some(Box::new(move || {
                    let _ = entered.send(());
                    let _ = wait.recv_timeout(Duration::from_secs(5));
                }))))
            });
            job.run()
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while !task
        .state
        .lock()
        .unwrap()
        .handle
        .as_ref()
        .unwrap()
        .is_finished()
    {
        assert!(Instant::now() < until);
        std::thread::yield_now();
    }
    let collection = Arc::new(f.activity.collect().unwrap());
    let reader = Arc::clone(&collection);
    let (joining, join_ready) = mpsc::sync_channel(1);
    let worker = std::thread::spawn(move || {
        JOIN_UNLOCKED.with(|slot| *slot.borrow_mut() = Some(joining));
        reader.observe_project_captures()
    });
    // Do not touch Task.state until the observer has passed its fallible
    // try_lock acquisition. The real TLS destructor still blocks the join.
    let signalled = join_ready
        .recv_timeout(until.saturating_duration_since(Instant::now()))
        .is_ok();
    let unlocked = task.state.try_lock().is_ok_and(|state| state.joining);
    let task_free = task.state.try_lock().is_ok();
    let ledger_free = f.activity.inner.try_lock().is_ok();
    let _ = release.send(());
    let observed = worker.join().unwrap();
    drop(reply);
    assert!(signalled && unlocked && task_free && ledger_free);
    let observed = observed.unwrap();
    assert_eq!(observed.members[0].view.original_thread_joined, Some(true));
    assert_eq!(
        observed.members[0].view.state,
        State::ReturnedRecoveryRequired
    );
}

#[test]
fn duplicate_cannot_steal_live_reply_or_wake_another_attempt() {
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let calls = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&calls);
    let mut original = admission
        .spawn(move |job| {
            job.run_test(|service, session, published, request| {
                if count.fetch_add(1, Ordering::SeqCst) == 0 {
                    return Err(codeswitch_orchestrator::Error::Persistence(
                        "lost ACK".into(),
                    ));
                }
                service.commit_project_baseline(session, published, request.expected_project_id)
            })
        })
        .unwrap();
    assert!(outcome(&mut original).is_err());
    assert!(matches!(
        task.retry_or_result().unwrap(),
        Retry::Result(Err(_))
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(task.observe(false).unwrap().attempts, 1);
    drop(original);
    let mut next = retry(&task);
    assert!(outcome(&mut next).is_ok());
    drop(next);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(joined(&task).state, State::ReturnedRecoveryRequired);
}

#[test]
fn cancelled_reply_releases_waker_outside_locks_and_lost_handle_stays_unknown() {
    struct WakeOwner {
        task: Weak<Task>,
        owner: Weak<NativeActivity>,
        unlocked: Arc<AtomicBool>,
        awakened: Arc<AtomicBool>,
    }
    impl std::task::Wake for WakeOwner {
        fn wake(self: Arc<Self>) {
            self.awakened.store(true, Ordering::SeqCst);
        }
    }
    impl Drop for WakeOwner {
        fn drop(&mut self) {
            let task = self.task.upgrade().unwrap();
            let owner = self.owner.upgrade().unwrap();
            self.unlocked.store(
                task.state.try_lock().is_ok() && owner.inner.try_lock().is_ok(),
                Ordering::SeqCst,
            );
        }
    }
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = admission
        .spawn(move |job| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            job.run()
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let unlocked = Arc::new(AtomicBool::new(false));
    let awakened = Arc::new(AtomicBool::new(false));
    let wake = Waker::from(Arc::new(WakeOwner {
        task: Arc::downgrade(&task),
        owner: Arc::downgrade(&f.activity),
        unlocked: Arc::clone(&unlocked),
        awakened: Arc::clone(&awakened),
    }));
    assert!(Pin::new(&mut reply)
        .poll(&mut Context::from_waker(&wake))
        .is_pending());
    drop(wake);
    drop(reply);
    let released_outside_locks = unlocked.load(Ordering::SeqCst);
    // Deliberately lose the actual join evidence after physically joining it;
    // a returned baseline/terminal ledger entry must not fill that absence.
    let handle = task.state.lock().unwrap().handle.take().unwrap();
    release.send(()).unwrap();
    handle.join().unwrap();
    assert!(released_outside_locks);
    assert!(!awakened.load(Ordering::SeqCst), "Dropped reply was woken");
    assert!(task.observe(true).is_err());
    assert!(f
        .activity
        .collect()
        .unwrap()
        .observe_project_captures()
        .is_err());
}

#[test]
fn replaced_capture_reply_wakers_reenter_after_task_and_ledger_guards_drop() {
    struct WakeOwner {
        task: Weak<Task>,
        owner: Weak<NativeActivity>,
        dropped: Arc<AtomicUsize>,
        unlocked: Arc<AtomicBool>,
        reentered: Arc<AtomicUsize>,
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
            let task_free = task.state.try_lock().is_ok();
            let ledger_free = owner.inner.try_lock().is_ok();
            if task_free && ledger_free {
                // The actual original observer is safe to reenter; an old
                // under-lock replacement records failure without wedging tests.
                if task.observe(false).is_ok() {
                    self.reentered.fetch_add(1, Ordering::SeqCst);
                } else {
                    self.unlocked.store(false, Ordering::SeqCst);
                }
            } else {
                self.unlocked.store(false, Ordering::SeqCst);
            }
            self.dropped.fetch_add(1, Ordering::SeqCst);
        }
    }
    let f = CaptureFixture::new();
    let admission = f.admission();
    let task = Arc::clone(&admission.task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = admission
        .spawn(move |job| {
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            job.run()
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let dropped = Arc::new(AtomicUsize::new(0));
    let reentered = Arc::new(AtomicUsize::new(0));
    let awakened = Arc::new(AtomicUsize::new(0));
    let unlocked = Arc::new(AtomicBool::new(true));
    let mut pending = true;
    let mut drop_counts = Vec::new();
    for _ in 0..2 {
        let wake = Waker::from(Arc::new(WakeOwner {
            task: Arc::downgrade(&task),
            owner: Arc::downgrade(&f.activity),
            dropped: Arc::clone(&dropped),
            unlocked: Arc::clone(&unlocked),
            reentered: Arc::clone(&reentered),
            awakened: Arc::clone(&awakened),
        }));
        pending &= Pin::new(&mut reply)
            .poll(&mut Context::from_waker(&wake))
            .is_pending();
        drop(wake);
        drop_counts.push(dropped.load(Ordering::SeqCst));
    }
    drop(reply);
    let observed_drops = dropped.load(Ordering::SeqCst);
    let observed_reentries = reentered.load(Ordering::SeqCst);
    let observed_unlocked = unlocked.load(Ordering::SeqCst);
    release.send(()).unwrap();
    let view = joined(&task);
    assert!(pending && observed_unlocked);
    assert_eq!(drop_counts, vec![0, 1]);
    assert_eq!(observed_drops, 2);
    assert_eq!(observed_reentries, 2);
    assert_eq!(awakened.load(Ordering::SeqCst), 0);
    assert_eq!(view.original_thread_joined, Some(true));
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert_eq!(view.attempts, 1);
    assert!(task.state.lock().unwrap().result.as_ref().unwrap().is_ok());
    assert!(Arc::ptr_eq(task.resources.service(), &f.native.service));
}
