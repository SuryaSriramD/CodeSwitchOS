use super::*;
use crate::application_lock::ApplicationOwnership;
use crate::native_activity::{NativeActivity, State as ActivityState};
use codeswitch_storage::{BlobStore, RetainedApplicationLock};
use std::os::unix::fs::PermissionsExt;

fn activity(f: &Fixture, ledger: &Arc<NativeActivity>) -> workbench::Original {
    let root = f.dir.path().canonicalize().unwrap();
    // The original storage lock requires a private native application root.
    // tempfile's default permissions depend on umask; do not weaken that check.
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = ApplicationOwnership {
        base: RetainedApplicationLock::acquire(&root).unwrap(),
        selected: None,
    };
    let runtime = Arc::new(Mutex::new(DesktopRuntime {
        service: Arc::clone(&f.service),
        execution_session: Arc::clone(&f.session),
        blobs: Arc::new(BlobStore::open(root.join("blobs"), &[88; 32]).unwrap()),
        capture_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
        recovery: crate::recovery::RecoveryJob::new(),
        _inbox_owner: None,
        application_directory: root.clone(),
        workspace_root: root.join("workspaces"),
        _application_lock: owner.lease().unwrap(),
        _application_ownership: Some(owner),
    }));
    let workbench::Admission::New(pending) = workbench::admit(
        ledger,
        Family::Scm,
        f.request.request_id,
        f.request.scope.expected_project_id,
        &f.request,
    )
    .unwrap() else {
        panic!("fresh")
    };
    pending.bind_runtime(&runtime).unwrap()
}
fn completion(
    f: &Fixture,
    activity: workbench::Original,
) -> (owners::LiveOwner, SourceControlCompletion) {
    let owners::Admission::New(owner) = owners::admit(&f.registry, f.request.request_id) else {
        panic!("fresh")
    };
    owner.attach_activity(activity).unwrap();
    let work = f
        .service
        .prepare_source_control_operation(&f.session, &f.request)
        .unwrap()
        .work
        .unwrap();
    let completion = f
        .service
        .observe_source_control_completion(&f.session, work)
        .unwrap();
    (owner, completion)
}

#[test]
fn actual_git_completion_retains_same_activity_across_lost_persistence_reply() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let original = activity(&f, &ledger);
    let resources = Arc::clone(original.resources());
    let (owner, completion) = completion(&f, original);
    assert!(owner
        .complete(completion, |original| {
            f.service
                .persist_source_control_completion(&f.session, original)
                .unwrap();
            Err("fixture lost Store acknowledgment".into())
        })
        .is_err());
    drop(owner);
    assert!(Arc::ptr_eq(
        &owners::resources(&f.registry, f.request.request_id).unwrap(),
        &resources
    ));
    let capture = ledger.collect().unwrap();
    let before = capture.observe().unwrap();
    assert_eq!(before.entries()[0].state, ActivityState::Held);
    let result = inspect_owned(
        &activity_backend(&resources).unwrap(),
        &f.lookup(),
        &f.registry,
    )
    .unwrap()
    .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Succeeded);
    assert!(owners::resources(&f.registry, f.request.request_id).is_none());
    assert!(capture.revalidate(&before).is_err());
    // Git writer release does not prove descendant/activity settlement.
    assert_eq!(
        capture.observe().unwrap().entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}

#[test]
fn lost_native_git_observation_never_loses_its_activity_resources_or_replays() {
    let f = Fixture::new();
    let ledger = NativeActivity::new();
    let original = activity(&f, &ledger);
    let resources = Arc::clone(original.resources());
    let (owner, completion) = completion(&f, original);
    drop(completion);
    drop(owner);
    let capture = ledger.collect().unwrap();
    let view = capture.observe().unwrap();
    assert_eq!(view.entries()[0].state, ActivityState::LostRecoveryRequired);
    assert!(Arc::ptr_eq(resources.service(), &f.service));
    let observed = inspect_owned(
        &activity_backend(&resources).unwrap(),
        &f.lookup(),
        &f.registry,
    )
    .unwrap()
    .unwrap();
    assert_eq!(observed.phase, ScmOperationPhase::Unknown);
    assert!(matches!(
        workbench::admit(
            &ledger,
            Family::Scm,
            f.request.request_id,
            f.request.scope.expected_project_id,
            &f.request
        ),
        Ok(workbench::Admission::Existing)
    ));
    capture.revalidate(&view).unwrap();
}
