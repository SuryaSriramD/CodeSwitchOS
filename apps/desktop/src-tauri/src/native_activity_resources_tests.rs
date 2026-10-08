use super::*;
use crate::application_lock::ApplicationOwnership;
use codeswitch_storage::{BackupError, RetainedApplicationLock, Store};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

pub(crate) struct Fixture {
    pub(crate) service: Arc<CoordinatorService>,
    pub(crate) session: Arc<CoreSession>,
    pub(crate) blobs: Arc<BlobStore>,
    pub(crate) lease: ApplicationLockLease,
    owners: ApplicationOwnership,
    base: PathBuf,
    selected: PathBuf,
    _temporary: tempfile::TempDir,
}
impl Fixture {
    pub(crate) fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let base = directory(&temporary.path().join("base"));
        let selected = directory(&temporary.path().join("selected"));
        let owners = ApplicationOwnership {
            base: RetainedApplicationLock::acquire(&base).unwrap(),
            selected: Some(RetainedApplicationLock::acquire(&selected).unwrap()),
        };
        let lease = owners.lease().unwrap();
        let service = Arc::new(CoordinatorService::new(
            Store::open(selected.join("state.db"), &[71; 32]).unwrap(),
        ));
        let session = Arc::new(service.begin_execution_lifecycle().unwrap());
        let blobs = Arc::new(BlobStore::open(selected.join("blobs"), &[71; 32]).unwrap());
        Self {
            service,
            session,
            blobs,
            lease,
            owners,
            base,
            selected,
            _temporary: temporary,
        }
    }
    pub(crate) fn ticket(
        &self,
        owner: &Arc<NativeActivity>,
        family: Family,
        scope: Scope,
    ) -> Ticket {
        let mut ticket = owner.admit(family, Uuid::new_v4()).unwrap();
        ticket
            .bind_original(
                &self.service,
                &self.session,
                &self.blobs,
                &self.lease,
                scope,
            )
            .unwrap();
        ticket.begin().unwrap();
        ticket
    }
    pub(crate) fn runtime(&self) -> Arc<Mutex<crate::DesktopRuntime>> {
        Arc::new(Mutex::new(crate::DesktopRuntime {
            service: Arc::clone(&self.service),
            execution_session: Arc::clone(&self.session),
            blobs: Arc::clone(&self.blobs),
            capture_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
            recovery: crate::recovery::RecoveryJob::new(),
            _inbox_owner: None,
            application_directory: self.selected.clone(),
            workspace_root: self.selected.join("workspaces"),
            _application_ownership: None,
            _application_lock: self.lease.try_clone().unwrap(),
        }))
    }
}
fn directory(path: &Path) -> PathBuf {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    path.canonicalize().unwrap()
}
fn busy(path: &Path) {
    assert!(matches!(
        RetainedApplicationLock::acquire(path),
        Err(BackupError::Busy)
    ));
}

#[test]
fn exact_original_binding_cannot_be_rebound_even_before_effect() {
    let first = Fixture::new();
    let other = Fixture::new();
    let owner = NativeActivity::new();
    let mut ticket = owner.admit(Family::Recovery, Uuid::new_v4()).unwrap();
    let resources = ticket
        .bind_original(
            &first.service,
            &first.session,
            &first.blobs,
            &first.lease,
            Scope::Recovery,
        )
        .unwrap();
    assert!(Arc::ptr_eq(resources.service(), &first.service));
    assert!(Arc::ptr_eq(resources.session(), &first.session));
    assert!(Arc::ptr_eq(&resources._blobs, &first.blobs));
    for (service, session, blobs, lease) in [
        (&other.service, &first.session, &first.blobs, &first.lease),
        (&first.service, &other.session, &first.blobs, &first.lease),
        (&first.service, &first.session, &other.blobs, &first.lease),
        (&first.service, &first.session, &first.blobs, &other.lease),
        (&first.service, &first.session, &first.blobs, &first.lease),
    ] {
        assert!(ticket
            .bind_original(service, session, blobs, lease, Scope::Recovery)
            .is_err());
    }
    ticket.begin().unwrap();
    assert!(ticket.begin().is_err());
    let capture = owner.collect().unwrap();
    let observation = capture.observe().unwrap();
    assert!(Arc::ptr_eq(
        observation.resources.values().next().unwrap(),
        &resources
    ));
}

#[test]
fn binding_rejects_wrong_family_and_invalidates_prior_collection() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let mut ticket = owner.admit(Family::Inbox, Uuid::new_v4()).unwrap();
    let capture = owner.collect().unwrap();
    let before = capture.observe().unwrap();
    assert!(ticket
        .bind_original(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease,
            Scope::Recovery
        )
        .is_err());
    capture.revalidate(&before).unwrap();
    ticket
        .bind_original(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease,
            Scope::Inbox,
        )
        .unwrap();
    assert!(capture.revalidate(&before).is_err());
    let bound = capture.observe().unwrap();
    capture.revalidate(&bound).unwrap();
    ticket.begin().unwrap();
    assert!(capture.revalidate(&bound).is_err());
}

#[test]
fn lost_handoff_retains_original_resources_and_both_locks() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let ticket = fixture.ticket(&owner, Family::Recovery, Scope::Recovery);
    let weak_service = Arc::downgrade(&fixture.service);
    let weak_blobs = Arc::downgrade(&fixture.blobs);
    let Fixture {
        service,
        session,
        blobs,
        lease,
        owners,
        base,
        selected,
        _temporary,
    } = fixture;
    let handoff = Box::new(move || {
        let _whole_original = ticket;
    });
    drop(service);
    drop(session);
    drop(blobs);
    drop(lease);
    drop(owners);
    drop(handoff); // The queued native closure was never entered.
    busy(&base);
    busy(&selected);
    assert!(weak_service.upgrade().is_some());
    assert!(weak_blobs.upgrade().is_some());
    let capture = owner.collect().unwrap();
    let observation = capture.observe().unwrap();
    assert_eq!(observation.entries()[0].state, State::LostRecoveryRequired);
    assert_eq!(observation.resources.len(), 1);
    assert!(!observation.missing_coverage().is_empty());
    drop(observation);
    drop(capture);
    drop(owner);
    assert!(weak_service.upgrade().is_none());
    assert!(weak_blobs.upgrade().is_none());
    let _base = RetainedApplicationLock::acquire(&base).unwrap();
    let _selected = RetainedApplicationLock::acquire(&selected).unwrap();
}

#[test]
fn return_keeps_custody_while_pre_effect_refusal_removes_only_its_original() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    fixture
        .ticket(&owner, Family::Inbox, Scope::Inbox)
        .scope_returned()
        .unwrap();
    let mut refused = owner.admit(Family::Recovery, Uuid::new_v4()).unwrap();
    refused
        .bind_original(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease,
            Scope::Recovery,
        )
        .unwrap();
    refused.refuse_before_effect().unwrap();
    let capture = owner.collect().unwrap();
    let observation = capture.observe().unwrap();
    assert_eq!(observation.entries().len(), 1);
    assert_eq!(observation.resources.len(), 1);
    assert_eq!(
        observation.entries()[0].state,
        State::ReturnedRecoveryRequired
    );
}

#[test]
fn resource_custody_revalidation_checks_original_pointer_not_only_generation() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let _ticket = fixture.ticket(&owner, Family::Inbox, Scope::Inbox);
    let capture = owner.collect().unwrap();
    let mut observation = capture.observe().unwrap();
    observation.resources.clear(); // Tamper only with a test-private observation.
    assert!(capture.revalidate(&observation).is_err());
    assert_eq!(capture.observe().unwrap().resources.len(), 1);
}

#[test]
fn request_binding_is_bounded_and_changes_with_original_request_revision() {
    let mut request: codeswitch_orchestrator::worker_request::PrepareAssignmentWorkerRequest =
        serde_json::from_value(serde_json::json!({
            "commandId":"native-activity", "jobId":Uuid::new_v4(), "expectedJobRevision":1
        }))
        .unwrap();
    let original = Scope::worker(&request).unwrap();
    request.expected_job_revision = 2;
    assert_ne!(Scope::worker(&request).unwrap(), original);
    assert!(digest(&"x".repeat(16 * 1024)).is_err());
}

#[test]
fn closed_setup_epoch_refuses_real_recovery_and_inbox_admission_before_threads() {
    let fixture = Fixture::new();
    let activity = NativeActivity::new();
    let recovery = crate::recovery::RecoveryJob::with_activity(Arc::clone(&activity));
    let inbox = crate::inbox_ingestion::InboxIngestion::with_activity(Arc::clone(&activity));
    let collection = activity.collect().unwrap();
    let before = collection.observe().unwrap();
    assert!(recovery
        .start(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease
        )
        .is_err());
    assert!(inbox
        .start(
            &fixture.service,
            &fixture.session,
            &fixture.blobs,
            &fixture.lease
        )
        .is_err());
    collection.revalidate(&before).unwrap();
    assert!(before.entries().is_empty());
    assert!(before.resources.is_empty());
    assert!(matches!(
        recovery.status().unwrap().phase,
        crate::recovery::RecoveryJobPhase::Idle
    ));
    assert!(matches!(
        inbox.status().unwrap().phase,
        crate::inbox_ingestion::InboxIngestionPhase::Idle
    ));
}
