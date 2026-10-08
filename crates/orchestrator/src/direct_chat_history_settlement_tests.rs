//! Writer/registration evidence comes from real native reservations. The active
//! views below are private decision fixtures, not authenticated Store inputs or
//! a substitute for the final publication transaction's exact active read.
use super::super::super::integration_tests::register;
use super::super::super::tests::native_service;
use super::*;
use codeswitch_storage::ordinary_archive::{ActiveTurnRecord, INDEXED_RECORD_FORMAT};

fn identity(project: Uuid, conversation: Uuid, writer: &DirectChatWriter) -> RequestIdentity {
    RequestIdentity {
        project_id: project,
        conversation_id: conversation,
        turn_id: writer.run_id,
        request_id: Uuid::new_v4(),
        descriptor_digest: "a".repeat(64),
    }
}
fn active(identity: &RequestIdentity) -> ArchiveActiveTurnView {
    ArchiveActiveTurnView {
        record: ActiveTurnRecord {
            format: INDEXED_RECORD_FORMAT,
            project_id: identity.project_id,
            conversation_id: identity.conversation_id,
            identity: Some(identity.clone()),
        },
        revision: 1,
        epoch: Uuid::new_v4(),
        lifecycle_revision: 0,
    }
}
fn validate(
    service: &CoordinatorService,
    session: &CoreSession,
    writer: &DirectChatWriter,
    identity: &RequestIdentity,
    active: &ArchiveActiveTurnView,
) -> Result<()> {
    let gate = service.store.dispatch_guard().unwrap();
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let activity = historical::current(&service.store, &gate).unwrap();
    validate_settlement(
        session,
        writer,
        identity,
        active,
        &writers,
        activity.anchor(),
    )
}
fn capture(service: &CoordinatorService, session: &CoreSession) -> native_snapshot::NativeSnapshot {
    let gate = service.store.dispatch_guard().unwrap();
    let writers = service
        .store
        .observe_direct_chat_writer_keys(&gate)
        .unwrap();
    let activity = historical::current(&service.store, &gate).unwrap();
    native_snapshot::observe(&writers, Some(activity.anchor()), session).unwrap()
}

#[test]
fn exact_released_original_validates_without_a_transcript_phase_or_release_effect() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    validate(&service, &session, &writer, &identity, &active(&identity)).unwrap();
    let state = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    let run = &state.direct_chat_runs[&writer.run_id];
    assert!(run.finished && !run.unknown);
    assert!(run
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Released));
}

#[test]
fn held_or_uncertain_original_never_clears_and_uncertainty_cannot_be_retried_as_settled() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    service
        .finish_direct_chat_writer(&session, &writer, false)
        .unwrap();
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    assert!(service
        .finish_direct_chat_writer(&session, &writer, true)
        .is_err());
}

#[test]
fn empty_foreign_or_stale_active_identity_is_never_a_settlement_target() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    for corruption in 0..9 {
        let mut view = active(&identity);
        match corruption {
            0 => view.record.identity = None,
            1 => view.record.identity.as_mut().unwrap().request_id = Uuid::new_v4(),
            2 => view.record.identity.as_mut().unwrap().turn_id = Uuid::new_v4(),
            3 => view.record.identity.as_mut().unwrap().descriptor_digest = "b".repeat(64),
            4 => view.record.project_id = Uuid::new_v4(),
            5 => view.record.conversation_id = Uuid::new_v4(),
            6 => view.revision = 0,
            7 => view.epoch = Uuid::nil(),
            _ => view.record.format += 1,
        }
        assert!(
            validate(&service, &session, &writer, &identity, &view).is_err(),
            "case {corruption}"
        );
    }
}

#[test]
fn original_token_copy_scope_and_core_must_match_captured_native_registration() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let mut writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let original_copy = writer.working_copy.clone();
    writer.working_copy.root_generation.push_str("-replaced");
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    writer.working_copy = original_copy;
    writer.generation += 1;
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    writer.generation -= 1;
    let root = writer.root_path.clone();
    writer.root_path = root.join("unowned");
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    writer.root_path = root;
    let scope = writer.scopes[0].clone();
    writer.scopes[0].identity.inode += 1;
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    writer.scopes[0] = scope;
    writer.core_instance = Uuid::new_v4();
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
}

#[test]
fn another_held_owner_in_same_conversation_prevents_an_empty_pointer() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let second = register(&service, &session, project, revision, conversation);
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    service
        .finish_direct_chat_writer(&session, &second, true)
        .unwrap();
    validate(&service, &session, &writer, &identity, &active(&identity)).unwrap();
}

#[test]
fn authenticated_other_conversation_or_human_owner_remains_independently_held() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let other = register(&service, &session, project, revision, Uuid::new_v4());
    validate(&service, &session, &writer, &identity, &active(&identity)).unwrap();
    let state = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    assert!(state.direct_chat_runs[&other.run_id]
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
    service
        .finish_direct_chat_writer(&session, &other, true)
        .unwrap();
    let human = service
        .reserve_human_workspace_writer(&session, project, revision, Uuid::new_v4())
        .unwrap();
    validate(&service, &session, &writer, &identity, &active(&identity)).unwrap();
    let state = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    assert!(state.direct_chat_runs[&human.run_id]
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
}

#[test]
fn missing_or_unproven_original_and_orphan_candidates_cannot_be_filtered_to_empty() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    for corruption in 0..5 {
        let mut snapshot = capture(&service, &session);
        match corruption {
            0 => {
                snapshot.known.get_mut(&writer.run_id).unwrap().association = None;
            }
            1 => {
                snapshot.known.get_mut(&writer.run_id).unwrap().consistent = false;
            }
            2 => {
                snapshot.candidates.insert(Uuid::new_v4());
            }
            3 => {
                snapshot
                    .global_unknown
                    .insert(GlobalOwnershipUnknown::ReservationStreamMalformed);
            }
            _ => {
                snapshot.unclassified_keys.push("unclassified".into());
            }
        }
        assert!(
            validate_native(&snapshot, &session, &writer, &identity, &active(&identity)).is_err(),
            "case {corruption}"
        );
    }
}

#[test]
fn restart_cannot_reuse_an_earlier_native_writer_as_a_settlement_capability() {
    let (_dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let identity = identity(project, conversation, &writer);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let current = service.begin_execution_lifecycle().unwrap();
    assert!(validate(&service, &session, &writer, &identity, &active(&identity)).is_err());
    assert!(validate(&service, &current, &writer, &identity, &active(&identity)).is_err());
}
