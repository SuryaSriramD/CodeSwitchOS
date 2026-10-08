//! These fixtures exercise actual native writer/registration captures. The
//! private coverage adapter below is decision testing only, not an activation
//! producer or replacement for Store's authenticated final membership capsule.
use super::super::super::integration_tests::register;
use super::super::super::tests::native_service;
use super::*;

fn capture(service: &CoordinatorService, session: &CoreSession) -> native_snapshot::NativeSnapshot {
    let gate = service.store.dispatch_guard().unwrap();
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let activity = historical::current(&service.store, &gate).ok();
    native_snapshot::observe(
        &writers,
        activity.as_ref().map(CurrentRunAssociations::anchor),
        session,
    )
    .unwrap()
}
fn active(project: Uuid, conversation: Uuid, run: Uuid) -> ActiveTurnRecord {
    ActiveTurnRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: project,
        conversation_id: conversation,
        identity: Some(RequestIdentity {
            project_id: project,
            conversation_id: conversation,
            turn_id: run,
            request_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        }),
    }
}

#[test]
fn original_owner_before_any_conversation_save_requires_explicit_coverage() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let required = requirements(&capture(&service, &session));
    assert!(!required.application);
    assert_eq!(
        required.held.get(&(project, conversation)),
        Some(&BTreeSet::from([writer.run_id]))
    );
    assert!(validate_coverage(&required, false, |_, _| None).is_err());
    let gate = service.store.dispatch_guard().unwrap();
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let activity = historical::current(&service.store, &gate).unwrap();
    assert_eq!(
        archive_activation_owner_queries(&session, &writers, Some(activity.anchor())).unwrap(),
        vec![ArchiveActivationOwnerQuery {
            project_id: project,
            conversation_id: conversation
        }]
    );
}
#[test]
fn exact_active_identity_covers_the_original_owner_without_releasing_it() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let required = requirements(&capture(&service, &session));
    let record = active(project, conversation, writer.run_id);
    assert!(validate_coverage(&required, false, |p, c| {
        assert_eq!((p, c), (project, conversation));
        Some((false, Some(&record)))
    })
    .is_ok());
    let snapshot = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    assert!(!snapshot.direct_chat_runs[&writer.run_id].finished);
    assert!(snapshot.direct_chat_runs[&writer.run_id]
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
}
#[test]
fn missing_empty_or_wrong_scope_active_record_cannot_cover_a_held_owner() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let required = requirements(&capture(&service, &session));
    assert!(validate_coverage(&required, false, |_, _| Some((false, None))).is_err());
    for corruption in 0..8 {
        let mut record = active(project, conversation, writer.run_id);
        match corruption {
            0 => record.identity = None,
            1 => record.project_id = Uuid::new_v4(),
            2 => record.conversation_id = Uuid::new_v4(),
            3 => record.identity.as_mut().unwrap().turn_id = Uuid::new_v4(),
            4 => record.identity.as_mut().unwrap().project_id = Uuid::new_v4(),
            5 => record.identity.as_mut().unwrap().conversation_id = Uuid::new_v4(),
            6 => record.identity.as_mut().unwrap().request_id = Uuid::nil(),
            _ => {
                record.identity.as_mut().unwrap().descriptor_digest =
                    "not-an-original-binding".into()
            }
        }
        assert!(
            validate_coverage(&required, false, |_, _| Some((false, Some(&record)))).is_err(),
            "corruption {corruption}"
        );
    }
}
#[test]
fn multiple_held_originals_need_a_scoped_blocker_and_are_not_clipped_to_one_active_turn() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let mut required = requirements(&capture(&service, &session));
    // Decision-only multi-owner fixture: it cannot mint a native writer or
    // Store capsule, and preserves the complete set that must be covered.
    required
        .held
        .get_mut(&(project, conversation))
        .unwrap()
        .insert(Uuid::new_v4());
    let record = active(project, conversation, writer.run_id);
    assert!(validate_coverage(&required, false, |_, _| Some((false, Some(&record)))).is_err());
    assert!(validate_coverage(&required, false, |_, _| Some((true, None))).is_ok());
    assert_eq!(required.held[&(project, conversation)].len(), 2);
}
#[test]
fn reservation_without_original_registration_requires_an_application_blocker() {
    let (_dir, service, session, project, revision) = native_service();
    service
        .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    let required = requirements(&capture(&service, &session));
    assert!(required.application);
    assert!(validate_coverage(&required, false, |_, _| Some((true, None))).is_err());
    assert!(validate_coverage(&required, true, |_, _| None).is_ok());
}
#[test]
fn missing_activity_is_not_an_authenticated_empty_domain() {
    let (_dir, service, session, _project, _revision) = native_service();
    let required = requirements(&capture(&service, &session));
    assert!(required.held.is_empty());
    assert!(required.application);
    assert!(validate_coverage(&required, false, |_, _| None).is_err());
}
#[test]
fn original_released_native_writer_needs_no_active_pointer_without_source_phase_evidence() {
    let (_dir, service, session, project, revision) = native_service();
    let writer = register(&service, &session, project, revision, Uuid::new_v4());
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let required = requirements(&capture(&service, &session));
    assert!(!required.application);
    assert!(required.held.is_empty());
    assert!(validate_coverage(&required, false, |_, _| None).is_ok());
}
#[test]
fn original_core_cannot_validate_a_capture_from_a_new_native_lifecycle() {
    let (_dir, service, session, project, revision) = native_service();
    register(&service, &session, project, revision, Uuid::new_v4());
    let current = service.begin_execution_lifecycle().unwrap();
    assert_ne!(current.generation(), session.generation());
    let gate = service.store.dispatch_guard().unwrap();
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let activity = historical::current(&service.store, &gate).unwrap();
    assert!(archive_activation_owner_queries(&session, &writers, Some(activity.anchor())).is_err());
}

#[test]
fn authenticated_human_workspace_owner_remains_held_in_its_original_domain() {
    let (_dir, service, session, project, revision) = native_service();
    // Establish a real current activity anchor, then retain an independently
    // typed human writer. No historical agent body is used as its authority.
    let finished = register(&service, &session, project, revision, Uuid::new_v4());
    service
        .finish_direct_chat_writer(&session, &finished, true)
        .unwrap();
    let human = service
        .reserve_human_workspace_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    let required = requirements(&capture(&service, &session));
    assert!(!required.application);
    assert!(required.held.is_empty());
    assert!(validate_coverage(&required, false, |_, _| None).is_ok());
    let snapshot = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    let original = &snapshot.direct_chat_runs[&human.run_id];
    assert!(original.human_workspace);
    assert!(!original.finished);
    assert!(original
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
}

#[test]
fn actual_native_file_reservation_remains_held_in_its_separate_domain() {
    let (_dir, service, session, project, revision) = native_service();
    let finished = register(&service, &session, project, revision, Uuid::new_v4());
    service
        .finish_direct_chat_writer(&session, &finished, true)
        .unwrap();
    let file = service
        .reserve_native_file_writer(&session, &finished.working_copy, Uuid::new_v4())
        .unwrap();
    let required = requirements(&capture(&service, &session));
    assert!(!required.application);
    assert!(required.held.is_empty());
    assert!(validate_coverage(&required, false, |_, _| None).is_ok());
    let snapshot = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    let original = &snapshot.direct_chat_runs[&file.run_id];
    assert!(original.human_workspace && original.native_file_operation);
    assert!(!original.finished);
    assert!(original
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
}
