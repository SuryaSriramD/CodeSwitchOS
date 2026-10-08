//! These tests join actual archive, evidence and desktop readers. Fixture
//! activation is test-only; none of these observations authorizes a provider.
use super::{store_fixture::Fixture, *};
use codeswitch_storage::ordinary_archive::{ArchiveRecordRead, ExactRequestRead};
use serde_json::json;

#[test]
fn archived_question_page_and_read_use_original_without_legacy_cache() {
    let f = Fixture::new();
    let before = {
        let inner = f.chat.inner.lock().unwrap();
        assert!(inner.journal.conversations.is_empty());
        (
            inner.revision,
            serde_json::to_value(&inner.journal).unwrap(),
        )
    };
    let page = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    assert_eq!(page.groups.len(), 1);
    assert_eq!(page.unavailable_count, 0);
    assert_eq!(page.coverage, "exactDeliveredHistoricalQuestions");
    assert!(!page.execution_available);
    let group = &page.groups[0];
    assert_eq!(
        group.originating_request_id,
        f.identity.request_id.to_string()
    );
    assert_eq!(group.turn_id, f.identity.turn_id.to_string());
    assert_eq!(group.item_id, "archived-original-question");
    assert_eq!(group.message_sequence, 1);
    assert_eq!(
        group.questions[0].options.as_ref().unwrap(),
        &vec!["Reviewed".to_string(), "Needs changes".to_string()]
    );
    assert!(!group.execution_available);
    let read = f
        .chat
        .read_archive_async_question(f.read_request(group))
        .unwrap();
    assert_eq!(read.identity, group.identity);
    assert_eq!(read.originating_request_id, group.originating_request_id);
    assert!(!read.execution_available);
    let inner = f.chat.inner.lock().unwrap();
    assert_eq!(
        (
            inner.revision,
            serde_json::to_value(&inner.journal).unwrap()
        ),
        before
    );
    assert!(inner.active.is_empty());
    assert!(inner.evidence_identities.is_empty());
}

#[test]
fn question_page_resolves_adjacent_raw_evidence_across_page_boundary() {
    let f = Fixture::new();
    let mut request = f.page_request();
    request.limit = 1;
    let raw = f.chat.archive_async_question_page(request.clone()).unwrap();
    assert!(raw.groups.is_empty());
    assert!(raw.has_more);
    request.after_revision = raw.next_revision;
    request.through_revision = raw.through_revision;
    let assistant = f.chat.archive_async_question_page(request).unwrap();
    assert_eq!(assistant.groups.len(), 1);
    assert_eq!(assistant.unavailable_count, 0);
    assert!(!assistant.has_more);
    f.chat
        .read_archive_async_question(f.read_request(&assistant.groups[0]))
        .unwrap();
}

#[test]
fn missing_active_and_latest_discovery_do_not_hide_exact_original_questions() {
    let f = Fixture::new();
    let page = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    let request = f.read_request(&page.groups[0]);
    f.remove_active_and_latest_discovery();
    let backend = &f.chat.backend;
    let working = backend
        .service
        .ordinary_history_working_view(
            &backend.session,
            &backend.blobs,
            f.identity.project_id,
            f.identity.conversation_id,
        )
        .unwrap();
    assert!(matches!(
        working.active.unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    assert!(matches!(
        working.content.unwrap(),
        ArchiveRecordRead::RecoveryRequired { .. }
    ));
    let page = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    assert_eq!(page.groups.len(), 1);
    assert_eq!(page.unavailable_count, 0);
    assert_eq!(
        f.chat
            .read_archive_async_question(request)
            .unwrap()
            .identity,
        page.groups[0].identity
    );
}

#[test]
fn malformed_legacy_cache_cannot_change_authenticated_archived_question() {
    let f = Fixture::new();
    let original = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    f.retain_legacy_fallback(true);
    let current = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    assert_eq!(current.groups.len(), 1);
    assert_eq!(current.groups[0].identity, original.groups[0].identity);
    assert_eq!(
        f.chat
            .read_archive_async_question(f.read_request(&original.groups[0]))
            .unwrap()
            .identity,
        original.groups[0].identity
    );
}

#[test]
fn missing_original_body_refuses_question_read_even_with_matching_legacy_body() {
    let f = Fixture::new();
    let original = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    let request = f.read_request(&original.groups[0]);
    f.retain_legacy_fallback(false);
    f.remove_original_body();
    assert_eq!(
        f.chat.inner.lock().unwrap().journal.conversations[0].turns[0].command_id,
        f.identity.request_id.to_string()
    );
    let page = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    assert!(page.groups.is_empty());
    assert_eq!(page.unavailable_count, 1);
    assert!(!page.execution_available);
    assert!(f.chat.read_archive_async_question(request).is_err());
    assert!(f.chat.inner.lock().unwrap().active.is_empty());
}

#[test]
fn lifecycle_revocation_invalidates_previously_read_archived_question() {
    let f = Fixture::new();
    let original = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    let request = f.read_request(&original.groups[0]);
    f.retain_legacy_fallback(false);
    f.revoke_lifecycle();
    assert!(f
        .chat
        .archive_async_question_page(f.page_request())
        .is_err());
    assert!(f.chat.read_archive_async_question(request).is_err());
    assert!(status::read(&f.chat.backend, &f.status_request(true)).is_err());
}

#[test]
fn changed_native_core_invalidates_previously_read_archived_question() {
    let f = Fixture::new();
    let original = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    let request = f.read_request(&original.groups[0]);
    f.retain_legacy_fallback(false);
    let replacement = f.chat.backend.service.begin_execution_lifecycle().unwrap();
    assert_ne!(
        replacement.generation(),
        f.chat.backend.session.generation()
    );
    assert!(f
        .chat
        .archive_async_question_page(f.page_request())
        .is_err());
    assert!(f.chat.read_archive_async_question(request).is_err());
    assert!(status::read(&f.chat.backend, &f.status_request(true)).is_err());
}

#[test]
fn selected_status_preserves_held_original_identity_after_body_loss() {
    let f = Fixture::new();
    let original = status::read(&f.chat.backend, &f.status_request(true)).unwrap();
    let original = serde_json::to_value(original).unwrap();
    assert_eq!(original["viewState"]["version"], 2);
    assert_eq!(original["viewState"]["active"]["state"], "held");
    assert_eq!(
        original["viewState"]["active"]["request"]["turn"]["phase"],
        "completed"
    );
    f.retain_legacy_fallback(false);
    f.remove_original_body();
    let backend = &f.chat.backend;
    assert!(!matches!(
        backend.service.ordinary_history_request(
            &backend.session,
            &backend.blobs,
            f.identity.project_id,
            f.identity.request_id
        ),
        Ok(ExactRequestRead::Present { .. })
    ));
    let observed = status::read(backend, &f.status_request(true)).unwrap();
    assert!(!observed.runtime_available);
    assert!(!observed.signed_in);
    assert!(observed.conversation.is_none());
    let observed = serde_json::to_value(observed).unwrap();
    let view = &observed["viewState"];
    assert_eq!(view["version"], 2);
    assert_eq!(view["projectId"], json!(f.identity.project_id));
    assert_eq!(view["conversationId"], json!(f.identity.conversation_id));
    assert_eq!(view["active"]["state"], "held");
    assert_eq!(
        view["active"]["request"]["commandId"],
        json!(f.identity.request_id)
    );
    assert_eq!(
        view["active"]["request"]["turnId"],
        json!(f.identity.turn_id)
    );
    assert_eq!(view["active"]["request"]["state"], "recoveryRequired");
    assert_eq!(view["requested"]["commandId"], json!(f.identity.request_id));
    assert_eq!(view["requested"]["state"], "recoveryRequired");
    assert_eq!(view["requested"]["turnId"], json!(f.identity.turn_id));
    assert_eq!(view["history"]["state"], "recoveryRequired");
    let command_only = status::read(backend, &f.status_request(false)).unwrap();
    let command_only = serde_json::to_value(command_only).unwrap();
    assert_eq!(command_only["viewState"], observed["viewState"]);
}

#[test]
fn activated_question_route_works_without_any_chat_service_or_broker_entry() {
    let f = Fixture::new();
    let request = f.page_request();
    let (backend, _files) = f.into_backend();
    let broker = DirectChatBroker::default();
    let page = async_questions::page_routed(&backend, &broker, request).unwrap();
    assert_eq!(page.groups.len(), 1);
    assert_eq!(page.unavailable_count, 0);
    let group = &page.groups[0];
    let read = async_questions::read_routed(
        &backend,
        &broker,
        async_questions::QuestionReadRequest {
            project_id: group.project_id.clone(),
            conversation_id: group.conversation_id.clone(),
            turn_id: group.turn_id.clone(),
            raw_evidence: group.raw_evidence.clone(),
            assistant_evidence: group.assistant_evidence.clone(),
            expected_identity: Some(group.identity.clone()),
        },
    )
    .unwrap();
    assert_eq!(read.identity, group.identity);
    assert!(!read.execution_available);
    assert!(broker.service.lock().unwrap().is_none());
    assert!(broker.lifecycle.runs.lock().unwrap().is_empty());
    assert_eq!(broker.lifecycle.active.load(Ordering::SeqCst), 0);
}

#[test]
fn activated_route_does_not_create_a_legacy_fallback_after_original_body_loss() {
    let f = Fixture::new();
    let page = f
        .chat
        .archive_async_question_page(f.page_request())
        .unwrap();
    let read = f.read_request(&page.groups[0]);
    let request = f.page_request();
    f.remove_original_body();
    let (backend, _files) = f.into_backend();
    let broker = DirectChatBroker::default();
    let page = async_questions::page_routed(&backend, &broker, request).unwrap();
    assert!(page.groups.is_empty());
    assert_eq!(page.unavailable_count, 1);
    assert!(async_questions::read_routed(&backend, &broker, read).is_err());
    assert!(broker.service.lock().unwrap().is_none());
}

#[test]
fn activated_route_checks_current_core_and_lifecycle_without_a_chat_service() {
    for revoke_core in [false, true] {
        let f = Fixture::new();
        let page = f
            .chat
            .archive_async_question_page(f.page_request())
            .unwrap();
        let read = f.read_request(&page.groups[0]);
        let request = f.page_request();
        if revoke_core {
            f.chat.backend.service.begin_execution_lifecycle().unwrap();
        } else {
            f.revoke_lifecycle();
        }
        let (backend, _files) = f.into_backend();
        let broker = DirectChatBroker::default();
        assert!(async_questions::page_routed(&backend, &broker, request).is_err());
        assert!(async_questions::read_routed(&backend, &broker, read).is_err());
        assert!(broker.service.lock().unwrap().is_none());
    }
}

#[test]
fn activated_cached_broker_refuses_legacy_open_without_replacing_original() {
    let f = Fixture::new();
    f.retain_legacy_fallback(false);
    let (service, files) = f.into_cached();
    let runtime = async_questions::test_runtime(&service.backend, files.path());
    let broker = DirectChatBroker::default();
    let before = serde_json::to_value(&service.inner.lock().unwrap().journal).unwrap();
    *broker.service.lock().unwrap() = Some(Arc::clone(&service));
    assert!(broker.open(&runtime).is_err());
    assert!(Arc::ptr_eq(
        broker.service.lock().unwrap().as_ref().unwrap(),
        &service
    ));
    assert_eq!(
        serde_json::to_value(&service.inner.lock().unwrap().journal).unwrap(),
        before
    );
    assert!(broker.lifecycle.runs.lock().unwrap().is_empty());
}

#[test]
fn command_only_archived_status_uses_protected_identity_without_opening_chat_service() {
    let f = Fixture::new();
    let request = f.status_request(false);
    let identity = f.identity.clone();
    f.remove_original_body();
    let (backend, files) = f.into_backend();
    let runtime = async_questions::test_runtime(&backend, files.path());
    let observed = status::route(&runtime, &request).unwrap().unwrap();
    assert!(observed.conversation.is_none());
    assert!(!observed.runtime_available && !observed.signed_in);
    let observed = serde_json::to_value(observed).unwrap();
    assert_eq!(
        observed["viewState"]["conversationId"],
        json!(identity.conversation_id)
    );
    assert_eq!(observed["viewState"]["active"]["state"], "held");
    assert_eq!(
        observed["viewState"]["requested"]["turnId"],
        json!(identity.turn_id)
    );
    assert_eq!(
        observed["viewState"]["requested"]["state"],
        "recoveryRequired"
    );
}

#[test]
fn original_status_rejects_wrong_scope_and_unknown_command_never_selects_latest() {
    let f = Fixture::new();
    let mut request = f.status_request(true);
    request.conversation_id = Some(Uuid::new_v4().to_string());
    assert!(status::read(&f.chat.backend, &request).is_err());
    request = f.status_request(false);
    request.project_id = Uuid::new_v4().to_string();
    assert!(status::read(&f.chat.backend, &request).is_err());
    request = f.status_request(false);
    request.command_id = Some(Uuid::new_v4().to_string());
    assert!(status::read(&f.chat.backend, &request).is_err());
    // Explicit original conversation selection is independent of an unknown
    // requested command. Its real owner remains held; the command is not Fresh.
    request.conversation_id = Some(f.identity.conversation_id.to_string());
    let observed = serde_json::to_value(status::read(&f.chat.backend, &request).unwrap()).unwrap();
    assert_eq!(observed["viewState"]["active"]["state"], "held");
    assert_eq!(
        observed["viewState"]["requested"]["state"],
        "recoveryRequired"
    );
    assert!(observed["viewState"]["requested"]["turnId"].is_null());
}

#[test]
fn missing_protected_original_proof_is_recovery_and_never_catalog_fallback() {
    let f = Fixture::new();
    let request = f.status_request(false);
    let identity = f.identity.clone();
    let (backend, files) = f.into_backend();
    let db = rusqlite::Connection::open(files.path().join("state.db")).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    db.pragma_update(None, "foreign_keys", "OFF").unwrap();
    // Retain inventory/claim evidence while removing the exact original receipt.
    // This is corruption, not legitimate erasure or a new unused request.
    db.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [identity.request_id.to_string()],
    )
    .unwrap();
    assert!(status::read(&backend, &request).is_err());
    assert!(backend
        .service
        .ordinary_history_request_identity(
            &backend.session,
            identity.project_id,
            identity.request_id
        )
        .is_err());
}
