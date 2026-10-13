use super::*;
use crate::native_activity::resources::tests::Fixture as Sources;
use codeswitch_orchestrator::{
    learning::LearningScope, learning_review::ReviewSettingsRequest, Actor, Command, Operation,
};

struct Fixture {
    sources: Sources,
    _project_root: tempfile::TempDir,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    project: Uuid,
}
impl Fixture {
    fn new(enabled: bool) -> Self {
        let sources = Sources::new();
        let project_root = tempfile::tempdir().unwrap();
        let created = sources
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Restricted reviewer native custody".into(),
                    root_path: project_root.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let project = created.project.unwrap().id.parse().unwrap();
        if enabled {
            sources
                .service
                .set_learning_review_settings(
                    &sources.session,
                    &ReviewSettingsRequest {
                        scope: LearningScope {
                            expected_project_id: project,
                            expected_project_revision: created.revision,
                        },
                        command_id: Uuid::new_v4(),
                        expected_revision: 1,
                        enabled: true,
                    },
                )
                .unwrap();
        }
        let runtime = sources.runtime();
        Self {
            sources,
            _project_root: project_root,
            activity: NativeActivity::new(),
            runtime,
            project,
        }
    }
    fn count(&self) -> i64 {
        let database = rusqlite::Connection::open_with_flags(
            self.runtime
                .lock()
                .unwrap()
                .application_directory
                .join("state.db"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        // Sources::new opens this exact database with [71; 32]. Count the
        // encrypted original through a read-only connection using that key.
        database
            .pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        database
            .query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
    fn task(&self) -> Arc<Task> {
        prepare(&self.activity, &self.runtime, self.project, Uuid::new_v4()).unwrap()
    }
}
fn completed(task: &Task) -> View {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.view() {
            if view.worker_joined {
                return view;
            }
        }
        assert!(
            Instant::now() < end,
            "original reviewer worker did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub(super) struct TlsCleanup {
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
pub(super) fn install_cleanup(cleanup: TlsCleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(cleanup));
}
struct ReleaseOnDrop(Option<mpsc::Sender<()>>);
impl ReleaseOnDrop {
    fn release(&mut self) {
        if let Some(release) = self.0.take() {
            let _ = release.send(());
        }
    }
}
impl Drop for ReleaseOnDrop {
    fn drop(&mut self) {
        self.release();
    }
}

#[test]
fn disabled_or_absent_genuine_qualification_keeps_zero_reservations_and_one_original() {
    for enabled in [false, true] {
        let f = Fixture::new(enabled);
        let count = f.count();
        let task = f.task();
        task.spawn(None).unwrap();
        let view = completed(&task);
        assert!(view.returned && view.recovery_required && view.stopped);
        assert_eq!(view.original, task.original);
        assert_eq!(view.project, f.project);
        assert_eq!(view.job, task.job);
        assert!(
            view.attempt.is_none() && view.submission.is_none() && !view.native_terminal_observed
        );
        let native = task.native.lock().unwrap();
        assert_eq!(native.preparation.is_some(), enabled);
        assert!(native.registration.is_none() && native.process.is_none());
        drop(native);
        assert_eq!(f.count(), count);
        assert!(task.spawn(None).is_err());
        assert!(Arc::ptr_eq(
            &prepare(&f.activity, &f.runtime, f.project, task.job).unwrap(),
            &task
        ));
        assert!(prepare(&f.activity, &f.runtime, f.project, Uuid::new_v4()).is_err());
        let inner = f.activity.inner.lock().unwrap();
        assert_eq!(inner.learning_reviewer_tasks.len(), 1);
        assert!(Arc::ptr_eq(
            inner
                .resources
                .get(&(Family::LearningReviewer, task.original))
                .unwrap(),
            &task.resources
        ));
    }
}

#[test]
fn stop_replies_while_actual_original_is_waiting_for_store_and_prevents_reservation() {
    let f = Fixture::new(true);
    let count = f.count();
    let task = f.task();
    let held = f.sources.service.learning_reviewer_dispatch().unwrap();
    task.spawn(None).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !task.before_prepare.load(Ordering::Acquire) {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let began = Instant::now();
    stop(&f.activity, task.original).unwrap();
    let pending = loop {
        if let Ok(view) = status(&f.activity, task.original) {
            break view;
        }
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "same original status stayed unavailable"
        );
        std::thread::yield_now();
    };
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(pending.stopped && !pending.worker_joined && pending.attempt.is_none());
    drop(held);
    assert!(completed(&task).recovery_required);
    assert!(task.native.lock().unwrap().process.is_none());
    assert_eq!(f.count(), count);
}

#[test]
fn exact_resource_replacement_and_foreground_admission_refuse_original_start_without_a_worker() {
    let f = Fixture::new(true);
    let task = f.task();
    let count = f.count();
    let foreground = f.activity.admit(Family::Worker, Uuid::new_v4()).unwrap();
    assert!(task.spawn(None).is_err());
    assert!(!task.slot.lock().unwrap().started);
    drop(foreground);
    // Even an abandoned foreground native owner keeps priority. This is not
    // settlement or an invitation to infer idle from absent process history.
    assert!(task.spawn(None).is_err());
    {
        let current = f.runtime.lock().unwrap();
        let replaced =
            Resources::learning_reviewer(&current, task.original, f.project, task.job).unwrap();
        f.activity
            .inner
            .lock()
            .unwrap()
            .resources
            .insert((Family::LearningReviewer, task.original), replaced);
    }
    assert!(prepare(&f.activity, &f.runtime, f.project, task.job).is_err());
    stop(&f.activity, task.original).unwrap();
    let slot = task.slot.lock().unwrap();
    assert!(!slot.started && slot.original.is_none() && slot.observer.is_none());
    assert_eq!(f.count(), count);
    assert_eq!(DEADLINE, Duration::from_secs(120));
    assert!(task.live_at(task.deadline).is_err());
}

#[test]
fn original_tls_teardown_never_blocks_status_or_stop_and_does_not_retire_unknown_resources() {
    let f = Fixture::new(false);
    let task = f.task();
    let count = f.count();
    let (entered, wait_entered) = mpsc::channel();
    let (release, wait_release) = mpsc::channel();
    let mut cleanup = ReleaseOnDrop(Some(release));
    *task.cleanup.lock().unwrap() = Some(TlsCleanup {
        entered,
        release: wait_release,
    });
    task.spawn(None).unwrap();
    wait_entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let began = Instant::now();
    let pending = status(&f.activity, task.original).unwrap();
    stop_all(&f.activity);
    assert!(began.elapsed() < Duration::from_secs(2));
    assert!(pending.returned && !pending.worker_joined && pending.recovery_required);
    assert!(task.slot.lock().unwrap().observer.is_some());
    cleanup.release();
    assert!(completed(&task).worker_joined);
    let inner = f.activity.inner.lock().unwrap();
    assert!(inner
        .entries
        .contains_key(&(Family::LearningReviewer, task.original)));
    assert!(inner
        .resources
        .contains_key(&(Family::LearningReviewer, task.original)));
    assert!(inner.learning_reviewer_tasks.contains_key(&task.original));
    drop(inner);
    assert!(task.spawn(None).is_err());
    assert_eq!(f.count(), count);
}

#[test]
fn partial_original_maps_and_replaced_negative_control_cannot_admit_replacement() {
    for survivor in [0, 1, 2] {
        let f = Fixture::new(false);
        let task = f.task();
        {
            let mut inner = f.activity.inner.lock().unwrap();
            inner.learning_reviewer_tasks.remove(&task.original);
            if survivor != 0 {
                inner
                    .entries
                    .remove(&(Family::LearningReviewer, task.original));
            }
            if survivor != 1 {
                inner
                    .resources
                    .remove(&(Family::LearningReviewer, task.original));
            }
            if survivor != 2 {
                f.activity
                    .learning_reviewer_controls
                    .lock()
                    .unwrap()
                    .remove(&task.original);
            }
        }
        assert!(prepare(&f.activity, &f.runtime, f.project, task.job).is_err());
        assert!(prepare(&f.activity, &f.runtime, f.project, Uuid::new_v4()).is_err());
        assert!(!task.slot.lock().unwrap().started);
    }
    for replacement in [false, true] {
        let f = Fixture::new(false);
        let task = f.task();
        let count = f.count();
        let mut controls = f.activity.learning_reviewer_controls.lock().unwrap();
        controls.remove(&task.original);
        if replacement {
            controls.insert(task.original, Arc::new(AtomicBool::new(false)));
        }
        drop(controls);
        assert!(prepare(&f.activity, &f.runtime, f.project, task.job).is_err());
        assert!(task.spawn(None).is_err());
        assert!(!task.slot.lock().unwrap().started);
        assert_eq!(f.count(), count);
    }
}
