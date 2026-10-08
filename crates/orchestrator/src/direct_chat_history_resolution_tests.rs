//! Real native audit -> intent -> atomic publication fixtures. No migration
//! activation or live provider work is performed by these tests.
use super::super::super::integration_tests::{freeze, register};
use super::super::super::tests::native_service;
use super::*;
use codeswitch_storage::ordinary_archive::{
    ActiveTurnRecord, ArchiveBlockerScope, ArchiveOwnershipOutcome, INDEXED_RECORD_FORMAT,
};

fn account(service: &CoordinatorService) {
    let gate = service.store.dispatch_guard().unwrap();
    while !service
        .store
        .step_archive_blocker_accounting(&gate)
        .unwrap()
        .complete
    {}
}
fn active_key(project: Uuid, conversation: Uuid) -> String {
    ActiveTurnRecord {
        format: INDEXED_RECORD_FORMAT,
        project_id: project,
        conversation_id: conversation,
        identity: None,
    }
    .key()
}
fn active(service: &CoordinatorService, project: Uuid, conversation: Uuid) -> ActiveTurnRecord {
    let proof = service
        .store
        .authenticated_latest_projection(&active_key(project, conversation))
        .unwrap()
        .unwrap();
    serde_json::from_value(proof.projection).unwrap()
}

#[test]
fn settled_native_resolution_publishes_once_and_exact_retry_returns_original_receipt() {
    let (dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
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
        Uuid::new_v4(),
    );
    account(&service);
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    let mut attempt = audit.prepare_resolution(&session).unwrap();
    let id = attempt.publication_id();
    let first = attempt.resolve(&session).unwrap();
    assert_eq!(first.publication.publication_id, id);
    assert_eq!(first.original_quarantine, quarantine);
    assert!(!first.publication.receipt.duplicate);
    assert!(matches!(first.outcome, ArchiveOwnershipOutcome::Settled));
    let original_head = service
        .store
        .authenticated_latest_projection(&active_key(project, conversation))
        .unwrap()
        .unwrap();
    assert_eq!(active(&service, project, conversation).identity, None);
    let retry = attempt.resolve(&session).unwrap();
    assert!(retry.publication.receipt.duplicate);
    assert_eq!(retry.publication.publication_id, id);
    assert_eq!(
        retry.publication.receipt.revision,
        first.publication.receipt.revision
    );
    let repeated_head = service
        .store
        .authenticated_latest_projection(&active_key(project, conversation))
        .unwrap()
        .unwrap();
    assert_eq!(original_head.command_id, repeated_head.command_id);
    assert_eq!(original_head.projection, repeated_head.projection);
}
#[test]
fn terminal_history_keeps_original_active_identity_and_receipt_never_releases_writer() {
    let (dir, service, session, project, revision) = native_service();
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
    account(&service);
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    let mut attempt = audit.prepare_resolution(&session).unwrap();
    let receipt = attempt.resolve(&session).unwrap();
    assert!(
        matches!(receipt.outcome, ArchiveOwnershipOutcome::OneOriginalOwner { request_id } if request_id == request)
    );
    let identity = active(&service, project, conversation).identity.unwrap();
    assert_eq!(identity.turn_id, writer.run_id);
    assert_eq!(identity.request_id, request);
    let snapshot = ExecutionAuthority::new(&service.store).snapshot().unwrap();
    let run = &snapshot.direct_chat_runs[&writer.run_id];
    assert!(!run.finished);
    assert!(run
        .leases
        .iter()
        .all(|lease| lease.state == LeaseState::Held));
    let publication = attempt.publication_id();
    drop(attempt);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
    let gate = service.store.dispatch_guard().unwrap();
    let historical = service
        .store
        .read_archive_ownership_resolution(&gate, publication)
        .unwrap()
        .unwrap();
    // Exact history remains the original observation; it is not a current owner
    // verdict and does not run the classifier or overwrite the active pointer.
    assert!(
        matches!(historical.outcome, ArchiveOwnershipOutcome::OneOriginalOwner { request_id } if request_id == request)
    );
    assert_eq!(
        active(&service, project, conversation).identity,
        Some(identity)
    );
    drop(gate);
    let current = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    let mut next = current.prepare_resolution(&session).unwrap();
    assert_ne!(next.publication_id(), publication);
    let settled = next.resolve(&session).unwrap();
    assert!(matches!(settled.outcome, ArchiveOwnershipOutcome::Settled));
    assert_eq!(active(&service, project, conversation).identity, None);
    let original = service
        .store
        .read_archive_ownership_resolution(&next.audit.gate, publication)
        .unwrap()
        .unwrap();
    assert!(
        matches!(original.outcome, ArchiveOwnershipOutcome::OneOriginalOwner { request_id } if request_id == request)
    );
}
#[test]
fn absent_native_original_remains_application_blocker_without_an_active_record() {
    let (dir, service, session, project, _) = native_service();
    let conversation = Uuid::new_v4();
    let quarantine = freeze(
        &service,
        dir.path(),
        project,
        conversation,
        Uuid::new_v4(),
        Uuid::new_v4(),
    );
    account(&service);
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    let mut attempt = audit.prepare_resolution(&session).unwrap();
    let receipt = attempt.resolve(&session).unwrap();
    assert!(matches!(receipt.outcome, ArchiveOwnershipOutcome::Unknown));
    let ledger = service
        .store
        .read_archive_quarantine_accounting(&attempt.audit.gate, quarantine)
        .unwrap()
        .unwrap();
    assert!(matches!(ledger.scope, ArchiveBlockerScope::Application));
    assert!(service
        .store
        .load_projection(&active_key(project, conversation))
        .unwrap()
        .is_none());
}
#[test]
fn changed_exact_native_capture_refuses_publication_before_a_cached_settled_view_can_be_used() {
    let (dir, service, session, project, revision) = native_service();
    let conversation = Uuid::new_v4();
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
        Uuid::new_v4(),
    );
    account(&service);
    let audit = service
        .audit_historical_ordinary_owners(&session, quarantine)
        .unwrap();
    let mut attempt = audit.prepare_resolution(&session).unwrap();
    let original = service.store.load_projection(KEY).unwrap().unwrap();
    let mut changed: StoredExecution = serde_json::from_value(original.value).unwrap();
    changed.snapshot.revision += 1;
    // Fault injection reuses the retained gate to avoid acquiring it twice.
    // A later uninventoried aggregate must not match the captured exact bytes.
    service
        .store
        .commit_with_updates_with_dispatch(
            &attempt.audit.gate,
            KEY,
            original.revision,
            "ownership-resolution-capture-fault",
            &serde_json::to_value(changed).unwrap(),
            &[],
            &[],
            &[],
        )
        .unwrap();
    assert!(attempt.resolve(&session).is_err());
    assert!(service
        .store
        .load_projection(&active_key(project, conversation))
        .unwrap()
        .is_none());
    assert!(service
        .store
        .read_archive_ownership_resolution(&attempt.audit.gate, attempt.publication_id())
        .unwrap()
        .is_none());
}
