//! Joined live custody + actual Store updates, with no provider dispatch.
//! Archive activation in Fixture is synthetic and does not qualify cutover.
use super::super::store_fixture::Fixture;
use super::*;
use crate::direct_chat::preparation::{PrepareRequest, PreparedIntents, SubmitRequest};
use codeswitch_orchestrator::{
    connections::{ConnectionCommand, ConnectionOperation},
    ordinary_history::OrdinarySendDisposition as D,
    Actor,
};
use codeswitch_providers::ProviderKind;

fn begin(
    f: &Fixture,
    pending: &mut pending::PendingPublications,
) -> (ArchiveRuntime, pending::PendingKey, RequestIdentity) {
    let b = &f.chat.backend;
    let backend = Backend {
        service: Arc::clone(&b.service),
        session: Arc::clone(&b.session),
        blobs: Arc::clone(&b.blobs),
        workspace_root: b.workspace_root.clone(),
        _application_lock: b._application_lock.try_clone().unwrap(),
    };
    let mut registry = PreparedIntents::default();
    let prepared = registry
        .prepare_archive(
            backend,
            Arc::clone(&f.chat.lifecycle),
            PrepareRequest {
                project_id: f.identity.project_id.to_string(),
                conversation_id: None,
                prompt: "Actual original bounded update".into(),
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
    let key = pending.retain_send(consumed).unwrap();
    for expected in [
        D::OriginRetained,
        D::WriterHeld,
        D::RunHeld,
        D::FreshRetained,
    ] {
        assert_eq!(pending.advance_send(key).unwrap(), expected);
    }
    let id = pending.send_identity(key).unwrap();
    let mut runtime = ArchiveRuntime::new().unwrap();
    runtime.attach(b, pending, key).unwrap();
    (runtime, key, id)
}
fn count(f: &Fixture) -> (u64, u64) {
    let c = rusqlite::Connection::open(
        f.chat
            .backend
            .workspace_root
            .parent()
            .unwrap()
            .join("projects.db"),
    )
    .unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    c.query_row(
        "SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM events)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}
fn entry<'a>(runtime: &'a ArchiveRuntime, id: &RequestIdentity) -> &'a working_set::WorkingEntry {
    let WorkingLookup::Present(entry) = runtime.working.get(WorkingScope {
        project: id.project_id,
        conversation: id.conversation_id,
    }) else {
        panic!()
    };
    entry
}
fn prepare_child(
    runtime: &ArchiveRuntime,
    pending: &mut pending::PendingPublications,
    key: pending::PendingKey,
    id: &RequestIdentity,
) -> Uuid {
    let entry = entry(runtime, id);
    let binding = update::RecordBinding::from_entry(entry).unwrap();
    let WorkingLookup::Present(header) = entry.header() else {
        panic!()
    };
    let mut header = header.conversation_without_turns().clone();
    header.updated_at += 1;
    let WorkingLookup::Present(turn) = entry.exact(id) else {
        panic!()
    };
    let mut turn = turn.clone();
    turn.phase = Phase::Running;
    let evidence = crate::direct_chat::evidence::turn_status_request(&header, &turn, None).unwrap();
    pending
        .retain_send_update(key, &binding, &header, &turn, Some(evidence))
        .unwrap()
}
#[test]
fn terminal_original_update_commits_exact_records_without_releasing_send_or_active() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| turn.phase = Phase::Completed,
        )
        .unwrap();
    let current = entry(&runtime, &id);
    let WorkingLookup::Present(turn) = current.exact(&id) else {
        panic!()
    };
    assert_eq!(turn.phase, Phase::Completed);
    let WorkingLookup::Present(active) = current.active() else {
        panic!()
    };
    assert_eq!(active.record.identity.as_ref(), Some(&id));
    let WorkingLookup::Present((header, latest)) = current.baselines() else {
        panic!()
    };
    assert_eq!(header.revision, 2);
    assert_eq!(latest.turn.as_ref().unwrap().revision, 2);
    assert_eq!(pending.advance_send(key).unwrap(), D::FreshRetained);
    assert!(pending.send_update_id(key).unwrap().is_none());
    assert!(runtime.working.evict(current.scope()).is_err());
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
fn committed_child_lost_reply_recovers_receipt_without_repeating_evidence_or_new_change() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let child = prepare_child(&runtime, &mut pending, key, &id);
    pending.publish_send_update(&f.chat, key, child).unwrap(); // Caller loses this reply.
    let committed = count(&f);
    assert!(runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |_| panic!("new mutation cannot replace uncertain child")
        )
        .is_err());
    runtime
        .recover(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
        )
        .unwrap();
    assert_eq!(count(&f), committed);
    assert!(pending.publish_send_update(&f.chat, key, child).is_err());
    assert_eq!(pending.advance_send(key).unwrap(), D::FreshRetained);
}
#[test]
fn failed_evidence_keeps_exact_child_and_recovers_before_new_update() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let before = count(&f);
    f.chat
        .fail_evidence_retention
        .store(true, Ordering::Release);
    assert!(runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| turn.phase = Phase::Running
        )
        .is_err());
    let child = pending.send_update_id(key).unwrap().unwrap();
    assert_eq!(count(&f), before);
    f.chat
        .fail_evidence_retention
        .store(false, Ordering::Release);
    runtime
        .recover(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
        )
        .unwrap();
    let after = count(&f);
    assert!(pending.publish_send_update(&f.chat, key, child).is_err());
    assert_eq!(count(&f), after);
}
#[test]
fn disconnect_and_closing_allow_original_bookkeeping_but_never_reenable_send() {
    let f = Fixture::with_provider_current();
    // Enroll through the actual saved-connection command before preparation;
    // disconnect must revoke the same retained observation, not an absent row.
    let observation = codeswitch_providers::ConnectionObservation {
        provider: ProviderKind::Codex,
        installed: true,
        version: Some("0.153.4".into()),
        authentication: codeswitch_providers::AuthenticationState::Authenticated,
        auth_mode: codeswitch_providers::ConnectionAuthMode::Subscription,
        account_fingerprint: Some("a".repeat(64)),
        account_label: None,
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: codeswitch_providers::BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Local saved-connection fixture; no provider launch".into(),
    };
    f.chat
        .backend
        .service
        .update_connection(
            &ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: f.chat.backend.service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Connect {
                    provider: ProviderKind::Codex,
                    expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                    expected_runtime_version: observation.version.clone().unwrap(),
                },
            },
            Some(&observation),
        )
        .unwrap();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    f.chat
        .backend
        .service
        .update_connection(
            &ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: f.chat.backend.service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Disconnect {
                    provider: ProviderKind::Codex,
                },
            },
            None,
        )
        .unwrap();
    f.chat.lifecycle.closing.store(true, Ordering::Release);
    assert!(pending.advance_send(key).is_err());
    runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| {
                turn.phase = Phase::Failed;
                turn.error = Some("Original response stopped during shutdown".into());
            },
        )
        .unwrap();
    assert!(pending.advance_send(key).is_err());
    assert_eq!(pending.send_identity(key).unwrap(), id);
}
#[test]
fn revoked_core_or_lifecycle_refuses_original_update_before_closure_or_effect() {
    for lifecycle in [false, true] {
        let f = Fixture::with_provider_current();
        let mut pending = f.chat.pending_publications.lock().unwrap();
        let (mut runtime, key, id) = begin(&f, &mut pending);
        if lifecycle {
            f.revoke_lifecycle();
        } else {
            f.chat.backend.service.begin_execution_lifecycle().unwrap();
        }
        let before = count(&f);
        assert!(runtime
            .update(
                &f.chat,
                &mut pending,
                &id.conversation_id.to_string(),
                &id.turn_id.to_string(),
                None,
                |_| panic!("revoked owner")
            )
            .is_err());
        assert_eq!(count(&f), before);
        assert!(pending.send_update_id(key).unwrap().is_none());
    }
}
#[test]
fn missing_committed_body_retains_child_and_never_replaces_original_cache_or_owner() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let child = prepare_child(&runtime, &mut pending, key, &id);
    pending.publish_send_update(&f.chat, key, child).unwrap();
    let b = &f.chat.backend;
    let loaded = working_set::load::load(
        &b.service,
        &b.session,
        &b.blobs,
        WorkingScope {
            project: id.project_id,
            conversation: id.conversation_id,
        },
    )
    .unwrap();
    let WorkingLookup::Present((_, latest)) = loaded.entry.baselines() else {
        panic!()
    };
    let path = b
        .workspace_root
        .parent()
        .unwrap()
        .join("blobs")
        .join(format!(
            "{}.blob",
            latest.turn.as_ref().unwrap().record.body.hash
        ));
    std::fs::remove_file(path).unwrap();
    let before = count(&f);
    assert!(runtime
        .recover(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string()
        )
        .is_err());
    assert_eq!(count(&f), before);
    assert_eq!(pending.send_update_id(key).unwrap(), Some(child));
    assert_eq!(pending.send_identity(key).unwrap(), id);
    let WorkingLookup::Present(turn) = entry(&runtime, &id).exact(&id) else {
        panic!()
    };
    assert_eq!(turn.phase, Phase::Queued);
}
#[test]
fn changed_authenticated_baseline_rejects_stale_cache_without_preparing_a_child() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let current = entry(&runtime, &id);
    let WorkingLookup::Present(header) = current.header() else {
        panic!()
    };
    let mut header = header.conversation_without_turns().clone();
    header.title = "Independent original bookkeeping".into();
    header.updated_at += 1;
    let b = &f.chat.backend;
    let other = update::prepare(
        &b.service,
        &b.session,
        &b.blobs,
        &header,
        id.request_id,
        mutation::TurnUpdate::PreserveOriginal,
    )
    .unwrap();
    b.service
        .publish_ordinary_history_update(&b.session, &b.blobs, &other)
        .unwrap();
    let before = count(&f);
    assert!(runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| turn.phase = Phase::Running
        )
        .is_err());
    assert!(pending.send_update_id(key).unwrap().is_none());
    assert_eq!(count(&f), before);
}
#[test]
fn restarted_pending_ledger_cannot_adopt_attached_original_or_its_child() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    prepare_child(&runtime, &mut pending, key, &id);
    let mut restarted = pending::PendingPublications::new(&f.chat.backend).unwrap();
    let before = count(&f);
    assert!(runtime
        .recover(
            &f.chat,
            &mut restarted,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string()
        )
        .is_err());
    assert_eq!(count(&f), before);
    assert!(pending.send_update_id(key).unwrap().is_some());
    assert_eq!(pending.send_identity(key).unwrap(), id);
}
#[test]
fn actual_chat_update_route_requires_live_attachment_and_leaves_legacy_journal_untouched() {
    let f = Fixture::with_provider_current();
    let (runtime, key, id) = {
        let mut pending = f.chat.pending_publications.lock().unwrap();
        begin(&f, &mut pending)
    };
    let before = count(&f);
    assert!(f
        .chat
        .update(
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            |_| panic!("no attachment")
        )
        .is_err());
    assert_eq!(count(&f), before);
    drop(runtime);
    f.chat.attach_archive_send(key).unwrap();
    f.chat
        .update(
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            |turn| turn.phase = Phase::Running,
        )
        .unwrap();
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
fn oversized_child_refuses_before_evidence_or_publication_and_keeps_original_slot() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let before = count(&f);
    assert!(runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| {
                turn.phase = Phase::Failed;
                turn.error = Some("x".repeat(8 * 1024 * 1024));
            }
        )
        .is_err());
    assert_eq!(count(&f), before);
    assert!(pending.send_update_id(key).unwrap().is_none());
    assert_eq!(pending.send_identity(key).unwrap(), id);
}

#[test]
fn atomic_cache_capacity_failure_retains_committed_child_and_prior_pinned_entry() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    let scope = WorkingScope {
        project: id.project_id,
        conversation: id.conversation_id,
    };
    let b = &f.chat.backend;
    let loaded = working_set::load::load(&b.service, &b.session, &b.blobs, scope).unwrap();
    // Only the cache budget changes. Native original and pending custody remain
    // actual and unchanged; the test cannot mint a writer or release an owner.
    let capacity = loaded.entry.canonical_bytes();
    let mut limited = BoundedWorkingSet::new(1, capacity).unwrap();
    limited.insert(loaded.entry).unwrap();
    let WorkingLookup::Present(pin) = limited.pin(scope) else {
        panic!()
    };
    runtime.attached.get_mut(&scope).unwrap()._pin = pin;
    runtime.working = limited;
    assert!(runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| {
                turn.error =
                    Some("Recorded detail that requires more canonical cache bytes.".repeat(128));
            }
        )
        .is_err());
    let child = pending.send_update_id(key).unwrap().unwrap();
    let committed = count(&f);
    assert!(runtime
        .recover(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string()
        )
        .is_err());
    assert_eq!(count(&f), committed);
    assert_eq!(pending.send_update_id(key).unwrap(), Some(child));
    let WorkingLookup::Present(turn) = entry(&runtime, &id).exact(&id) else {
        panic!()
    };
    assert!(turn.error.is_none());
    assert!(runtime.working.evict(scope).is_err());
    assert_eq!(pending.send_identity(key).unwrap(), id);
}

#[test]
fn retained_send_provenance_precedes_inner_metadata_without_legacy_reconstruction() {
    let f = Fixture::with_provider_current();
    let mut pending = f.chat.pending_publications.lock().unwrap();
    let (mut runtime, key, id) = begin(&f, &mut pending);
    runtime
        .update(
            &f.chat,
            &mut pending,
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            None,
            |turn| turn.phase = Phase::Running,
        )
        .unwrap();
    let original = pending.send_evidence_identity(key).unwrap().unwrap();
    let mut stale = original.clone();
    stale.originating_request_id = Uuid::new_v4();
    f.chat
        .inner
        .lock()
        .unwrap()
        .evidence_identities
        .insert(id.turn_id.to_string(), stale);
    *f.chat.archive_runtime.lock().unwrap() = Some(runtime);
    drop(pending);
    f.chat
        .update_archive(
            &id.conversation_id.to_string(),
            &id.turn_id.to_string(),
            |turn| turn.phase = Phase::Stopping,
        )
        .unwrap();
    let retained = f
        .chat
        .pending_publications
        .lock()
        .unwrap()
        .send_evidence_identity(key)
        .unwrap()
        .unwrap();
    assert_eq!(retained.originating_request_id, id.request_id);
    assert_eq!(retained.turn_id, id.turn_id);
    assert_eq!(retained.run_id, original.run_id);
    assert!(f
        .chat
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
}
