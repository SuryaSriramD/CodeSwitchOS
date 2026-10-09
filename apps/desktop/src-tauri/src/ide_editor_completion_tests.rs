use super::*;
use crate::native_activity::{resources::tests::Fixture, NativeActivity, State as ActivityState};
use codeswitch_orchestrator::{Actor, Command, Operation};

struct EditorFixture {
    native: Fixture,
    root: tempfile::TempDir,
    scope: Scope,
    ledger: Arc<NativeActivity>,
}
impl EditorFixture {
    fn new() -> Self {
        let native = Fixture::new();
        let root = tempfile::tempdir().unwrap();
        let created = native
            .service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Synchronous editor scope".into(),
                    root_path: root.path().to_string_lossy().into(),
                },
            })
            .unwrap();
        std::fs::write(root.path().join("draft.txt"), "before").unwrap();
        Self {
            native,
            root,
            scope: Scope {
                expected_project_id: created.project.unwrap().id.parse().unwrap(),
                expected_project_revision: created.revision,
                working_copy: None,
            },
            ledger: NativeActivity::new(),
        }
    }
    fn request(&self, before: &str, content: &str) -> SaveRequest {
        SaveRequest {
            scope: self.scope.clone(),
            path: "draft.txt".into(),
            content: content.into(),
            expected_version: version(before),
        }
    }
    fn original(&self, request: &SaveRequest) -> workbench::Original {
        let workbench::Admission::New(pending) = workbench::admit(
            &self.ledger,
            Family::FileSave,
            Uuid::new_v4(),
            self.scope.expected_project_id,
            &(
                &request.scope,
                &request.path,
                &request.expected_version,
                version(&request.content),
            ),
        )
        .unwrap() else {
            panic!("fresh editor scope")
        };
        pending.bind_runtime(&self.native.runtime()).unwrap()
    }
    fn content(&self) -> String {
        std::fs::read_to_string(self.root.path().join("draft.txt")).unwrap()
    }
}

#[test]
fn actual_save_retires_only_its_original_and_invalidates_the_prior_capture() {
    let f = EditorFixture::new();
    let request = f.request("before", "saved");
    let original = f.original(&request);
    let weak = Arc::downgrade(original.resources());
    let capture = f.ledger.collect().unwrap();
    let before = capture.observe().unwrap();
    let view = perform(original, request).unwrap();
    assert_eq!(view.content, "saved");
    assert_eq!(f.content(), "saved");
    assert!(capture.revalidate(&before).is_err());
    assert!(capture.observe().unwrap().entries().is_empty());
    drop(before);
    assert!(weak.upgrade().is_none());
    assert!(!capture.observe().unwrap().missing_coverage().is_empty());
}

#[test]
fn successful_saves_reuse_live_capacity_without_retaining_lifetime_entries() {
    let f = EditorFixture::new();
    let mut old = "before".to_string();
    for n in 0..8 {
        let next = format!("saved {n}");
        let request = f.request(&old, &next);
        perform(f.original(&request), request).unwrap();
        let capture = f.ledger.collect().unwrap();
        assert!(capture.observe().unwrap().entries().is_empty());
        capture.reopen().unwrap();
        old = next;
    }
}

#[test]
fn stale_content_scope_or_core_never_issues_completion_or_erases_original() {
    for stale in ["content", "selection", "core"] {
        let f = EditorFixture::new();
        let mut request = f.request("before", "saved");
        if stale == "selection" {
            request.scope.expected_project_revision += 1;
        }
        let original = f.original(&request);
        if stale == "content" {
            std::fs::write(f.root.path().join("draft.txt"), "external").unwrap();
        }
        if stale == "core" {
            f.native.service.begin_execution_lifecycle().unwrap();
        }
        assert!(perform(original, request).is_err());
        assert_eq!(
            f.content(),
            if stale == "content" {
                "external"
            } else {
                "before"
            }
        );
        let view = f.ledger.collect().unwrap().observe().unwrap();
        assert_eq!(view.entries().len(), 1);
        assert_eq!(
            view.entries()[0].state,
            ActivityState::ReturnedRecoveryRequired
        );
    }
}

#[test]
fn lost_live_completion_and_saved_dto_cannot_run_original_callback_again() {
    let f = EditorFixture::new();
    // Same bytes deliberately keep expected_version unchanged after success.
    let request = f.request("before", "before");
    let mut original = f.original(&request);
    let (saved, proof) = observe(&mut original, request).unwrap();
    let saved_json = serde_json::to_value(saved).unwrap();
    assert_eq!(saved_json["content"], "before");
    drop(proof);
    assert!(observe(&mut original, f.request("before", "before")).is_err());
    drop(original);
    assert_eq!(
        f.ledger.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::LostRecoveryRequired
    );
    assert_eq!(f.content(), "before");
}

#[test]
fn genuine_editor_completion_cannot_retire_another_original_resource() {
    let f = EditorFixture::new();
    let mut original = f.original(&f.request("before", "saved"));
    let (_, proof) = observe(&mut original, f.request("before", "saved")).unwrap();
    let proof = proof.unwrap();
    let g = EditorFixture::new();
    let mut foreign = g.original(&g.request("before", "foreign"));
    // Even a genuine second callback does not make the first proof transferable.
    let (_, other_proof) = observe(&mut foreign, g.request("before", "foreign")).unwrap();
    drop(other_proof);
    assert!(foreign.settle_editor(proof).is_err());
    assert_eq!(
        g.ledger.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::LostRecoveryRequired
    );
    drop(original);
    assert_eq!(
        f.ledger.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::LostRecoveryRequired
    );
}

#[test]
fn authenticated_deletion_fence_prevents_actual_callback_and_preserves_editor_hold() {
    for state in ["deleting", "deleted"] {
        let f = EditorFixture::new();
        let binding = f
            .native
            .service
            .resolve_working_copy(&f.native.session, f.scope.expected_project_id, "original")
            .unwrap()
            .binding;
        let request = f.request("before", "saved");
        let original = f.original(&request);
        let resources = Arc::clone(original.resources());
        let retained_resources = Arc::downgrade(&resources);
        let runtime = f.native.runtime();
        let path = runtime
            .lock()
            .unwrap()
            .application_directory
            .join("state.db");
        let store = codeswitch_storage::Store::open(path, &[71; 32]).unwrap();
        store.commit_with_inventory(
            &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(f.scope.expected_project_id),
            0, &Uuid::new_v4().to_string(),
            &serde_json::json!({"schema_version":1,"project_id":f.scope.expected_project_id,"generation":1,"state":state}),
            &[], &[], &[], &codeswitch_storage::CommitInventory::project(&f.scope.expected_project_id.to_string(),0)
        ).unwrap();
        let mut callback_count = 0;
        assert!(f
            .native
            .service
            .with_working_copy_file_write(&f.native.session, &binding, |_| {
                callback_count += 1;
                Ok(())
            })
            .is_err());
        assert_eq!(callback_count, 0);
        assert!(perform(original, request).is_err());
        assert_eq!(f.content(), "before");
        let view = f.ledger.collect().unwrap().observe().unwrap();
        assert_eq!(
            view.entries()[0].state,
            ActivityState::ReturnedRecoveryRequired
        );
        assert!(Arc::ptr_eq(resources.service(), &f.native.service));
        drop(view);
        drop(resources);
        // The ledger still retains exactly this original resource allocation.
        assert!(retained_resources.upgrade().is_some());
    }
}

#[test]
fn successful_editor_save_with_git_guard_probes_cannot_retire_process_scope() {
    let f = EditorFixture::new();
    git2::Repository::init(f.root.path()).unwrap();
    let request = f.request("before", "saved");
    let mut original = f.original(&request);
    let (view, proof) = observe(&mut original, request).unwrap();
    assert_eq!(view.content, "saved");
    assert_eq!(f.content(), "saved");
    assert!(proof.is_none());
    original.returned().unwrap();
    assert_eq!(
        f.ledger.collect().unwrap().observe().unwrap().entries()[0].state,
        ActivityState::ReturnedRecoveryRequired
    );
}
