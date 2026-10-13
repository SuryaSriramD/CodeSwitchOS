//! Actual native original negative signals; no provider is launched. The shared
//! activated Store fixture does not establish production quiescence/admission.
use super::super::store_fixture::Fixture;
use super::*;
use crate::direct_chat::preparation::{PrepareRequest, PreparedIntents, SubmitRequest};
use codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition as D;
fn retain(f: &Fixture) -> (pending::PendingKey, RequestIdentity) {
    let b = &f.chat.backend;
    let owner = Backend {
        service: Arc::clone(&b.service),
        session: Arc::clone(&b.session),
        blobs: Arc::clone(&b.blobs),
        workspace_root: b.workspace_root.clone(),
        _application_lock: b._application_lock.try_clone().unwrap(),
    };
    let mut registry = PreparedIntents::default();
    let prepared = registry
        .prepare_archive(
            owner,
            Arc::clone(&f.chat.lifecycle),
            PrepareRequest {
                project_id: f.identity.project_id.to_string(),
                conversation_id: None,
                prompt: "Original cancellation fixture".into(),
                provider: ChatProvider::Codex,
                parallel_enabled: false,
                working_copy_id: Some("original".into()),
                selected_skill: None,
                recall: None,
                settings: None,
            },
        )
        .unwrap();
    let consumed = registry
        .consume_archive(
            b,
            &SubmitRequest {
                intent_id: prepared.intent_id,
                input: prepared.input,
            },
        )
        .unwrap()
        .unwrap();
    let key = f.chat.retain_archive_send(consumed).unwrap();
    let control = f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    (key, control.identity().clone())
}
fn publish(f: &Fixture, key: pending::PendingKey) {
    for expected in [
        D::OriginRetained,
        D::WriterHeld,
        D::RunHeld,
        D::FreshRetained,
    ] {
        assert_eq!(f.chat.advance_archive_send(key).unwrap(), expected);
    }
}
fn request(id: &RequestIdentity) -> StopRequest {
    StopRequest {
        project_id: id.project_id.to_string(),
        conversation_id: id.conversation_id.to_string(),
        turn_id: id.turn_id.to_string(),
    }
}
#[test]
fn registered_original_stop_precedes_native_effects_and_is_not_reset_by_retry() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    let observed = f
        .chat
        .lifecycle
        .archive_controls
        .request(&request(&id))
        .unwrap()
        .unwrap();
    assert!(observed.requested);
    assert_eq!(observed.identity, id);
    assert!(f.chat.advance_archive_send(key).is_err());
    assert!(f.chat.advance_archive_send(key).is_err());
    let token = f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap();
    assert!(token.requested());
}
#[test]
fn cancellation_does_not_wait_for_pending_cache_inner_or_broker_service_locks() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    publish(&f, key);
    let broker = DirectChatBroker {
        lifecycle: Arc::clone(&f.chat.lifecycle),
        ..Default::default()
    };
    let _pending = f.chat.pending_publications.lock().unwrap();
    let _cache = f.chat.archive_runtime.lock().unwrap();
    let _inner = f.chat.inner.lock().unwrap();
    let _service = broker.service.lock().unwrap();
    let ack = broker
        .lifecycle
        .archive_controls
        .request(&request(&id))
        .unwrap()
        .unwrap();
    assert!(ack.requested);
    let wire = serde_json::to_value(wire::stop_requested(ack).unwrap()).unwrap();
    assert_eq!(wire["viewState"]["active"]["state"], "held");
    assert_eq!(wire["viewState"]["originalControl"]["stopRequested"], true);
    assert_eq!(wire["viewState"]["originalControl"]["canRequestStop"], true);
    assert_eq!(wire["viewState"]["originalControl"]["canReply"], false);
    assert_eq!(
        wire["viewState"]["active"]["request"]["state"],
        "recoveryRequired"
    );
    assert!(wire["conversation"].is_null());
    assert_eq!(wire["runtimeAvailable"], false);
}
#[test]
fn deletion_revoked_core_and_missing_body_cannot_remove_retained_negative_control() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    publish(&f, key);
    f.revoke_lifecycle();
    f.chat.backend.service.begin_execution_lifecycle().unwrap();
    f.chat.lifecycle.closing.store(true, Ordering::Release);
    let ack = f
        .chat
        .lifecycle
        .archive_controls
        .request(&request(&id))
        .unwrap()
        .unwrap();
    assert!(ack.requested);
    assert_eq!(ack.identity, id);
    assert!(f.chat.advance_archive_send(key).is_err());
}
#[test]
fn body_failure_during_attachment_keeps_stop_registered_before_any_cache_read() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    publish(&f, key);
    let b = &f.chat.backend;
    let loaded = working_set::load::load(
        &b.service,
        &b.session,
        &b.blobs,
        working_set::WorkingScope {
            project: id.project_id,
            conversation: id.conversation_id,
        },
    )
    .unwrap();
    let working_set::WorkingLookup::Present((_, latest)) = loaded.entry.baselines() else {
        panic!()
    };
    std::fs::remove_file(
        b.workspace_root
            .parent()
            .unwrap()
            .join("blobs")
            .join(format!(
                "{}.blob",
                latest.turn.as_ref().unwrap().record.body.hash
            )),
    )
    .unwrap();
    assert!(f.chat.attach_archive_send(key).is_err());
    assert!(
        f.chat
            .lifecycle
            .archive_controls
            .request(&request(&id))
            .unwrap()
            .unwrap()
            .requested
    );
}
#[test]
fn scope_mismatch_and_restarted_registry_do_not_adopt_original_by_ids() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    let mut foreign = request(&id);
    foreign.project_id = Uuid::new_v4().to_string();
    assert!(f
        .chat
        .lifecycle
        .archive_controls
        .request(&foreign)
        .unwrap()
        .is_none());
    assert!(!f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_control(key)
        .unwrap()
        .requested());
    assert!(ArchiveControls::default()
        .request(&request(&id))
        .unwrap()
        .is_none());
    assert!(f
        .chat
        .lifecycle
        .archive_controls
        .observe(
            id.project_id,
            id.conversation_id,
            id.turn_id,
            Uuid::new_v4()
        )
        .unwrap()
        .is_none());
}
#[test]
fn shutdown_signals_all_originals_without_body_or_pending_access() {
    let f = Fixture::with_provider_current();
    let (key, id) = retain(&f);
    let _pending = f.chat.pending_publications.lock().unwrap();
    f.chat.lifecycle.shutdown();
    assert!(
        f.chat
            .lifecycle
            .archive_controls
            .observe(id.project_id, id.conversation_id, id.turn_id, id.request_id)
            .unwrap()
            .unwrap()
            .requested
    );
    drop(_pending);
    assert!(f.chat.advance_archive_send(key).is_err());
}

#[test]
fn original_stop_never_invokes_startup_and_absent_control_cannot_open_activated_legacy() {
    let f = Fixture::with_provider_current();
    let (_, id) = retain(&f);
    let route = stop_before_runtime(&f.chat.lifecycle.archive_controls, &request(&id), || {
        panic!("Startup/runtime lookup must not precede original cancellation")
    })
    .unwrap();
    let StopRoute::Original(ack) = route else {
        panic!("Original control was lost")
    };
    let wire = serde_json::to_value(ack).unwrap();
    assert_eq!(wire["viewState"]["originalControl"]["stopRequested"], true);
    let mut called = false;
    assert!(
        stop_before_runtime(&ArchiveControls::default(), &request(&id), || {
            called = true;
            Err("Startup unavailable".into())
        })
        .is_err()
    );
    assert!(called);
    assert!(require_legacy_stop(&f.chat.backend).is_err());
}

#[path = "direct_chat_archive_evaluation_stop_tests.rs"]
mod evaluation_stop_tests;
