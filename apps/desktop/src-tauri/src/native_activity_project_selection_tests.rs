use super::*;
use crate::native_activity::resources::tests::Fixture as NativeSources;
use codeswitch_orchestrator::service::projects::ProjectOpenOperation;
struct Fixture {
    sources: NativeSources,
    activity: Arc<NativeActivity>,
    runtime: Arc<Mutex<DesktopRuntime>>,
    request: OpenProjectRequest,
    _project: tempfile::TempDir,
}
impl Fixture {
    fn new() -> Self {
        let sources = NativeSources::new();
        let runtime = sources.runtime();
        let activity = NativeActivity::new();
        let project = tempfile::tempdir().unwrap();
        let request = OpenProjectRequest {
            command_id: Uuid::new_v4().to_string(),
            expected_project_id: None,
            expected_project_revision: 0,
            expected_catalog_revision: 0,
            operation: ProjectOpenOperation::Register {
                name: "Retained selection".into(),
                root_path: project.path().to_string_lossy().into(),
            },
        };
        Self {
            sources,
            activity,
            runtime,
            request,
            _project: project,
        }
    }
    fn task(&self) -> Arc<Task> {
        admit(&self.activity, &self.runtime, self.request.clone()).unwrap()
    }
    fn identity(&self) -> Identity {
        Identity {
            command_id: Uuid::parse_str(&self.request.command_id).unwrap(),
        }
    }
    fn ack(&self, publication: Uuid) -> Result<()> {
        acknowledge(
            &self.activity,
            Acknowledge {
                command_id: self.identity().command_id,
                publication,
            },
        )
    }
}
fn completed(task: &Task) -> View {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(view) = task.view() {
            if view.joined {
                return view;
            }
        }
        assert!(Instant::now() < deadline, "original selection did not join");
        std::thread::sleep(Duration::from_millis(1));
    }
}
pub(super) struct Pause {
    entered: mpsc::SyncSender<()>,
    release: mpsc::Receiver<()>,
    panic: bool,
}
impl Pause {
    pub(super) fn wait(self) -> Result<()> {
        self.entered.send(()).map_err(|_| UNAVAILABLE)?;
        self.release
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| UNAVAILABLE)?;
        assert!(!self.panic, "intentional selection panic");
        Ok(())
    }
}
fn pause(task: &Task, panic: bool) -> (mpsc::Receiver<()>, mpsc::SyncSender<()>) {
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish) = mpsc::sync_channel(1);
    *task.before_commit.lock().unwrap() = Some(Pause {
        entered,
        release: finish,
        panic,
    });
    (wait, release)
}
pub(super) struct Cleanup(mpsc::SyncSender<()>, mpsc::Receiver<()>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        self.0.send(()).unwrap();
        self.1.recv_timeout(Duration::from_secs(5)).unwrap();
    }
}
thread_local! {static CLEANUP:std::cell::RefCell<Option<Cleanup>>=const{std::cell::RefCell::new(None)};}
pub(super) fn install_cleanup(cleanup: Cleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(cleanup));
}
#[test]
fn original_selection_joins_one_worker_and_ack_preserves_durable_receipt() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, false);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let duplicate = f.task();
    assert!(Arc::ptr_eq(&task, &duplicate));
    duplicate.spawn().unwrap();
    let mut changed = f.request.clone();
    if let ProjectOpenOperation::Register { name, .. } = &mut changed.operation {
        *name = "Changed".into();
    }
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
    assert!(f.ack(Uuid::new_v4()).is_err());
    release.send(()).unwrap();
    let view = completed(&task);
    assert!(view.returned);
    assert!(!view.recovery_required);
    let receipt = view.result.unwrap();
    assert_eq!(receipt.command_id, f.request.command_id);
    assert!(task.source.lock().unwrap().as_ref().unwrap().complete());
    f.ack(view.publication.unwrap()).unwrap();
    f.ack(view.publication.unwrap()).unwrap();
    assert!(list(&f.activity).unwrap().is_empty());
    assert!(admit(&f.activity, &f.runtime, f.request.clone()).is_err());
    let saved = f
        .sources
        .service
        .project_open_receipt(&f.sources.session, &f.request)
        .unwrap()
        .unwrap();
    assert!(saved.duplicate);
    assert_eq!(saved.project_id, receipt.project_id);
}
#[test]
fn selection_stop_sets_negative_control_while_activity_lock_is_held() {
    let f = Fixture::new();
    let task = f.task();
    let held = f.activity.inner.lock().unwrap();
    assert!(stop(&f.activity, f.identity()).is_err());
    assert!(task.stopped.load(Ordering::Acquire));
    drop(held);
    task.spawn().unwrap();
    let view = completed(&task);
    assert!(view.stopped);
    assert!(view.result.is_none());
    assert!(view.error.is_some());
    assert!(!view.recovery_required);
    f.ack(view.publication.unwrap()).unwrap();
    assert!(f
        .sources
        .service
        .project_open_receipt(&f.sources.session, &f.request)
        .unwrap()
        .is_none());
}
#[test]
fn selection_publication_waits_for_actual_tls_cleanup_and_observer_join() {
    let f = Fixture::new();
    let task = f.task();
    let (entered, wait) = mpsc::sync_channel(1);
    let (release, finish) = mpsc::sync_channel(1);
    *task.cleanup.lock().unwrap() = Some(Cleanup(entered, finish));
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let end = Instant::now() + Duration::from_millis(500);
    let view = task.view().unwrap();
    assert!(view.returned);
    assert!(!view.joined);
    assert!(view.result.is_none());
    assert!(view.publication.is_none());
    assert_eq!(list(&f.activity).unwrap().len(), 1);
    assert!(!stop(&f.activity, f.identity()).unwrap().joined);
    assert!(f.ack(Uuid::new_v4()).is_err());
    let mut next = f.request.clone();
    next.command_id = Uuid::new_v4().to_string();
    let next_task = admit(&f.activity, &f.runtime, next).unwrap();
    next_task.spawn().unwrap();
    assert!(
        Instant::now() < end,
        "foreground calls waited for OS cleanup"
    );
    release.send(()).unwrap();
    let result = completed(&task);
    assert!(result.joined);
    assert!(result.result.is_some());
    f.ack(result.publication.unwrap()).unwrap();
    let next = completed(&next_task);
    assert!(next.result.is_none());
    assert!(next.publication.is_some());
    acknowledge(
        &f.activity,
        Acknowledge {
            command_id: next_task.original,
            publication: next.publication.unwrap(),
        },
    )
    .unwrap();
}
#[test]
fn selection_panic_retains_original_without_publication_or_ack() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, true);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    release.send(()).unwrap();
    let view = completed(&task);
    assert!(view.recovery_required);
    assert!(view.result.is_none());
    assert!(view.publication.is_none());
    assert!(f.ack(Uuid::new_v4()).is_err());
    assert!(Arc::ptr_eq(&task, &f.task()));
}
#[test]
fn selection_changed_source_before_fixed_commit_is_retained_uncertain() {
    let f = Fixture::new();
    let task = f.task();
    let (wait, release) = pause(&task, false);
    task.spawn().unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let database = f
        .runtime
        .lock()
        .unwrap()
        .application_directory
        .join("state.db");
    let store = codeswitch_storage::Store::open(database, &[71; 32]).unwrap();
    store
        .commit(
            "test.selection.source-change",
            0,
            &Uuid::new_v4().to_string(),
            &serde_json::json!({"revision":1}),
            &[],
        )
        .unwrap();
    release.send(()).unwrap();
    let view = completed(&task);
    assert!(view.result.is_none());
    assert!(view.recovery_required);
    assert!(view.publication.is_none());
    assert!(f.ack(Uuid::new_v4()).is_err());
    assert!(f
        .sources
        .service
        .project_open_receipt(&f.sources.session, &f.request)
        .unwrap()
        .is_none());
}
#[test]
fn selection_list_refuses_missing_registry_pair_instead_of_false_absence() {
    let f = Fixture::new();
    let task = f.task();
    f.activity
        .inner
        .lock()
        .unwrap()
        .project_selections
        .remove(&task.original);
    assert!(list(&f.activity).is_err());
    assert!(admit(&f.activity, &f.runtime, f.request.clone()).is_err());
}
#[test]
fn selection_rejects_changed_runtime_and_noncanonical_request_identity() {
    let f = Fixture::new();
    let task = f.task();
    let other = NativeSources::new();
    assert!(admit(&f.activity, &other.runtime(), f.request.clone()).is_err());
    assert!(!task.returned.load(Ordering::Acquire));
    let mut changed = f.request.clone();
    changed.command_id = changed.command_id.to_uppercase();
    assert!(admit(&f.activity, &f.runtime, changed).is_err());
}
#[test]
fn selection_legacy_adapter_awaits_actual_observer_and_retains_recovery_entry() {
    let f = Fixture::new();
    let receipt =
        tauri::async_runtime::block_on(open(&f.activity, &f.runtime, f.request.clone())).unwrap();
    let view = status(&f.activity, f.identity()).unwrap();
    assert!(view.joined);
    assert_eq!(view.result.unwrap().project_id, receipt.project_id);
    assert_eq!(list(&f.activity).unwrap().len(), 1);
    f.ack(view.publication.unwrap()).unwrap();
}

#[test]
fn canonical_selection_codec_matches_the_renderer_unicode_fixture() {
    let request = OpenProjectRequest {
        command_id: "11111111-1111-4111-8111-111111111111".into(),
        expected_project_id: None,
        expected_project_revision: 0,
        expected_catalog_revision: 0,
        operation: ProjectOpenOperation::Register {
            name: "Project 世界".into(),
            root_path: "/projects/example".into(),
        },
    };
    let (original, digest) = request_digest(&request).unwrap();
    assert_eq!(original.to_string(), request.command_id);
    assert_eq!(
        digest,
        "89561d5053cff6e8e0a2a45ed6b59ddac66428ce346d23cac9ab0cac7c7ed1fc"
    );
}
