use super::*;
use codeswitch_storage::{CommitInventory, InventoryAttribution, InventoryOwnership, Store};
struct Fixture {
    _dir: tempfile::TempDir,
    runtime: Arc<Mutex<DesktopRuntime>>,
    activity: Arc<NativeActivity>,
}
impl Fixture {
    fn new() -> Self {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let native =
            crate::runtime_policy_fixture::provider_current_backend(dir.path(), &[214; 32]);
        let runtime = Arc::new(Mutex::new(DesktopRuntime {
            service: native.service,
            execution_session: native.session,
            blobs: native.blobs,
            capture_busy: Arc::new(AtomicBool::new(false)),
            capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
            recovery: crate::recovery::RecoveryJob::new(),
            _inbox_owner: None,
            application_directory: dir.path().canonicalize().unwrap(),
            workspace_root: native.workspace_root,
            _application_ownership: None,
            _application_lock: native._application_lock,
        }));
        Self {
            _dir: dir,
            runtime,
            activity: NativeActivity::new(),
        }
    }
    fn counts(&self) -> (u64, u64, u64) {
        let db = rusqlite::Connection::open(self._dir.path().join("projects.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "d6".repeat(32)))
            .unwrap();
        db.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
    }
    fn invalidate_with_owned_write(&self) {
        let store = Store::open(self._dir.path().join("projects.db"), &[214; 32]).unwrap();
        let app = InventoryAttribution {
            ownership: InventoryOwnership {
                application: true,
                projects: vec![],
            },
            resources: vec![],
        };
        store
            .commit_with_inventory(
                "provider-current-inspection-fixture",
                0,
                &Uuid::new_v4().to_string(),
                &serde_json::json!({"revision":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: app.clone(),
                    command: app,
                    companions: Default::default(),
                    events: vec![],
                },
            )
            .unwrap();
        assert!(self.runtime.lock().unwrap().service.connections().is_err());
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
thread_local! {static CLEANUP: std::cell::RefCell<Option<TlsCleanup>> = const {std::cell::RefCell::new(None)};}
pub(super) fn install_cleanup(value: TlsCleanup) {
    CLEANUP.with(|slot| *slot.borrow_mut() = Some(value));
}
fn completed(task: &Task) -> View {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(view) = task.view() {
            if view.joined {
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "native read-only original did not join"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}
#[test]
fn actual_cold_inspection_waits_for_genuine_join_and_retains_original_until_ack() {
    let f = Fixture::new();
    f.invalidate_with_owned_write();
    let before = f.counts();
    let original = Uuid::new_v4();
    let task = admit(&f.activity, &f.runtime, original).unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let (release, wait) = mpsc::channel();
    *task.cleanup.lock().unwrap() = Some(TlsCleanup {
        entered: Arc::clone(&entered),
        wait,
    });
    task.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !entered.load(Ordering::Acquire) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(task.returned.load(Ordering::Acquire));
    let pending = task.view().unwrap();
    assert!(!pending.joined && pending.revision.is_none() && pending.publication.is_none());
    assert!(f.runtime.try_lock().is_ok() && f.activity.inner.try_lock().is_ok());
    let token = task.reply.lock().unwrap().publication;
    assert!(acknowledge(&f.activity, original, token).is_err());
    assert!(Arc::ptr_eq(
        &task,
        &admit(&f.activity, &f.runtime, original).unwrap()
    ));
    release.send(()).unwrap();
    let view = completed(&task);
    assert!(view.error.is_none(), "{:?}", view.error);
    assert_eq!(view.revision, Some(1));
    assert_eq!(
        f.runtime
            .lock()
            .unwrap()
            .service
            .connections()
            .unwrap()
            .revision,
        1
    );
    assert!(acknowledge(&f.activity, original, Uuid::new_v4()).is_err());
    acknowledge(&f.activity, original, view.publication.unwrap()).unwrap();
    assert!(list(&f.activity).unwrap().is_empty());
    assert_eq!(f.counts(), before);
}
#[test]
fn stop_is_independent_and_completed_negative_read_does_not_write_or_refresh() {
    let f = Fixture::new();
    f.invalidate_with_owned_write();
    let before = f.counts();
    let original = Uuid::new_v4();
    let task = admit(&f.activity, &f.runtime, original).unwrap();
    let runtime = f.runtime.lock().unwrap();
    let ledger = f.activity.inner.lock().unwrap();
    let reply = task.reply.lock().unwrap();
    stop(&f.activity, original).unwrap();
    assert!(task.stopped.load(Ordering::Acquire));
    drop(reply);
    drop(ledger);
    drop(runtime);
    task.spawn().unwrap();
    let view = completed(&task);
    assert!(view.stopped && view.error.is_some() && view.revision.is_none());
    assert!(f.runtime.lock().unwrap().service.connections().is_err());
    assert_eq!(f.counts(), before);
}
#[test]
fn replaced_runtime_or_missing_registry_cannot_publish_current_success() {
    for replace in [false, true] {
        let f = Fixture::new();
        let original = Uuid::new_v4();
        let task = admit(&f.activity, &f.runtime, original).unwrap();
        if replace {
            let other = Fixture::new();
            f.runtime.lock().unwrap().service = Arc::clone(&other.runtime.lock().unwrap().service);
        } else {
            let db = rusqlite::Connection::open(f._dir.path().join("projects.db")).unwrap();
            db.pragma_update(None, "key", format!("x'{}'", "d6".repeat(32)))
                .unwrap();
            db.pragma_update(None, "foreign_keys", false).unwrap();
            assert_eq!(
                db.execute(
                    "DELETE FROM projections WHERE projection_key='providers.connections.v1'",
                    []
                )
                .unwrap(),
                1
            );
        }
        let before = f.counts();
        task.spawn().unwrap();
        let view = completed(&task);
        assert!(view.error.is_some() && view.revision.is_none());
        assert_eq!(f.counts(), before);
    }
}
#[test]
fn bounded_originals_and_partial_surviving_custody_refuse_retirement() {
    let f = Fixture::new();
    let tasks: Vec<_> = (0..ACTIVE)
        .map(|_| admit(&f.activity, &f.runtime, Uuid::new_v4()).unwrap())
        .collect();
    assert!(admit(&f.activity, &f.runtime, Uuid::new_v4()).is_err());
    let original = tasks[0].original;
    f.activity
        .inner
        .lock()
        .unwrap()
        .provider_connection_tasks
        .remove(&original);
    let prior_entry =
        f.activity.inner.lock().unwrap().entries[&(Family::ProviderConnections, original)].clone();
    let prior_resource = Arc::clone(
        &f.activity.inner.lock().unwrap().resources[&(Family::ProviderConnections, original)],
    );
    let prior_control =
        Arc::clone(&f.activity.provider_connection_controls.lock().unwrap()[&original]);
    assert!(acknowledge(&f.activity, original, Uuid::new_v4()).is_err());
    assert!(admit(&f.activity, &f.runtime, original).is_err());
    assert!(submit(&f.activity, &f.runtime, original).is_err());
    let inner = f.activity.inner.lock().unwrap();
    assert!(!inner.provider_connection_tasks.contains_key(&original));
    assert_eq!(
        inner.entries[&(Family::ProviderConnections, original)],
        prior_entry
    );
    assert!(Arc::ptr_eq(
        &inner.resources[&(Family::ProviderConnections, original)],
        &prior_resource
    ));
    assert!(Arc::ptr_eq(
        &f.activity.provider_connection_controls.lock().unwrap()[&original],
        &prior_control
    ));
}
