use super::*;
use codeswitch_workspace::source_control::GitLaunchObservation;
use std::cell::Cell;
fn request(f: &Fixture) -> ScmHistoryRequest {
    ScmHistoryRequest {
        scope: f.scope.clone(),
        working_copy: None,
        cursor: None,
    }
}
#[test]
fn actual_selected_history_has_no_launch_or_write_and_preserves_flat_wire() {
    let f = Fixture::new();
    let before = current(&f.service.store, &f.session).unwrap().revision;
    let interval = GitLaunchObservation::begin();
    let read = f
        .service
        .observe_source_control_history(&f.session, &request(&f))
        .unwrap();
    let value = read
        .publish_process_free(&f.service, &f.session, |value, _proof| value)
        .unwrap();
    assert_eq!(value.project_id, f.scope.expected_project_id);
    assert_eq!(value.working_copy.working_copy_id, "original");
    assert_eq!(value.page.commits.len(), 1);
    assert_eq!(value.page.commits[0].subject, "Initial fixture");
    assert!(serde_json::to_value(&value)
        .unwrap()
        .get("commits")
        .is_some());
    assert!(serde_json::to_value(&value).unwrap().get("page").is_none());
    assert!(interval.finish().is_some());
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before
    );
}
#[test]
fn selected_history_refuses_queued_core_deletion_ref_or_shallow_drift() {
    for mode in 0..4 {
        let f = Fixture::new();
        let read = f
            .service
            .observe_source_control_history(&f.session, &request(&f))
            .unwrap();
        match mode {
            0 => {
                f.service.begin_execution_lifecycle().unwrap();
            }
            1 => {
                let project = f.scope.expected_project_id;
                f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(project),0,"history-delete",&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
            }
            2 => {
                let repo = git2::Repository::open(&f.root).unwrap();
                repo.reference(
                    "refs/heads/late",
                    repo.head().unwrap().target().unwrap(),
                    false,
                    "fixture",
                )
                .unwrap();
            }
            _ => {
                let repo = git2::Repository::open(&f.root).unwrap();
                std::fs::write(
                    f.root.join(".git/shallow"),
                    format!("{}\n", repo.head().unwrap().target().unwrap()),
                )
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
fn full_selected_generation_and_original_worker_interval_cannot_be_substituted() {
    let f = Fixture::new();
    let mut request = request(&f);
    let mut binding = f
        .service
        .resolve_working_copy_process_free(&f.session, f.scope.expected_project_id, "original")
        .unwrap()
        .binding;
    binding.root_generation = "0".repeat(64);
    request.working_copy = Some(binding);
    assert!(f
        .service
        .observe_source_control_history(&f.session, &request)
        .is_err());
    request.working_copy = None;
    let read = f
        .service
        .observe_source_control_history(&f.session, &request)
        .unwrap();
    GitEngine::discover().unwrap().open(&f.root).unwrap();
    let called = Cell::new(false);
    assert!(read
        .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
        .is_err());
    assert!(!called.get());
}
