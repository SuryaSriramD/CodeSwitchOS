//! Real startup metadata and retained application locks. No provider process,
//! authentication, inference or runtime qualification is supplied by these tests.
use super::*;
use codeswitch_storage::{BlobStore, RetainedApplicationLock, Store};
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
const KEY: [u8; 32] = [219; 32];
struct Fixture {
    _directory: tempfile::TempDir,
    root: PathBuf,
    _lock: RetainedApplicationLock,
    locks: ApplicationLockLease,
    _blobs: BlobStore,
    service: CoordinatorService,
    session: CoreSession,
    startup: StartupControl,
    creation: Option<FreshProviderConnectionsBootstrap>,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = directory.path().canonicalize().unwrap();
        let lock = RetainedApplicationLock::acquire(&root).unwrap();
        let locks = ApplicationLockLease::Retained {
            selected: None,
            base: lock.lease().unwrap(),
        };
        let store = Store::open(root.join("projects.db"), &KEY).unwrap();
        let blobs = BlobStore::open(root.join("blobs"), &KEY).unwrap();
        let startup = StartupControl::new();
        let creation = startup.retain_release_cohort_and_prepare_provider(&store, &locks, &blobs);
        assert!(creation.is_some());
        let service =
            CoordinatorService::new_for_application(store, root.join("workspaces")).unwrap();
        let session = service.begin_execution_lifecycle().unwrap();
        Self {
            _directory: directory,
            root,
            _lock: lock,
            locks,
            _blobs: blobs,
            service,
            session,
            startup,
            creation,
        }
    }
    fn initialize(&mut self) {
        self.startup.initialize_provider_connections(
            &self.service,
            &self.session,
            &self.locks,
            self.creation.take(),
        );
    }
    fn observation(&self) -> Observation {
        self.startup.provider_connections.lock().unwrap().clone()
    }
    fn count(&self) -> i64 {
        let c = rusqlite::Connection::open(self.root.join("projects.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "db".repeat(32)))
            .unwrap();
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
            .unwrap()
    }
}
#[test]
fn actual_creation_core_and_lost_reply_join_one_original_before_ready() {
    for lost in [false, true] {
        let mut f = Fixture::new();
        let original = f.creation.as_ref().unwrap().original_request_id();
        assert!(f.service.connections().is_err());
        LOSE_REPLY.set(lost);
        f.initialize();
        assert_eq!(f.observation().phase, Phase::Ready);
        assert_eq!(f.observation().original, Some(original));
        let current = f.service.connections().unwrap();
        assert_eq!(current.revision, 1);
        assert!(current.connections.is_empty());
        assert_eq!(
            f.service
                .read_original_provider_connection_initialization(&f.session, original)
                .unwrap(),
            Some(current)
        );
        let after = f.count();
        f.initialize();
        assert_eq!(f.count(), after);
        // Admission is initialized only after provider metadata, matching the
        // real unpublished startup ordering. Its writes preserve currentness.
        f.startup.initialize_admission(&f.service, &f.session);
        assert_eq!(f.service.connections().unwrap().revision, 1);
    }
}
#[test]
fn cold_startup_rewarms_existing_activation_without_another_original() {
    let mut f = Fixture::new();
    f.initialize();
    let original = f.observation().original.unwrap();
    let after = f.count();
    let reopened = CoordinatorService::new_for_application(
        Store::open(f.root.join("projects.db"), &KEY).unwrap(),
        f.root.join("workspaces"),
    )
    .unwrap();
    let session = reopened.begin_execution_lifecycle().unwrap();
    assert!(
        reopened.connections().is_err(),
        "reopen never restores a current cache"
    );
    let before_warm = f.count();
    assert!(
        before_warm > after,
        "only actual new Core metadata was published"
    );
    let startup = StartupControl::new();
    startup.initialize_provider_connections(&reopened, &session, &f.locks, None);
    assert_eq!(
        startup.provider_connections.lock().unwrap().phase,
        Phase::Ready
    );
    assert_eq!(startup.provider_connections.lock().unwrap().original, None);
    assert_eq!(
        f.count(),
        before_warm,
        "cold current collection is read-only"
    );
    assert_eq!(reopened.connections().unwrap().revision, 1);
    assert_eq!(
        reopened
            .read_original_provider_connection_initialization(&session, original)
            .unwrap()
            .unwrap()
            .revision,
        1
    );
}
#[test]
fn stopped_or_unavailable_creation_keeps_app_open_without_default_registry() {
    for stopped in [false, true] {
        let mut f = Fixture::new();
        if stopped {
            f.startup.stop_token().cancel();
        } else {
            f.creation = None;
        }
        let before = f.count();
        f.initialize();
        assert_eq!(f.observation().phase, Phase::Unavailable);
        assert!(f.observation().detail.unwrap().contains("read-only"));
        assert!(f.service.connections().is_err());
        assert_eq!(f.count(), before);
        // Core and its historical metadata remain open; unavailable activation
        // does not manufacture an empty registry or tear down the application.
        assert!(f
            .service
            .prepare_provider_connection_inspection(&f.session)
            .unwrap()
            .is_none());
    }
}
#[test]
fn extra_current_core_cannot_reuse_fresh_two_original_derivative() {
    let mut f = Fixture::new();
    f.session = f.service.begin_execution_lifecycle().unwrap();
    let before = f.count();
    f.initialize();
    assert_eq!(f.observation().phase, Phase::Unavailable);
    assert!(f.service.connections().is_err());
    assert_eq!(f.count(), before);
    let original = f.observation().original.unwrap();
    assert!(f
        .service
        .read_original_provider_connection_initialization(&f.session, original)
        .unwrap()
        .is_none());
}
