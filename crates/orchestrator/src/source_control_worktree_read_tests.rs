//! Actual linked copy and Store publication joins. No CLI is used in the
//! interval that mints the private process-free response proof.
use super::*;
use codeswitch_workspace::source_control::{GitLaunchObservation, NativeGitRead};
use std::cell::Cell;

fn request(f: &Fixture) -> ScmWorkingCopiesRequest {
    ScmWorkingCopiesRequest {
        scope: f.scope.clone(),
        working_copy: None,
    }
}
fn publish(f: &Fixture, request: &ScmWorkingCopiesRequest) -> Result<ScmWorkingCopies> {
    f.service
        .observe_source_control_working_copies(&f.session, request)?
        .publish_process_free(&f.service, &f.session, |value, _proof| value)
}

#[test]
fn native_linked_catalog_preserves_wire_and_skips_workdir_status() {
    let f = Fixture::new();
    let repo = git2::Repository::open(&f.root).unwrap();
    let linked = f._dir.path().join("linked");
    let worktree = repo.worktree("native-copy", &linked, None).unwrap();
    worktree.lock(Some("fixture locked")).unwrap();
    // Listing must not accidentally become status: the fixed status reader
    // deliberately refuses this file's size, while copy metadata is available.
    std::fs::File::create(f.root.join("large-untracked.bin"))
        .unwrap()
        .set_len(65 * 1024 * 1024)
        .unwrap();
    let legacy = f
        .service
        .source_control_working_copies(&f.session, &f.scope)
        .unwrap();
    let index = std::fs::read(f.root.join(".git/index")).unwrap();
    let config = std::fs::read(f.root.join(".git/config")).unwrap();
    let before = current(&f.service.store, &f.session).unwrap().revision;
    let interval = GitLaunchObservation::begin();
    let mut request = request(&f);
    request.working_copy = Some(
        f.service
            .resolve_working_copy_process_free(&f.session, f.scope.expected_project_id, "original")
            .unwrap()
            .binding,
    );
    let view = publish(&f, &request).unwrap();
    assert_eq!(view.working_copies, legacy);
    assert_eq!(view.project_id, f.scope.expected_project_id);
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        serde_json::json!({
            "projectId":f.scope.expected_project_id,"workingCopies":legacy
        })
    );
    let copy = view
        .working_copies
        .iter()
        .find(|c| c.path == linked.canonicalize().unwrap().to_string_lossy())
        .unwrap();
    assert!(!copy.writable);
    assert!(copy.blocked_reason.as_ref().unwrap().contains("locked"));
    assert!(interval.finish().is_some());
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before
    );
    assert_eq!(std::fs::read(f.root.join(".git/index")).unwrap(), index);
    assert_eq!(std::fs::read(f.root.join(".git/config")).unwrap(), config);
}

#[test]
fn exact_selected_linked_binding_and_foreign_or_stale_scope_are_distinct() {
    let f = Fixture::new();
    let repo = git2::Repository::open(&f.root).unwrap();
    let path = f._dir.path().join("selected");
    repo.worktree("selected", &path, None).unwrap();
    let linked = NativeGitRead.open(&path).unwrap();
    let binding = f
        .service
        .resolve_working_copy_process_free(&f.session, f.scope.expected_project_id, linked.id())
        .unwrap()
        .binding;
    let original = ScmWorkingCopiesRequest {
        scope: f.scope.clone(),
        working_copy: Some(binding),
    };
    assert_eq!(publish(&f, &original).unwrap().working_copies.len(), 2);
    for mode in 0..4 {
        let mut changed = original.clone();
        match mode {
            0 => changed.working_copy.as_mut().unwrap().project_id = Uuid::new_v4(),
            1 => changed.working_copy.as_mut().unwrap().root_generation = "0".repeat(64),
            2 => changed.scope.expected_project_revision += 1,
            _ => changed.scope.expected_project_id = Uuid::new_v4(),
        }
        assert!(matches!(publish(&f, &changed), Err(Error::Permission(_))));
    }
}

#[test]
fn queued_catalog_refuses_core_deletion_aba_or_actual_copy_changes() {
    for mode in 0..4 {
        let f = Fixture::new();
        let request = request(&f);
        let read = f
            .service
            .observe_source_control_working_copies(&f.session, &request)
            .unwrap();
        match mode {
            0 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            1 | 2 => {
                let project = f.scope.expected_project_id;
                for (revision, state) in [(0, "deleting"), (1, "active")].into_iter().take(mode) {
                    f.service.store.commit_with_inventory(
                        &crate::project_lifecycle::project_lifecycle_key(project), revision,
                        &format!("worktree-lifecycle-{revision}"),
                        &serde_json::json!({"schema_version":1,"project_id":project,"generation":revision+1,"state":state}),
                        &[], &[], &[], &CommitInventory::project(&project.to_string(), 0)).unwrap();
                }
            }
            _ => {
                git2::Repository::open(&f.root)
                    .unwrap()
                    .worktree("late", &f._dir.path().join("late"), None)
                    .unwrap();
            }
        }
        let called = Cell::new(false);
        assert!(read
            .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
            .is_err());
        assert!(!called.get());
    }
}

#[test]
fn same_thread_launcher_contamination_never_mints_worktree_read_proof() {
    let f = Fixture::new();
    let read = f
        .service
        .observe_source_control_working_copies(&f.session, &request(&f))
        .unwrap();
    codeswitch_workspace::source_control::GitEngine::discover()
        .unwrap()
        .open(&f.root)
        .unwrap();
    let called = Cell::new(false);
    assert!(read
        .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
        .is_err());
    assert!(!called.get());
}
