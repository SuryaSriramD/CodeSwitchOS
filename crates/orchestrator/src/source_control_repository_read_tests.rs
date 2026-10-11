use super::*;
use codeswitch_workspace::source_control::GitLaunchObservation;
use std::cell::Cell;
fn requests(f: &Fixture) -> Vec<ScmRepositoryRequest> {
    let commit = git2::Repository::open(&f.root)
        .unwrap()
        .head()
        .unwrap()
        .target()
        .unwrap()
        .to_string();
    vec![
        ScmRepositoryRequest::History {
            scope: f.scope.clone(),
            cursor: None,
            limit: 50,
        },
        ScmRepositoryRequest::CommitFiles {
            scope: f.scope.clone(),
            commit: commit.clone(),
            parent: None,
        },
        ScmRepositoryRequest::CommitDiff {
            scope: f.scope.clone(),
            commit,
            parent: None,
            path: "a.txt".into(),
        },
        ScmRepositoryRequest::WorktreeRecords {
            scope: f.scope.clone(),
        },
    ]
}
#[test]
fn actual_repository_reads_preserve_wire_scope_without_native_launches_or_writes() {
    let f = Fixture::new();
    let before = current(&f.service.store, &f.session).unwrap().revision;
    for request in requests(&f) {
        let interval = GitLaunchObservation::begin();
        let read = f
            .service
            .observe_source_control_repository(&f.session, &request)
            .unwrap();
        let value = read
            .publish_process_free(&f.service, &f.session, |value, _| value)
            .unwrap();
        let wire = match value {
            ScmRepositoryValue::History(v) => {
                assert_eq!(v.data.commits.len(), 1);
                serde_json::to_value(v).unwrap()
            }
            ScmRepositoryValue::CommitFiles(v) => {
                assert_eq!(v.data.files[0].path, "a.txt");
                serde_json::to_value(v).unwrap()
            }
            ScmRepositoryValue::CommitDiff(v) => {
                assert_eq!(v.data.after.as_deref(), Some("original\n"));
                serde_json::to_value(v).unwrap()
            }
            ScmRepositoryValue::WorktreeRecords(v) => {
                assert!(v.data.records.is_empty());
                serde_json::to_value(v).unwrap()
            }
        };
        assert_eq!(wire["projectId"], f.scope.expected_project_id.to_string());
        assert!(wire["repositoryId"].as_str().is_some());
        assert!(wire.get("data").is_none());
        assert!(interval.finish().is_some());
    }
    assert_eq!(
        current(&f.service.store, &f.session).unwrap().revision,
        before
    );
}
#[test]
fn every_repository_variant_rechecks_core_lifecycle_and_original_launch_interval_at_publication() {
    for kind in 0..4 {
        for mode in 0..3 {
            let f = Fixture::new();
            let request = requests(&f).remove(kind);
            let read = f
                .service
                .observe_source_control_repository(&f.session, &request)
                .unwrap();
            match mode {
                0 => {
                    f.service.begin_execution_lifecycle().unwrap();
                }
                1 => {
                    let project = f.scope.expected_project_id;
                    f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(project),0,"repository-delete",&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
                }
                _ => {
                    GitEngine::discover().unwrap().open(&f.root).unwrap();
                }
            }
            let called = Cell::new(false);
            assert!(read
                .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
                .is_err());
            assert!(!called.get());
        }
    }
}
#[test]
fn repository_history_limit_selected_identity_and_queued_metadata_are_exact() {
    let f = Fixture::new();
    let mut scope = f.scope.clone();
    scope.repository_id = "forged".into();
    assert!(f
        .service
        .observe_source_control_repository(
            &f.session,
            &ScmRepositoryRequest::WorktreeRecords { scope }
        )
        .is_err());
    assert!(f
        .service
        .observe_source_control_repository(
            &f.session,
            &ScmRepositoryRequest::History {
                scope: f.scope.clone(),
                cursor: None,
                limit: 101
            }
        )
        .is_err());
    let request = requests(&f).remove(0);
    let read = f
        .service
        .observe_source_control_repository(&f.session, &request)
        .unwrap();
    let repo = git2::Repository::open(&f.root).unwrap();
    repo.reference(
        "refs/heads/late",
        repo.head().unwrap().target().unwrap(),
        false,
        "fixture",
    )
    .unwrap();
    let called = Cell::new(false);
    assert!(read
        .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
        .is_err());
    assert!(!called.get());
    let read = f
        .service
        .observe_source_control_repository(
            &f.session,
            &ScmRepositoryRequest::WorktreeRecords {
                scope: f.scope.clone(),
            },
        )
        .unwrap();
    std::fs::write(f.root.join(".git/codeswitchos-worktree-invalid.json"), "{}").unwrap();
    assert!(read
        .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
        .is_err());
    assert!(!called.get());
}
