use super::super::super::{integration_tests::register, tests::native_service};
use super::*;
fn identity(project: Uuid, conversation: Uuid, turn: Uuid) -> RequestIdentity {
    RequestIdentity {
        project_id: project,
        conversation_id: conversation,
        turn_id: turn,
        request_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    }
}
fn captured(
    service: &CoordinatorService,
    session: &CoreSession,
    id: &RequestIdentity,
) -> Result<DomainOriginNativeRun> {
    let gate = service.store.dispatch_guard().map_err(persistence)?;
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .map_err(persistence)?;
    let activity = service
        .store
        .authenticated_projection_from_latest_primary_with_dispatch(
            &gate,
            "project.activity.commit-head.v1",
            "project.activity.registry.v1",
        )
        .map_err(persistence)?;
    domain_origin_native_run(id, &writers, &activity, session)
}
#[test]
fn exact_original_registration_is_observed_for_held_and_released_writer_without_new_authority() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let id = identity(project, conversation, writer.run_id);
    let held = captured(&service, &session, &id).unwrap();
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let released = captured(&service, &session, &id).unwrap();
    assert_eq!(held.run_id, released.run_id);
    assert_eq!(held.working_copy, released.working_copy);
    assert_eq!(held.provider, released.provider);
    assert_eq!(held.provider, Provider::Codex);
}
#[test]
fn original_registration_cannot_be_reassigned_to_other_project_conversation_or_turn() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    for field in [0, 1, 2] {
        let mut id = identity(project, conversation, writer.run_id);
        match field {
            0 => id.project_id = Uuid::new_v4(),
            1 => id.conversation_id = Uuid::new_v4(),
            _ => id.turn_id = Uuid::new_v4(),
        }
        assert!(captured(&service, &session, &id).is_err());
    }
}
#[test]
fn missing_original_registration_stays_unproven_despite_other_valid_activity() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = service
        .reserve_direct_chat_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let _other = register(&service, &session, project, revision, Uuid::new_v4());
    assert!(captured(
        &service,
        &session,
        &identity(project, conversation, writer.run_id)
    )
    .is_err());
}
