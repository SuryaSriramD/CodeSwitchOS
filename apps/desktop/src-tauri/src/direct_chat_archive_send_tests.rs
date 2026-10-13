//! Joined actual desktop preparation -> pending custody -> native origin,
//! reservation, registration and archive claim. No provider or inferred permit.
use super::super::store_fixture::Fixture;
use super::*;
use crate::direct_chat::preparation::{PrepareRequest, PreparedIntents, SubmitRequest};
use codeswitch_orchestrator::ordinary_history::OrdinarySendDisposition as D;
use codeswitch_storage::ordinary_archive::ArchiveRecordRead;

fn backend(f: &Fixture) -> Backend {
    let b = &f.chat.backend;
    Backend {
        service: Arc::clone(&b.service),
        session: Arc::clone(&b.session),
        blobs: Arc::clone(&b.blobs),
        workspace_root: b.workspace_root.clone(),
        _application_lock: b._application_lock.try_clone().unwrap(),
    }
}
pub(super) fn input(f: &Fixture) -> PrepareRequest {
    PrepareRequest {
        project_id: f.identity.project_id.to_string(),
        conversation_id: None,
        prompt: "Native archived input".into(),
        provider: ChatProvider::Codex,
        parallel_enabled: false,
        working_copy_id: Some("original".into()),
        selected_skill: None,
        recall: None,
        settings: None,
    }
}
pub(super) fn consumed(
    f: &Fixture,
    request: PrepareRequest,
) -> crate::direct_chat::preparation::archive::ConsumedArchivePreparation {
    let mut prepared = PreparedIntents::default();
    let original = prepared
        .prepare_archive(backend(f), Arc::clone(&f.chat.lifecycle), request)
        .unwrap();
    prepared
        .consume_archive(
            &f.chat.backend,
            &SubmitRequest {
                intent_id: original.intent_id,
                input: original.input,
            },
        )
        .unwrap()
        .unwrap()
}
pub(super) fn count(f: &Fixture) -> u64 {
    let c = rusqlite::Connection::open(f.database_path()).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |row| row.get(0))
        .unwrap()
}
pub(super) fn publish(pending: &mut PendingPublications, key: PendingKey) {
    for expected in [
        D::OriginRetained,
        D::WriterHeld,
        D::RunHeld,
        D::FreshRetained,
    ] {
        assert_eq!(pending.advance_send(key).unwrap(), expected);
    }
}
#[test]
fn actual_pending_ledger_keeps_original_fresh_custody_across_repeated_outer_requests() {
    let f = Fixture::with_provider_current();
    let original = consumed(&f, input(&f));
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let before = count(&f);
    let key = pending.retain_send(original).unwrap();
    assert_eq!(count(&f), before); // Retain does no durable effect.
    publish(&mut pending, key);
    let committed = count(&f);
    let bytes = pending.originals.retained_bytes;
    assert!(bytes > 0 && pending.originals.entries.len() == 1);
    for _ in 0..3 {
        assert_eq!(pending.advance_send(key).unwrap(), D::FreshRetained);
        assert_eq!(
            pending.recover_send_publication(key).unwrap(),
            D::FreshRetained
        );
        assert_eq!(count(&f), committed);
        assert_eq!(pending.originals.retained_bytes, bytes);
    }
    assert!(pending.publish(key).is_err()); // Generic publisher cannot move Fresh out.
    assert_eq!(pending.originals.entries.len(), 1);
    let view = f
        .chat
        .backend
        .service
        .ordinary_history_working_view(
            &f.chat.backend.session,
            &f.chat.backend.blobs,
            key.project,
            key.conversation,
        )
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity.unwrap().request_id, key.request);
    let ArchiveRecordRead::Present(content) = view.content.unwrap() else {
        panic!()
    };
    assert_eq!(content.conversation.record.last_turn_ordinal, 1);
    assert_eq!(content.conversation.record.closed_through_ordinal, 0);
    assert!(f
        .chat
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
}
#[test]
fn shared_capacity_refuses_a_send_before_start_receipt_or_native_reservation() {
    let f = Fixture::with_provider_current();
    let before = count(&f);
    let mut pending = f.chat.pending_publications.lock().unwrap();
    for _ in 0..MAX_PENDING {
        pending.retain_send(consumed(&f, input(&f))).unwrap();
    }
    assert!(pending.retain_send(consumed(&f, input(&f))).is_err());
    assert_eq!(pending.originals.entries.len(), MAX_PENDING);
    assert_eq!(count(&f), before);
    let copy = f
        .chat
        .backend
        .service
        .resolve_working_copy(&f.chat.backend.session, f.identity.project_id, "original")
        .unwrap();
    let writer = f
        .chat
        .backend
        .service
        .reserve_working_copy_writer(&f.chat.backend.session, &copy.binding, Uuid::new_v4())
        .unwrap();
    f.chat
        .backend
        .service
        .finish_direct_chat_writer(&f.chat.backend.session, &writer, true)
        .unwrap();
}
#[test]
fn failed_reservation_retains_original_stage_and_does_not_retry_after_competitor_finishes() {
    let f = Fixture::with_provider_current();
    let b = &f.chat.backend;
    let copy = b
        .service
        .resolve_working_copy(&b.session, f.identity.project_id, "original")
        .unwrap();
    let competing = b
        .service
        .reserve_working_copy_writer(&b.session, &copy.binding, Uuid::new_v4())
        .unwrap();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let key = pending.retain_send(consumed(&f, input(&f))).unwrap();
    assert_eq!(pending.advance_send(key).unwrap(), D::OriginRetained);
    assert!(pending.advance_send(key).is_err());
    b.service
        .finish_direct_chat_writer(&b.session, &competing, true)
        .unwrap();
    let before = count(&f);
    assert!(pending.advance_send(key).is_err());
    assert!(pending.recover_send_publication(key).is_err());
    assert_eq!(count(&f), before);
    assert_eq!(pending.originals.entries.len(), 1);
    let Publication::Send(original) = &pending.originals.entries[&key.scope()] else {
        panic!()
    };
    assert_eq!(original.disposition(), D::RecoveryRequired);
}
#[test]
fn original_closing_or_core_replacement_fences_retained_send_before_next_effect() {
    for change_core in [false, true] {
        let f = Fixture::with_provider_current();
        let mut pending = f.chat.pending_publications.lock().unwrap();
        let key = pending.retain_send(consumed(&f, input(&f))).unwrap();
        assert_eq!(pending.advance_send(key).unwrap(), D::OriginRetained);
        if change_core {
            let _new = f.chat.backend.service.begin_execution_lifecycle().unwrap();
        } else {
            f.chat.lifecycle.closing.store(true, Ordering::SeqCst);
        }
        let before = count(&f);
        assert!(pending.advance_send(key).is_err());
        assert_eq!(count(&f), before);
        assert_eq!(pending.originals.entries.len(), 1);
    }
}
#[test]
fn existing_held_body_and_automatic_copy_never_fall_back_to_a_new_blank_conversation() {
    let f = Fixture::with_provider_current();
    let before = count(&f);
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let mut existing = input(&f);
    existing.conversation_id = Some(f.identity.conversation_id.to_string());
    assert!(pending.retain_send(consumed(&f, existing)).is_err());
    let mut automatic = input(&f);
    automatic.working_copy_id = None;
    assert!(pending.retain_send(consumed(&f, automatic)).is_err());
    assert_eq!(count(&f), before);
    assert!(pending.originals.entries.is_empty());
}
#[test]
fn restart_or_dropped_pending_custody_cannot_reconstruct_fresh_or_release_original_writer() {
    let f = Fixture::with_provider_current();
    let b = &f.chat.backend;
    let mut pending = PendingPublications::new(b).unwrap();
    let key = pending.retain_send(consumed(&f, input(&f))).unwrap();
    publish(&mut pending, key);
    drop(pending);
    let mut restarted = PendingPublications::new(b).unwrap();
    assert!(restarted.advance_send(key).is_err());
    assert!(restarted.recover_send_publication(key).is_err());
    let copy = b
        .service
        .resolve_working_copy(&b.session, f.identity.project_id, "original")
        .unwrap();
    assert!(b
        .service
        .reserve_working_copy_writer(&b.session, &copy.binding, Uuid::new_v4())
        .is_err());
    let view = b
        .service
        .ordinary_history_working_view(&b.session, &b.blobs, key.project, key.conversation)
        .unwrap();
    let ArchiveRecordRead::Present(active) = view.active.unwrap() else {
        panic!()
    };
    assert_eq!(active.record.identity.unwrap().request_id, key.request);
}
