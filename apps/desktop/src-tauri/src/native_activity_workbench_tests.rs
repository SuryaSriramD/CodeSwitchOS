use super::*;
use crate::native_activity::resources::tests::Fixture;

fn pending(owner: &Arc<NativeActivity>, family: Family, id: Uuid, project: Uuid) -> Pending {
    let Admission::New(value) = admit(owner, family, id, project, &("fixture", id)).unwrap() else {
        panic!("fresh")
    };
    value
}

#[test]
fn admission_precedes_runtime_and_lost_queue_cannot_remint_original() {
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let project = Uuid::new_v4();
    drop(pending(&owner, Family::FileEntry, id, project));
    let capture = owner.collect().unwrap();
    let view = capture.observe().unwrap();
    assert_eq!(view.entries[0].state, State::LostRecoveryRequired);
    assert!(!view.entries[0].attempted);
    assert!(view.resources.is_empty());
    assert!(matches!(
        admit(&owner, Family::FileEntry, id, project, &"changed"),
        Ok(Admission::Existing)
    ));
    assert!(admit(&owner, Family::FileEntry, Uuid::new_v4(), project, &"fresh").is_err());
    capture.revalidate(&view).unwrap();
}

#[test]
fn exact_native_resources_and_input_are_retained_when_outer_reply_is_lost() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let project = Uuid::new_v4();
    let activity = pending(&owner, Family::Scm, id, project)
        .bind_runtime(&fixture.runtime())
        .unwrap();
    let resources = Arc::clone(activity.resources());
    assert!(activity
        .matches_request(Family::Scm, project, &("fixture", id))
        .unwrap());
    assert!(!activity
        .matches_request(Family::Scm, Uuid::new_v4(), &("fixture", id))
        .unwrap());
    assert!(!activity
        .matches_request(Family::FileEntry, project, &("fixture", id))
        .unwrap());
    assert!(!activity
        .matches_request(Family::Scm, project, &("other", id))
        .unwrap());
    drop(activity);
    let view = owner.collect().unwrap().observe().unwrap();
    assert!(Arc::ptr_eq(&view.resources[&(Family::Scm, id)], &resources));
    assert_eq!(view.entries[0].state, State::LostRecoveryRequired);
    assert!(view.entries[0].attempted);
    assert!(Arc::ptr_eq(resources.service(), &fixture.service));
    assert!(Arc::ptr_eq(resources.session(), &fixture.session));
}

#[test]
fn shared_terminal_original_cannot_bind_twice_or_be_recreated_after_drop() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let project = Uuid::new_v4();
    let retained = pending(&owner, Family::Terminal, id, project).retain();
    assert!(retained.resources().is_err());
    let resources = retained.bind_runtime(&fixture.runtime()).unwrap();
    let output = Arc::clone(&retained);
    let metadata = Arc::clone(&retained);
    assert!(retained.bind_runtime(&fixture.runtime()).is_err());
    drop(retained);
    drop(output);
    assert!(Arc::ptr_eq(&metadata.resources().unwrap(), &resources));
    let capture = owner.collect().unwrap();
    let before = capture.observe().unwrap();
    assert_eq!(before.entries[0].state, State::Held);
    drop(metadata);
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(
        capture.observe().unwrap().entries[0].state,
        State::LostRecoveryRequired
    );
    assert!(matches!(
        admit(&owner, Family::Terminal, id, project, &"same id"),
        Ok(Admission::Existing)
    ));
}

#[test]
fn terminal_input_gets_its_own_scope_before_original_resource_borrow() {
    let fixture = Fixture::new();
    let owner = NativeActivity::new();
    let project = Uuid::new_v4();
    let terminal = pending(&owner, Family::Terminal, Uuid::new_v4(), project)
        .bind_runtime(&fixture.runtime())
        .unwrap();
    let input = pending(&owner, Family::TerminalInput, Uuid::new_v4(), project)
        .bind_retained(terminal.resources())
        .unwrap();
    assert!(Arc::ptr_eq(
        input.resources().service(),
        terminal.resources().service()
    ));
    assert!(Arc::ptr_eq(
        input.resources().session(),
        terminal.resources().session()
    ));
    input.returned().unwrap();
    let view = owner.collect().unwrap().observe().unwrap();
    assert_eq!(view.entries.len(), 2);
    assert!(view
        .entries
        .iter()
        .any(|e| e.family == Family::TerminalInput && e.state == State::ReturnedRecoveryRequired));
    assert!(view
        .entries
        .iter()
        .any(|e| e.family == Family::Terminal && e.state == State::Held));
}

#[test]
fn unsupported_nil_or_oversized_input_never_inserts_an_activity() {
    let owner = NativeActivity::new();
    let id = Uuid::new_v4();
    let project = Uuid::new_v4();
    assert!(admit(&owner, Family::Startup, id, project, &"invalid").is_err());
    assert!(admit(&owner, Family::Scm, Uuid::nil(), project, &"invalid").is_err());
    assert!(admit(&owner, Family::Scm, id, Uuid::nil(), &"invalid").is_err());
    assert!(admit(&owner, Family::Scm, id, project, &"x".repeat(128 * 1024)).is_err());
    assert!(owner
        .collect()
        .unwrap()
        .observe()
        .unwrap()
        .entries
        .is_empty());
}
