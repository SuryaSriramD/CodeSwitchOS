use super::*;

#[test]
fn no_attempt_is_local_to_original_synchronous_interval() {
    let first = GitLaunchObservation::begin();
    let nested = GitLaunchObservation::begin();
    assert!(nested.finish().is_some());
    assert!(first.finish().is_some());
}

#[test]
fn nested_attempt_stays_visible_after_inner_finishes_or_is_dropped() {
    let outer = GitLaunchObservation::begin();
    let inner = GitLaunchObservation::begin();
    note_attempt();
    assert!(inner.finish().is_none());
    {
        let _later = GitLaunchObservation::begin();
    }
    assert!(outer.finish().is_none());
}

#[test]
fn panic_does_not_reset_the_original_attempt() {
    let outer = GitLaunchObservation::begin();
    let result = std::panic::catch_unwind(|| {
        let _inner = GitLaunchObservation::begin();
        note_attempt();
        panic!("fixture after attempted launch");
    });
    assert!(result.is_err());
    assert!(outer.finish().is_none());
}

#[test]
fn exhausted_counter_never_reacquires_absence() {
    assert_eq!(increment(Some(u64::MAX)), None);
    assert_eq!(increment(None), None);
}

#[test]
fn actual_fixed_launcher_marks_success_and_failed_spawn_attempts() {
    use crate::source_control::GitEngine;
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let observed = GitLaunchObservation::begin();
    // Real local command through the same GitEngine launcher, with no repository
    // mutation, provider, network or child beyond this fixed disposable probe.
    let engine = GitEngine::with_executable("/usr/bin/true").unwrap();
    assert!(engine.open(root.path()).is_err()); // empty reply is not a Git root
    assert!(observed.finish().is_none());

    let invalid = root.path().join("not-an-executable-image");
    std::fs::write(&invalid, b"invalid executable fixture").unwrap();
    std::fs::set_permissions(&invalid, std::fs::Permissions::from_mode(0o700)).unwrap();
    let engine = GitEngine::with_executable(&invalid).unwrap();
    let observed = GitLaunchObservation::begin();
    assert!(engine.open(root.path()).is_err());
    assert!(observed.finish().is_none());
}
