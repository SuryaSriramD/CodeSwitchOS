use super::*;
use crate::native_activity::resources::tests::Fixture as NativeSources;
use codeswitch_orchestrator::{
    learning::LearningCandidateRef, Actor, Command, Operation, Provider,
};
struct Fixture {
    sources: NativeSources,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    database: PathBuf,
    _project: tempfile::TempDir,
    request: PrepareLearningEvaluation,
}
impl Fixture {
    fn new() -> Self {
        let sources = NativeSources::new();
        let project = tempfile::tempdir().unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Original evaluation preparation".into(),
                    root_path: project.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let runtime = sources.runtime();
        let database = runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        Self {
            sources,
            activity: NativeActivity::new(),
            runtime,
            database,
            _project: project,
            request: PrepareLearningEvaluation {
                id: Uuid::new_v4(),
                candidate: LearningCandidateRef {
                    project_id: created.project.unwrap().id.parse().unwrap(),
                    proposal_id: Uuid::new_v4(),
                    version: 1,
                    candidate_digest: "a".repeat(64),
                },
                objective: "Prepare explicit comparison".into(),
                provider: Provider::Codex,
            },
        }
    }
    fn task(&self) -> Arc<Task> {
        admit(&self.activity, &self.runtime, self.request.clone()).unwrap()
    }
    fn count(&self) -> i64 {
        let c = rusqlite::Connection::open_with_flags(
            &self.database,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
fn completed(task: &Task) -> View {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.view() {
            if view.joined {
                assert!(view.returned);
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original preparation did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
fn saw_contention(task: &Task) {
    let until = Instant::now() + Duration::from_secs(2);
    while task.source_contentions.load(Ordering::Acquire) == 0 {
        assert!(
            Instant::now() < until,
            "retained worker did not observe contention"
        );
        std::thread::yield_now();
    }
}
#[test]
fn original_worker_waits_for_each_source_lock_without_retrying_effects() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    macro_rules! contended {
        ($lock:expr) => {{
            task.source_contentions.store(0, Ordering::Release);
            let held = $lock.lock().unwrap();
            std::thread::scope(|scope| {
                let worker = scope.spawn(|| task.worker_current(&f.runtime, true).map(drop));
                saw_contention(&task);
                assert!(!worker.is_finished());
                drop(held);
                worker.join().unwrap().unwrap();
            });
        }};
    }
    contended!(f.runtime);
    contended!(f.activity.inner);
    contended!(f.activity.learning_evaluation_prepare_controls);
    assert_eq!(f.count(), before);
    assert!(!task.slot.lock().unwrap().started);
}
#[test]
fn stopped_source_wait_exits_without_waiting_for_the_activity_lock() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    let held = f.activity.inner.lock().unwrap();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| task.worker_current(&f.runtime, true).map(drop));
        saw_contention(&task);
        stop(&f.activity, f.request.id).unwrap();
        assert!(worker.join().unwrap().is_err());
        drop(held);
    });
    assert_eq!(f.count(), before);
    assert!(!task.slot.lock().unwrap().started);
}
#[test]
fn source_wait_revalidates_exact_resources_after_contention() {
    let f = Fixture::new();
    let task = f.task();
    let replacement = Resources::learning_evaluation_prepare(
        &f.runtime.lock().unwrap(),
        f.request.candidate.project_id,
        f.request.id,
    )
    .unwrap();
    let before = f.count();
    let mut held = f.activity.inner.lock().unwrap();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| task.worker_current(&f.runtime, true).map(drop));
        saw_contention(&task);
        held.resources.insert(
            (Family::LearningEvaluationPrepare, f.request.id),
            replacement,
        );
        drop(held);
        assert!(worker.join().unwrap().is_err());
    });
    assert_eq!(f.count(), before);
    assert!(!task.slot.lock().unwrap().started);
}
#[test]
fn poisoned_source_lock_is_not_retried_as_contention() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    std::thread::scope(|scope| {
        assert!(scope
            .spawn(|| {
                let _held = f
                    .activity
                    .learning_evaluation_prepare_controls
                    .lock()
                    .unwrap();
                panic!("fixture source lock poison");
            })
            .join()
            .is_err());
    });
    assert!(task.worker_current(&f.runtime, true).is_err());
    assert_eq!(task.source_contentions.load(Ordering::Acquire), 0);
    assert_eq!(f.count(), before);
}
pub(super) struct Cleanup {
    entered: mpsc::Sender<()>,
    release: mpsc::Receiver<()>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.recv_timeout(Duration::from_secs(10));
    }
}
thread_local! { static CLEANUP: std::cell::RefCell<Option<Cleanup>> = const { std::cell::RefCell::new(None) }; }
pub(super) fn install_cleanup(value: Cleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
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
fn stopped_original_retains_one_worker_and_cannot_be_replaced_or_write() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    stop(&f.activity, f.request.id).unwrap();
    task.start().unwrap();
    let view = completed(&task);
    assert!(
        view.stopped && view.recovery_required && view.result.is_none() && view.error.is_some()
    );
    assert!(same_request(&view.request, &f.request));
    let duplicate = admit(&f.activity, &f.runtime, f.request.clone()).unwrap();
    assert!(Arc::ptr_eq(&duplicate, &task));
    duplicate.start().unwrap();
    assert_eq!(task.native_join.load(Ordering::Acquire), 1);
    let mut changed = f.request.clone();
    changed.objective.push('!');
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
    let inner = f.activity.inner.lock().unwrap();
    assert_eq!(inner.learning_evaluation_preparations.len(), 1);
    assert!(inner
        .resources
        .contains_key(&(Family::LearningEvaluationPrepare, f.request.id)));
    assert_eq!(f.count(), before);
}
#[test]
fn store_blocked_original_keeps_status_and_stop_independent_with_no_fresh_work() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    let held = f.sources.service.learning_reviewer_dispatch().unwrap();
    task.start().unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while !task.before_original.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
    let pending = loop {
        if let Ok(view) = status(&f.activity, f.request.id) {
            break view;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    stop(&f.activity, f.request.id).unwrap();
    assert!(!pending.joined && pending.result.is_none());
    assert!(Instant::now() < deadline);
    drop(held);
    let view = completed(&task);
    assert!(view.stopped && view.result.is_none() && view.error.is_some());
    assert_eq!(f.count(), before);
}
#[test]
fn actual_tls_join_hides_result_and_keeps_status_stop_and_original_resources() {
    let f = Fixture::new();
    let task = f.task();
    let before = f.count();
    stop(&f.activity, f.request.id).unwrap();
    let (entered, observed) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let mut release = ReleaseOnDrop(Some(release));
    *task.cleanup.lock().unwrap() = Some(Cleanup {
        entered,
        release: wait,
    });
    task.start().unwrap();
    observed.recv_timeout(Duration::from_secs(5)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let view = loop {
        if let Ok(view) = status(&f.activity, f.request.id) {
            break view;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    };
    stop_all(&f.activity);
    assert!(Instant::now() < deadline);
    assert!(view.returned && !view.joined && view.result.is_none() && view.error.is_none());
    assert_eq!(task.native_join.load(Ordering::Acquire), 0);
    release.release();
    assert!(completed(&task).joined);
    assert_eq!(tasks(&f.activity).unwrap().len(), 1);
    assert_eq!(f.count(), before);
}
#[test]
fn replaced_original_resources_or_control_never_publish_result_or_create_another_task() {
    let f = Fixture::new();
    let task = f.task();
    let replaced = Resources::learning_evaluation_prepare(
        &f.runtime.lock().unwrap(),
        f.request.candidate.project_id,
        f.request.id,
    )
    .unwrap();
    f.activity
        .inner
        .lock()
        .unwrap()
        .resources
        .insert((Family::LearningEvaluationPrepare, f.request.id), replaced);
    assert!(task.start().is_err());
    assert!(status(&f.activity, f.request.id).is_err());
    assert!(admit(&f.activity, &f.runtime, f.request.clone()).is_err());
    stop(&f.activity, f.request.id).unwrap();
    assert!(task.stopped.load(Ordering::Acquire));
    assert!(!task.slot.lock().unwrap().started);
    f.activity.inner.lock().unwrap().resources.insert(
        (Family::LearningEvaluationPrepare, f.request.id),
        Arc::clone(&task.resources),
    );
    f.activity
        .learning_evaluation_prepare_controls
        .lock()
        .unwrap()
        .insert(f.request.id, Arc::new(AtomicBool::new(false)));
    assert!(task.start().is_err());
    assert!(status(&f.activity, f.request.id).is_err());
}
