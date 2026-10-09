//! Actual Store/copy/status joins; no process proof is derived from a DTO.
use super::*;
use codeswitch_workspace::source_control::{GitLaunchObservation, NativeGitRead};
use std::cell::Cell;

#[test]
fn fixed_native_status_and_diff_publish_the_original_no_launch_interval() {
    let f = Fixture::new();
    let index = std::fs::read(f.root.join(".git/index")).unwrap();
    let config = std::fs::read(f.root.join(".git/config")).unwrap();
    let interval = GitLaunchObservation::begin();
    let read = f
        .service
        .observe_source_control_status(&f.session, &f.scope)
        .unwrap();
    let status = read
        .publish_process_free(&f.service, &f.session, |value, _proof| value)
        .unwrap();
    assert_eq!(status.project_id, f.scope.expected_project_id);
    let request = ScmDiffRequest {
        scope: f.scope.clone(),
        state_token: status.git.state_token,
        path: "a.txt".into(),
        layer: codeswitch_workspace::source_control::ScmLayer::Working,
    };
    let read = f
        .service
        .observe_source_control_diff(&f.session, &request)
        .unwrap();
    let diff = read
        .publish_process_free(&f.service, &f.session, |value, _proof| value)
        .unwrap();
    assert!(diff.git.patch.contains("changed"));
    assert!(interval.finish().is_some());
    assert_eq!(std::fs::read(f.root.join(".git/index")).unwrap(), index);
    assert_eq!(std::fs::read(f.root.join(".git/config")).unwrap(), config);
}
#[test]
fn linked_copy_resolution_and_generation_remain_exact_without_cli_reads() {
    let f = Fixture::new();
    let repo = git2::Repository::open(&f.root).unwrap();
    let path = f._dir.path().join("linked");
    repo.worktree("native-linked", &path, None).unwrap();
    let linked = NativeGitRead.open(&path).unwrap();
    let binding = f
        .service
        .resolve_working_copy(&f.session, f.scope.expected_project_id, linked.id())
        .unwrap()
        .binding;
    let interval = GitLaunchObservation::begin();
    assert_eq!(
        f.service
            .verify_working_copy_process_free(&f.session, &binding)
            .unwrap(),
        path.canonicalize().unwrap()
    );
    let scope = ScmScope {
        repository_id: linked.id().into(),
        ..f.scope.clone()
    };
    let status = f
        .service
        .observe_source_control_status(&f.session, &scope)
        .unwrap()
        .publish_process_free(&f.service, &f.session, |value, _proof| value)
        .unwrap();
    assert_eq!(status.repository_id, linked.id());
    assert!(status
        .git
        .working_copies
        .iter()
        .any(|v| v.id == linked.id()));
    assert!(interval.finish().is_some());
}
#[test]
fn an_actual_launcher_entry_after_read_prevents_no_process_publication() {
    let f = Fixture::new();
    let read = f
        .service
        .observe_source_control_status(&f.session, &f.scope)
        .unwrap();
    // The original worker interval cannot be filled with a later unrelated
    // launcher attempt and then represented as a process-free read.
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
#[test]
fn exact_no_launch_observation_never_overrides_current_core_or_source_access() {
    let f = Fixture::new();
    let read = f
        .service
        .observe_source_control_status(&f.session, &f.scope)
        .unwrap();
    f.service.begin_execution_lifecycle().unwrap();
    let called = Cell::new(false);
    assert!(read
        .publish_process_free(&f.service, &f.session, |_, _| called.set(true))
        .is_err());
    assert!(!called.get());
}
