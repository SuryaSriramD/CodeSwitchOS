use super::*;
use codeswitch_orchestrator::{
    simulation_commands::SimulationOperation, Actor, Command, Operation, Provider,
};
struct Fixture {
    runtime: Arc<Mutex<DesktopRuntime>>,
    activity: Arc<NativeActivity>,
    _dir: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let native =
            crate::runtime_policy_fixture::provider_current_backend(dir.path(), &[218; 32]);
        let source = dir.path().join("project");
        std::fs::create_dir(&source).unwrap();
        native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Simulation fixture".into(),
                    root_path: source.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        Self {
            runtime: Arc::new(Mutex::new(DesktopRuntime {
                service: native.service,
                execution_session: native.session,
                blobs: native.blobs,
                capture_busy: Arc::new(AtomicBool::new(false)),
                capture_state: Arc::new(
                    Mutex::new(crate::project_capture::CaptureState::default()),
                ),
                recovery: crate::recovery::RecoveryJob::new(),
                _inbox_owner: None,
                application_directory: dir.path().canonicalize().unwrap(),
                workspace_root: native.workspace_root,
                _application_ownership: None,
                _application_lock: native._application_lock,
            })),
            activity: NativeActivity::new(),
            _dir: dir,
        }
    }
    fn request(&self) -> SimulationRequest {
        SimulationRequest {
            command_id: Uuid::new_v4(),
            expected_revision: 1,
            operation: SimulationOperation::ProposeDemoPlan {
                objective: "Exercise exact original metadata".into(),
                supervisor_provider: Provider::Claude,
                worker_providers: [Provider::Claude, Provider::Codex],
            },
        }
    }
    fn original_count(&self, command: Uuid) -> u64 {
        let c = rusqlite::Connection::open(self._dir.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "da".repeat(32)))
            .unwrap();
        c.query_row(
            "SELECT count(*) FROM commands WHERE command_id=?1",
            [command.to_string()],
            |r| r.get(0),
        )
        .unwrap()
    }
    fn commands(&self) -> u64 {
        let c = rusqlite::Connection::open(self._dir.path().join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "da".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
pub(super) struct TlsCleanup {
    entered: Arc<AtomicBool>,
    wait: mpsc::Receiver<()>,
}
impl Drop for TlsCleanup {
    fn drop(&mut self) {
        self.entered.store(true, Ordering::Release);
        let _ = self.wait.recv();
    }
}
thread_local! {static CLEANUP:std::cell::RefCell<Option<TlsCleanup>>=const {std::cell::RefCell::new(None)};}
pub(super) fn install_cleanup(value: TlsCleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
}
fn joined(task: &Task) -> View {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(v) = task.view() {
            if v.joined {
                return v;
            }
        }
        assert!(
            Instant::now() < end,
            "original simulation worker did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn actual_transition_and_lost_reply_recover_one_original_without_second_write() {
    let f = Fixture::new();
    let request = f.request();
    let before = f.commands();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    task.spawn().unwrap();
    let view = joined(&task);
    assert!(view.error.is_none(), "{:?}", view.error);
    assert_eq!(view.snapshot.as_ref().unwrap().revision, 2);
    assert_eq!(f.commands(), before + 3);
    assert_eq!(f.original_count(task.request.command_id), 1);
    assert!(Arc::ptr_eq(
        &task,
        &admit(&f.activity, &f.runtime, request.clone()).unwrap()
    ));
    task.spawn().unwrap();
    assert_eq!(joined(&task).request_digest, request.digest().unwrap());
    assert_eq!(f.commands(), before + 3);
    assert_eq!(f.original_count(task.request.command_id), 1);
    let mut changed = request.clone();
    changed.operation = SimulationOperation::StopTeam;
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
    acknowledge(&f.activity, request.command_id, view.publication.unwrap()).unwrap();
    let original = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    stop(&f.activity, request.command_id).unwrap();
    original.spawn().unwrap();
    let historical = joined(&original);
    assert!(historical.error.is_none());
    assert_eq!(historical.snapshot.unwrap().revision, 2);
    assert_eq!(f.commands(), before + 3);
    assert_eq!(f.original_count(task.request.command_id), 1);
}
#[test]
fn stopped_before_release_and_replaced_source_never_apply_a_new_transition() {
    let f = Fixture::new();
    let request = f.request();
    let before = f.commands();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    stop(&f.activity, request.command_id).unwrap();
    task.spawn().unwrap();
    let view = joined(&task);
    assert!(view.stopped && view.snapshot.is_none() && view.error.is_some());
    assert_eq!(f.commands(), before);
    let other = Fixture::new();
    let source_task = admit(&other.activity, &other.runtime, other.request()).unwrap();
    let new = f.runtime.lock().unwrap().service.clone();
    other.runtime.lock().unwrap().service = new;
    source_task.spawn().unwrap();
    assert!(joined(&source_task).snapshot.is_none());
    assert_eq!(f.commands(), before);
}
#[test]
fn actual_tls_join_keeps_status_and_stop_responsive_before_metadata_ack() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let (release, wait) = mpsc::channel();
    *task.cleanup.lock().unwrap() = Some(TlsCleanup {
        entered: Arc::clone(&entered),
        wait,
    });
    task.spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while !entered.load(Ordering::Acquire) {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(1));
    }
    let activity = Arc::clone(&f.activity);
    let id = request.command_id;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        stop(&activity, id).unwrap();
        let end = Instant::now() + Duration::from_secs(2);
        loop {
            if let Ok(v) = status(&activity, id) {
                tx.send(v).unwrap();
                break;
            }
            assert!(Instant::now() < end);
            std::thread::yield_now();
        }
    });
    let observed = rx.recv_timeout(Duration::from_secs(2));
    let _ = release.send(());
    let pending = observed.unwrap();
    assert!(
        pending.stopped
            && !pending.joined
            && pending.snapshot.is_none()
            && pending.publication.is_none()
    );
    let complete = joined(&task);
    assert!(complete.joined);
    assert!(complete.snapshot.is_some());
}
#[test]
fn partial_original_and_replaced_control_cannot_be_rebound_or_acknowledged() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    task.spawn().unwrap();
    let view = joined(&task);
    f.activity
        .simulation_controls
        .lock()
        .unwrap()
        .insert(request.command_id, Arc::new(AtomicBool::new(false)));
    assert!(acknowledge(&f.activity, request.command_id, view.publication.unwrap()).is_err());
    assert!(admit(&f.activity, &f.runtime, request.clone()).is_err());
    f.activity
        .inner
        .lock()
        .unwrap()
        .simulation_tasks
        .remove(&request.command_id);
    assert!(admit(&f.activity, &f.runtime, request).is_err());
    assert_eq!(f.activity.inner.lock().unwrap().resources.len(), 1);
}
#[test]
fn joined_unknown_effect_cannot_acknowledge_or_release_the_original_scope() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    // This is a negative custody fixture only; no snapshot or successful
    // publication is fabricated. The real thread below returns an unknown error.
    task.effect_entered.store(true, Ordering::Release);
    {
        let mut reply = task.reply.lock().unwrap();
        reply.join.attempted = true;
        reply.join.original = Some(request.command_id);
        reply.join.handle = Some(std::thread::spawn(|| {
            Err("original commit outcome unknown".into())
        }));
        consent_join::retain_observer(&mut reply.join).unwrap();
    }
    let result = joined(&task);
    assert!(result.recovery_required && result.snapshot.is_none());
    assert!(acknowledge(&f.activity, request.command_id, result.publication.unwrap()).is_err());
    assert!(f
        .activity
        .inner
        .lock()
        .unwrap()
        .resources
        .contains_key(&(Family::SimulationCommand, request.command_id)));
    assert!(Arc::ptr_eq(
        &task,
        &admit(&f.activity, &f.runtime, request).unwrap()
    ));
}

pub(super) struct BoundaryPause {
    entered: mpsc::Sender<()>,
    released: mpsc::Receiver<()>,
}
impl BoundaryPause {
    pub(super) fn wait(self) -> Result<()> {
        self.entered.send(()).map_err(|_| UNAVAILABLE)?;
        self.released.recv().map_err(|_| UNAVAILABLE.into())
    }
}
fn at_boundary(task: &Arc<Task>) -> mpsc::Sender<()> {
    let (entered, ready) = mpsc::channel();
    let (release, released) = mpsc::channel();
    *task.boundary.lock().unwrap() = Some(BoundaryPause { entered, released });
    task.spawn().unwrap();
    ready.recv_timeout(Duration::from_secs(10)).unwrap();
    release
}
fn observed_contention(task: &Task, deadline: Instant) {
    while task.contentions.load(Ordering::Acquire) == 0 {
        assert!(
            Instant::now() < deadline,
            "original source contention was not observed"
        );
        std::thread::yield_now();
    }
    assert!(!task.effect_entered.load(Ordering::Acquire));
    assert!(!task.returned.load(Ordering::Acquire));
}
#[test]
fn same_original_status_contention_waits_before_one_fixed_transition() {
    for control_map in [false, true] {
        let f = Fixture::new();
        let before = f.commands();
        let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
        let release = at_boundary(&task);
        let ledger = (!control_map).then(|| f.activity.inner.lock().unwrap());
        let controls = control_map.then(|| f.activity.simulation_controls.lock().unwrap());
        let deadline = Instant::now() + Duration::from_secs(10);
        release.send(()).unwrap();
        observed_contention(&task, deadline);
        // The original worker drops partial runtime/Store/native guards while
        // the status-owned map remains busy. It never reparses or respawns.
        loop {
            if f.runtime.try_lock().is_ok() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "original runtime stayed held during contention"
            );
            std::thread::yield_now();
        }
        assert_eq!(f.commands(), before);
        if let Ok(view) = task.view() {
            assert!(!view.joined && !view.returned && view.snapshot.is_none());
        }
        drop(controls);
        drop(ledger);
        let view = joined(&task);
        assert!(view.error.is_none(), "{:?}", view.error);
        assert_eq!(view.snapshot.unwrap().revision, 2);
        assert_eq!(f.commands(), before + 3);
        assert_eq!(f.original_count(task.request.command_id), 1);
        task.spawn().unwrap();
        assert_eq!(f.commands(), before + 3);
        assert_eq!(f.original_count(task.request.command_id), 1);
    }
}
#[test]
fn independent_stop_during_known_boundary_contention_never_enters_transition() {
    let f = Fixture::new();
    let before = f.commands();
    let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
    let release = at_boundary(&task);
    let ledger = f.activity.inner.lock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    release.send(()).unwrap();
    observed_contention(&task, deadline);
    stop(&f.activity, task.original).unwrap();
    let view = joined(&task);
    assert!(view.stopped && view.error.is_some() && view.snapshot.is_none());
    assert!(!view.recovery_required);
    assert!(!task.effect_entered.load(Ordering::Acquire));
    assert_eq!(f.commands(), before);
    drop(ledger);
}
#[test]
fn poisoned_or_replaced_control_is_invalid_not_retryable_contention() {
    for poison in [false, true] {
        let f = Fixture::new();
        let before = f.commands();
        let task = admit(&f.activity, &f.runtime, f.request()).unwrap();
        let release = at_boundary(&task);
        if poison {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _held = f.activity.simulation_controls.lock().unwrap();
                panic!("fixed negative control poison fixture");
            }));
        } else {
            f.activity
                .simulation_controls
                .lock()
                .unwrap()
                .insert(task.original, Arc::new(AtomicBool::new(false)));
        }
        release.send(()).unwrap();
        let view = joined(&task);
        assert!(view.error.is_some() && view.snapshot.is_none());
        assert!(!task.effect_entered.load(Ordering::Acquire));
        assert_eq!(task.contentions.load(Ordering::Acquire), 0);
        assert_eq!(f.commands(), before);
    }
}
#[test]
fn stopped_historical_original_survives_status_contention_without_new_write() {
    let f = Fixture::new();
    let request = f.request();
    let task = admit(&f.activity, &f.runtime, request.clone()).unwrap();
    task.spawn().unwrap();
    let completed = joined(&task);
    assert_eq!(completed.snapshot.as_ref().unwrap().revision, 2);
    acknowledge(
        &f.activity,
        request.command_id,
        completed.publication.unwrap(),
    )
    .unwrap();
    let before = f.commands();
    let historical = admit(&f.activity, &f.runtime, request).unwrap();
    stop(&f.activity, historical.original).unwrap();
    let release = at_boundary(&historical);
    let ledger = f.activity.inner.lock().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    release.send(()).unwrap();
    observed_contention(&historical, deadline);
    drop(ledger);
    let result = joined(&historical);
    assert!(result.stopped && result.error.is_none());
    assert_eq!(result.snapshot.unwrap().revision, 2);
    assert_eq!(f.commands(), before);
}
