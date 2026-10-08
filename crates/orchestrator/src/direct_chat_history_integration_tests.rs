//! End-to-end read audits use real frozen source coverage and captured native
//! records. These fixtures never publish a resolved ActiveTurn or activate it.
use super::*;
use codeswitch_storage::{
    ordinary_archive::{ArchiveBodyQuarantine, ArchiveMappedBodyItem, SourceNamespace},
    BlobStore,
};

pub(super) fn register(
    service: &CoordinatorService,
    session: &CoreSession,
    project: Uuid,
    revision: u64,
    conversation: Uuid,
) -> DirectChatWriter {
    let writer = service
        .reserve_direct_chat_writer(session, project, revision, Uuid::new_v4())
        .unwrap();
    service
        .register_project_run(
            session,
            &writer,
            crate::project_activity::ProjectRunInput {
                conversation_id: conversation.to_string(),
                task_id: None,
                parent_run_id: None,
                provider: Provider::Codex,
                objective: "Original audit owner".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    writer
}
pub(super) fn freeze(
    service: &CoordinatorService,
    root: &Path,
    project: Uuid,
    conversation: Uuid,
    run: Uuid,
    request: Uuid,
) -> Uuid {
    // The newest source removed the turn; complete coverage must still use its
    // original occurrence. Neither historical phase is a settlement proof.
    for (revision, turns) in [
        serde_json::json!([{"id":run,"commandId":request,"prompt":"original request","phase":"completed"}]),
        serde_json::json!([]),
    ].into_iter().enumerate() {
        let body = serde_json::json!({"conversations":[{"id":conversation,"projectId":project,
            "title":"Original conversation","updatedAt":revision+1,"turns":turns}]});
        service.store.commit(SourceNamespace::Journal.key(), revision as u64,
            &format!("ownership-history-{revision}"), &body, &[]).unwrap();
    }
    let blobs = BlobStore::open(root.join("archive-blobs"), &[79; 32]).unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    service
        .store
        .begin_archive_migration(&gate, &"a".repeat(64), 0)
        .unwrap();
    while !service
        .store
        .archive_identity_migration_progress(&gate)
        .unwrap()
        .identity_scan_complete
    {
        service
            .store
            .step_archive_migration_identities(&gate)
            .unwrap();
    }
    let mut quarantine = None;
    while let Some(next) = service.store.prepare_next_archive_body_item(&gate).unwrap() {
        let reason = if matches!(next.item().kind(), ArchiveMigrationItemKind::ActiveTurn {
            project_id, conversation_id
        } if *project_id == project && *conversation_id == conversation)
        {
            quarantine.get_or_insert(next.publication_id());
            ArchiveBodyQuarantine::OwnerEvidenceRequired
        } else {
            ArchiveBodyQuarantine::NativeValidationRequired
        };
        service
            .store
            .publish_archive_body_item(
                &gate,
                &blobs,
                &next,
                &ArchiveMappedBodyItem::Quarantine(reason),
            )
            .unwrap();
    }
    while !service
        .store
        .archive_migration_source_validation_progress(&gate)
        .unwrap()
        .sources_complete
    {
        service
            .store
            .step_archive_migration_source_validation(&gate)
            .unwrap();
    }
    quarantine.unwrap()
}

#[test]
fn complete_audit_retains_removed_request_and_only_original_released_owner_is_settled() {
    let (dir, service, session, project, revision) = super::tests::native_service();
    let conversation = Uuid::new_v4();
    let request = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        writer.run_id,
        request,
    );
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    assert_eq!(audit.requests().len(), 1);
    assert_eq!(audit.requests()[0].identity.request_id, request);
    assert_eq!(audit.requests()[0].state, HistoricalOwnerState::Settled);
    assert_eq!(
        audit.active_observation(),
        &HistoricalActiveObservation::Settled
    );
    assert!(audit.unknown_associations().is_empty());
    assert!(audit.global_unknown().is_empty());
    audit.revalidate(&session).unwrap();
}
#[test]
fn complete_audit_preserves_original_held_owner_despite_terminal_phase_and_latest_absence() {
    let (dir, service, session, project, revision) = super::tests::native_service();
    let conversation = Uuid::new_v4();
    let request = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        writer.run_id,
        request,
    );
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    assert_eq!(audit.requests().len(), 1);
    assert!(
        matches!(&audit.requests()[0].state, HistoricalOwnerState::Unresolved(reasons)
        if reasons == &BTreeSet::from([OwnershipUnknownReason::WriterUnresolved]))
    );
    assert!(
        matches!(audit.active_observation(), HistoricalActiveObservation::OneOriginalOwner(identity)
        if identity.request_id == request && identity.turn_id == writer.run_id)
    );
}
#[test]
fn missing_native_original_is_unknown_even_with_complete_terminal_history() {
    let (dir, service, session, project, _) = super::tests::native_service();
    let conversation = Uuid::new_v4();
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    assert!(
        matches!(&audit.requests()[0].state, HistoricalOwnerState::Unresolved(reasons)
        if reasons.contains(&OwnershipUnknownReason::MissingNativeOwner))
    );
    assert_eq!(
        audit.active_observation(),
        &HistoricalActiveObservation::ReconciliationRequired
    );
}
#[test]
fn native_registration_without_frozen_request_prevents_false_empty_after_known_owner_finishes() {
    let (dir, service, session, project, revision) = super::tests::native_service();
    let conversation = Uuid::new_v4();
    let writer = register(&service, &session, project, revision, conversation);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let orphan = register(&service, &session, project, revision, conversation);
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        writer.run_id,
        Uuid::new_v4(),
    );
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    assert_eq!(audit.requests()[0].state, HistoricalOwnerState::Settled);
    assert_eq!(
        audit.unknown_associations(),
        &BTreeSet::from([orphan.run_id])
    );
    assert_eq!(audit.native_owners().len(), 2);
    assert_eq!(
        audit.active_observation(),
        &HistoricalActiveObservation::ReconciliationRequired
    );
}

#[test]
fn native_file_owner_is_classified_explicitly_without_becoming_an_agent_settlement() {
    let (dir, service, session, project, revision) = super::tests::native_service();
    let conversation = Uuid::new_v4();
    let finished = register(&service, &session, project, revision, conversation);
    service
        .finish_direct_chat_writer(&session, &finished, true)
        .unwrap();
    let file = service
        .reserve_native_file_writer(&session, &finished.working_copy, Uuid::new_v4())
        .unwrap();
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        finished.run_id,
        Uuid::new_v4(),
    );
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    assert!(matches!(
        audit.active_observation(),
        HistoricalActiveObservation::Settled
    ));
    assert!(audit.unknown_associations().is_empty());
    assert!(audit
        .native_owners()
        .iter()
        .any(|owner| owner.run_id == file.run_id
            && matches!(
                owner.classification,
                NativeOwnerClassification::NativeFileOperation
            )));
    let snapshot = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    let native = &snapshot.direct_chat_runs[&file.run_id];
    assert!(!native.finished);
    assert!(native
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
}
