use super::*;
use crate::native_activity::resources::tests::Fixture;
use crate::native_activity::{NativeActivity, State as ActivityState};
use codeswitch_orchestrator::{Actor, Command, Operation};

struct FileFixture {
    native: Fixture,
    root: tempfile::TempDir,
    request: FileEntryRequest,
    activity: Arc<NativeActivity>,
}
impl FileFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let root = tempfile::tempdir().unwrap();
        let project = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Live file activity".into(),
                    root_path: root.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        let project_id = project.project.unwrap().id.parse().unwrap();
        let binding = native
            .service
            .resolve_working_copy(&native.session, project_id, "original")
            .unwrap()
            .binding;
        Self {
            native,
            root,
            activity: NativeActivity::new(),
            request: FileEntryRequest {
                project_id,
                original_project_revision: project.revision,
                requested_binding: Some(binding),
                command_id: Uuid::new_v4(),
                operation: EntryOperation::CreateFile {
                    path: "created.txt".into(),
                },
            },
        }
    }
    fn original(&self, request: &FileEntryRequest) -> workbench::Original {
        let workbench::Admission::New(pending) = workbench::admit(
            &self.activity,
            Family::FileEntry,
            request.command_id,
            request.project_id,
            request,
        )
        .unwrap() else {
            panic!("fresh native file scope")
        };
        pending.bind_runtime(&self.native.runtime()).unwrap()
    }
    fn backend(&self) -> Backend {
        Backend::open(&self.native.runtime()).unwrap()
    }
}

#[test]
fn actual_synchronous_result_and_original_release_retire_only_this_file_scope() {
    let f = FileFixture::new();
    let original = f.original(&f.request);
    let weak = Arc::downgrade(original.resources());
    assert!(matches!(
        perform_entry(original, f.request.clone()).unwrap(),
        EntryChangeResponse::Completed(_)
    ));
    assert!(f.root.path().join("created.txt").is_file());
    let view = f
        .native
        .service
        .inspect_file_entry(
            &f.native.session,
            f.request.project_id,
            f.request.command_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(view.phase, FileEntryPhase::Completed);
    assert!(!view.write_fence_retained);
    assert!(weak.upgrade().is_none());
    assert!(f
        .activity
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries()
        .is_empty());
}

#[test]
fn historical_completed_result_cannot_issue_a_new_live_file_settlement_proof() {
    let f = FileFixture::new();
    perform_entry(f.original(&f.request), f.request.clone()).unwrap();
    std::fs::write(f.root.path().join("created.txt"), "later human content").unwrap();
    let activity = f.original(&f.request);
    let (response, proof) = observe_entry(&activity, &f.request).unwrap();
    assert!(matches!(response, EntryChangeResponse::Completed(_)));
    assert!(proof.is_none());
    activity.returned().unwrap();
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("created.txt")).unwrap(),
        "later human content"
    );
    let view = f.activity.collect().unwrap().observe().unwrap();
    assert_eq!(
        view.entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}

#[test]
fn lost_terminal_persistence_after_real_effect_preserves_activity_and_original_fence() {
    let f = FileFixture::new();
    let runtime = f.native.runtime();
    let db_path = runtime
        .lock()
        .unwrap()
        .application_directory
        .join("state.db");
    let db = rusqlite::Connection::open(db_path).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    db.execute_batch("CREATE TRIGGER reject_file_terminal BEFORE INSERT ON projections WHEN NEW.projection_key LIKE 'file.entry.v1.%' AND json_extract(NEW.value_json,'$.view.phase')='completed' BEGIN SELECT RAISE(ABORT,'fixture terminal persistence failure'); END;").unwrap();
    assert!(perform_entry(f.original(&f.request), f.request.clone()).is_err());
    assert!(f.root.path().join("created.txt").is_file());
    let view = f
        .native
        .service
        .inspect_file_entry(
            &f.native.session,
            f.request.project_id,
            f.request.command_id,
        )
        .unwrap()
        .unwrap();
    assert!(view.write_fence_retained);
    std::fs::write(f.root.path().join("created.txt"), "must not replay").unwrap();
    assert!(existing_entry(&f.backend(), &f.request).is_err());
    assert_eq!(
        std::fs::read_to_string(f.root.path().join("created.txt")).unwrap(),
        "must not replay"
    );
    assert_eq!(
        f.activity.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}

#[test]
fn genuine_file_completion_cannot_retire_foreign_resource_or_ticket() {
    let f = FileFixture::new();
    let original = f.original(&f.request);
    let (_, proof) = observe_entry(&original, &f.request).unwrap();
    let proof = proof.unwrap();
    let other = Fixture::new();
    let ledger = NativeActivity::new();
    let workbench::Admission::New(pending) = workbench::admit(
        &ledger,
        Family::FileEntry,
        f.request.command_id,
        f.request.project_id,
        &f.request,
    )
    .unwrap() else {
        panic!("fresh")
    };
    let foreign = pending.bind_runtime(&other.runtime()).unwrap();
    assert!(foreign.settle_file(proof).is_err());
    assert_eq!(
        ledger.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::LostRecoveryRequired
    );
    drop(original);
    assert_eq!(
        f.activity.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::LostRecoveryRequired
    );
}

#[test]
fn live_non_admission_and_same_uuid_changed_input_never_retire_from_missing_rows() {
    let f = FileFixture::new();
    let mut request = f.request.clone();
    request.operation = EntryOperation::CreateFile {
        path: "../invalid".into(),
    };
    assert!(matches!(
        perform_entry(f.original(&request), request.clone()).unwrap(),
        EntryChangeResponse::NotAdmitted { .. }
    ));
    assert!(!f.root.path().join("created.txt").exists());
    assert!(existing_entry(&f.backend(), &f.request).is_err());
    let view = f.activity.collect().unwrap().observe().unwrap();
    assert_eq!(
        view.entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}

#[test]
fn synchronous_file_success_with_git_guard_probes_retains_live_activity() {
    let mut f = FileFixture::new();
    // Actual disposable repository only; the native guard performs its real Git
    // probes. A completed file result is not descendant/process settlement.
    assert!(std::process::Command::new("/usr/bin/git")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .arg("-C")
        .arg(f.root.path())
        .args(["init", "-q"])
        .status()
        .unwrap()
        .success());
    f.request.requested_binding = Some(
        f.native
            .service
            .resolve_working_copy(&f.native.session, f.request.project_id, "original")
            .unwrap()
            .binding,
    );
    let response = perform_entry(f.original(&f.request), f.request.clone()).unwrap();
    assert!(matches!(response, EntryChangeResponse::Completed(_)));
    assert!(f.root.path().join("created.txt").is_file());
    let saved = f
        .native
        .service
        .inspect_file_entry(
            &f.native.session,
            f.request.project_id,
            f.request.command_id,
        )
        .unwrap()
        .unwrap();
    assert_eq!(saved.phase, FileEntryPhase::Completed);
    assert!(!saved.write_fence_retained);
    let view = f.activity.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries().len(), 1);
    assert_eq!(
        view.entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}
