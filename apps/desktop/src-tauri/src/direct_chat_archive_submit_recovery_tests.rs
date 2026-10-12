//! Real Store/codec/production routing callbacks. No provider is launched and
//! the fixture-only activation classifier is not a production activation grant.
use super::*;
use crate::direct_chat::archive_codec::submit_recovery::{reply, send};
use crate::direct_chat::preparation::SubmitRequest;
use crate::direct_chat::provider::ApprovalDecision;

fn submit(f: &Fixture) -> SubmitRequest {
    SubmitRequest {
        intent_id: Uuid::new_v4().to_string(),
        input: SendRequest {
            command_id: f.identity.request_id.to_string(),
            project_id: f.identity.project_id.to_string(),
            conversation_id: Some(f.identity.conversation_id.to_string()),
            prompt: "A status retry never sends these bytes".into(),
            provider: ChatProvider::Codex,
            parallel_enabled: false,
            working_copy_id: Some("original".into()),
            selected_skill: None,
            recall: None,
            settings: None,
        },
    }
}
fn fixture(state: RequestState, answered: bool) -> (Fixture, ReplyRequest) {
    let provider_request = Uuid::new_v4().to_string();
    let command = Uuid::new_v4().to_string();
    let response = RequestReply::Approval {
        decision: ApprovalDecision::Decline,
    };
    let f = Fixture::with_provider_requests(vec![PendingRequest {
        id: provider_request.clone(),
        kind: "command".into(),
        text: "Original request".into(),
        questions: vec![],
        state,
        response: answered.then(|| response.clone()),
        command_id: answered.then(|| command.clone()),
    }]);
    let request = ReplyRequest {
        project_id: f.identity.project_id.to_string(),
        conversation_id: f.identity.conversation_id.to_string(),
        turn_id: f.identity.turn_id.to_string(),
        request_id: provider_request,
        command_id: command,
        response,
    };
    (f, request)
}
fn counts(f: &Fixture) -> (u64, u64, u64) {
    let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events),(SELECT count(*) FROM projections)", [], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).unwrap()
}
fn no_legacy() -> Result<Status> {
    panic!("migrated request must not open legacy ChatService")
}

#[test]
fn bodyless_original_send_retry_never_opens_locked_legacy_or_creates_owner() {
    let f = Fixture::new();
    let request = submit(&f);
    f.remove_original_body();
    f.retain_legacy_fallback(true);
    let _inner = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let before = counts(&f);
    let status = send(&f.chat.backend, &request, no_legacy).unwrap();
    let wire = serde_json::to_value(status).unwrap();
    assert_eq!(
        wire["viewState"]["requested"]["commandId"],
        f.identity.request_id.to_string()
    );
    assert_eq!(
        wire["viewState"]["requested"]["turnId"],
        f.identity.turn_id.to_string()
    );
    assert_eq!(wire["viewState"]["requested"]["state"], "recoveryRequired");
    assert!(!wire["runtimeAvailable"].as_bool().unwrap());
    assert_eq!(counts(&f), before);
}
#[test]
fn unknown_send_or_mismatched_conversation_never_falls_back_or_consumes_preparation() {
    let f = Fixture::new();
    let before = counts(&f);
    for mismatch in 0..2 {
        let mut request = submit(&f);
        if mismatch == 0 {
            request.input.command_id = Uuid::new_v4().to_string();
        } else {
            request.input.conversation_id = Some(Uuid::new_v4().to_string());
        }
        assert!(send(&f.chat.backend, &request, no_legacy).is_err());
    }
    assert_eq!(counts(&f), before);
}
#[test]
fn exact_recorded_reply_recovers_without_active_latest_inner_or_pending_owner() {
    let (f, request) = fixture(RequestState::Resolved, true);
    f.remove_active_and_latest_discovery();
    f.retain_legacy_fallback(true);
    let _inner = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let before = counts(&f);
    let status =
        serde_json::to_value(reply(&f.chat.backend, &request, no_legacy).unwrap()).unwrap();
    assert_eq!(
        status["viewState"]["requested"]["commandId"],
        f.identity.request_id.to_string()
    );
    assert_eq!(
        status["viewState"]["requested"]["turn"]["requests"][0]["commandId"],
        request.command_id
    );
    assert_eq!(status["viewState"]["active"]["state"], "recoveryRequired");
    assert_eq!(status["viewState"]["latest"]["state"], "recoveryRequired");
    assert_eq!(status["viewState"]["history"]["state"], "recoveryRequired");
    assert!(status["viewState"]["originalControl"].is_null());
    assert!(status["conversation"].is_null());
    assert_eq!(counts(&f), before);
}
#[test]
fn different_reply_command_response_or_provider_request_cannot_acknowledge_original() {
    let (f, request) = fixture(RequestState::Written, true);
    let before = counts(&f);
    for mismatch in 0..5 {
        let mut request = request.clone();
        match mismatch {
            0 => request.command_id = Uuid::new_v4().to_string(),
            1 => request.request_id = Uuid::new_v4().to_string(),
            2 => {
                request.response = RequestReply::Approval {
                    decision: ApprovalDecision::ApproveOnce,
                }
            }
            3 => request.turn_id = Uuid::new_v4().to_string(),
            _ => request.conversation_id = Uuid::new_v4().to_string(),
        }
        assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
    }
    assert_eq!(counts(&f), before);
}
#[test]
fn unanswered_reply_and_lost_body_do_not_restore_provider_transmission() {
    let (f, request) = fixture(RequestState::Awaiting, false);
    let before = counts(&f);
    assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
    assert_eq!(counts(&f), before);
    let (f, request) = fixture(RequestState::Answered, true);
    f.remove_original_body();
    f.retain_legacy_fallback(false);
    let before = counts(&f);
    assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
    assert_eq!(counts(&f), before);
}
#[test]
fn deletion_and_revoked_core_refuse_send_and_reply_without_legacy_access() {
    for deleted in [true, false] {
        let (f, request) = fixture(RequestState::Resolved, true);
        let send_request = submit(&f);
        if deleted {
            f.revoke_lifecycle();
        } else {
            f.chat.backend.service.begin_execution_lifecycle().unwrap();
        }
        let before = counts(&f);
        assert!(send(&f.chat.backend, &send_request, no_legacy).is_err());
        assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
        assert_eq!(counts(&f), before);
    }
}
#[test]
fn missing_protected_original_refuses_even_when_exact_turn_and_legacy_body_survive() {
    let (f, request) = fixture(RequestState::Resolved, true);
    f.retain_legacy_fallback(false);
    let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [f.identity.request_key()]
        )
        .unwrap(),
        1
    );
    // The protected claim leaf still authenticates the original command after
    // mutable-head loss. Recover only the saved reply; no sender is recreated.
    let before = counts(&f);
    let status =
        serde_json::to_value(reply(&f.chat.backend, &request, no_legacy).unwrap()).unwrap();
    assert_eq!(
        status["viewState"]["requested"]["commandId"],
        f.identity.request_id.to_string()
    );
    assert_eq!(
        status["viewState"]["requested"]["turn"]["requests"][0]["commandId"],
        request.command_id
    );
    assert!(!status["runtimeAvailable"].as_bool().unwrap());
    assert_eq!(counts(&f), before);
    // Delete the actual protected original receipt, retaining indexed turn,
    // immutable inventory/Q survivors and stale legacy content as adversaries.
    assert_eq!(
        c.execute(
            "DELETE FROM commands WHERE projection_key=?1 AND command_id=?2",
            [f.identity.request_key(), f.identity.request_id.to_string()],
        )
        .unwrap(),
        1
    );
    drop(c);
    let before = counts(&f);
    assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
    assert_eq!(counts(&f), before);
}
#[test]
fn retained_original_stop_precedes_unavailable_startup_after_send_recovery_refuses() {
    let f = Fixture::new();
    let b = &f.chat.backend;
    let owner = Backend {
        service: Arc::clone(&b.service),
        session: Arc::clone(&b.session),
        blobs: Arc::clone(&b.blobs),
        workspace_root: b.workspace_root.clone(),
        _application_lock: b._application_lock.try_clone().unwrap(),
    };
    let mut prepared = preparation::PreparedIntents::default();
    let value = prepared
        .prepare_archive(
            owner,
            Arc::clone(&f.chat.lifecycle),
            preparation::PrepareRequest {
                project_id: f.identity.project_id.to_string(),
                conversation_id: None,
                prompt: "Original negative control".into(),
                provider: ChatProvider::Codex,
                parallel_enabled: false,
                working_copy_id: Some("original".into()),
                selected_skill: None,
                recall: None,
                settings: None,
            },
        )
        .unwrap();
    let request = SubmitRequest {
        intent_id: value.intent_id,
        input: value.input,
    };
    let consumed = prepared.consume_archive(b, &request).unwrap().unwrap();
    let key = f.chat.retain_archive_send(consumed).unwrap();
    let token = f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    let identity = token.identity().clone();
    // No publication exists. Failure to recover never consumes this original.
    assert!(send(b, &request, no_legacy).is_err());
    f.revoke_lifecycle();
    b.service.begin_execution_lifecycle().unwrap();
    let _inner = f.chat.inner.lock().unwrap();
    let _pending = f.chat.pending_publications.lock().unwrap();
    let route = controls::stop_before_runtime(
        &f.chat.lifecycle.archive_controls,
        &StopRequest {
            project_id: identity.project_id.to_string(),
            conversation_id: identity.conversation_id.to_string(),
            turn_id: identity.turn_id.to_string(),
        },
        || panic!("original Stop must precede unavailable startup/source"),
    )
    .unwrap();
    assert!(matches!(route, controls::StopRoute::Original(_)));
    assert!(token.requested());
}
#[test]
fn damaged_archive_mode_never_invokes_legacy_fallback() {
    let (f, request) = fixture(RequestState::Resolved, true);
    let send_request = submit(&f);
    let c = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    assert_eq!(
        c.execute(
            "UPDATE storage_format_versions SET version=2 WHERE format='direct_chat_journal'",
            []
        )
        .unwrap(),
        1
    );
    drop(c);
    let before = counts(&f);
    assert!(send(&f.chat.backend, &send_request, no_legacy).is_err());
    assert!(reply(&f.chat.backend, &request, no_legacy).is_err());
    assert_eq!(counts(&f), before);
}
