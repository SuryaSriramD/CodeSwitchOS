//! Pure actual DTO/evidence parity. These fixtures do not mint an accepting
//! run, call a provider, or qualify the native archived callback producer.
use super::*;
use codeswitch_orchestrator::chat_evidence::{ChatEvidenceData, RawChatEvidenceInput};
use serde_json::json;
fn source() -> (Conversation, Turn, Uuid) {
    let header = serde_json::from_value(json!({"id":Uuid::new_v4(),"projectId":Uuid::new_v4(),"title":"Original","updatedAt":7,"provider":"codex","turns":[]})).unwrap();
    let turn = serde_json::from_value(json!({"id":Uuid::new_v4(),"commandId":Uuid::new_v4(),"prompt":"Original prompt","phase":"running","events":[],"usage":null,"error":null})).unwrap();
    (header, turn, Uuid::new_v4())
}
fn prepare_one(
    header: &mut Conversation,
    turn: &mut Turn,
    run: Uuid,
    effect: Effect,
) -> PreparedEffect {
    prepare(header, turn, None, run, Uuid::new_v4(), effect).unwrap()
}
#[test]
fn raw_protocol_identity_is_preserved_without_admission_or_runtime_claim() {
    let (mut h, mut t, run) = source();
    let raw = json!({"method":"item/completed","value":"exact source"});
    let value = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::ProtocolObservation {
            source_event_id: Some("original-frame".into()),
            value: raw.clone(),
        },
    );
    let e = value.evidence.unwrap();
    assert_eq!(e.identity.run_id, Some(run));
    assert_eq!(
        e.identity.originating_request_id,
        uuid(&t.command_id).unwrap()
    );
    assert!(
        e.identity.admission_id.is_none()
            && e.identity.account_binding.is_none()
            && e.identity.runtime_fingerprint.is_none()
    );
    assert_eq!(
        e.observations[0].source_event_id.as_deref(),
        Some("original-frame")
    );
    assert!(
        matches!(&e.observations[0].raw,RawChatEvidenceInput::Captured{value,pre_redacted:false} if *value==raw)
    );
    assert!(matches!(value.bookkeeping, OrdinarySendBookkeeping::None));
    assert!(t.events.is_empty());
}
#[test]
fn oversized_raw_frame_keeps_explicit_omission_and_normalized_identity() {
    let (mut h, mut t, run) = source();
    let value = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::ProtocolObservation {
            source_event_id: Some("large-frame".into()),
            value: json!({"method":"large","body":"x".repeat(256*1024)}),
        },
    );
    let e = value.evidence.unwrap();
    assert!(matches!(
        &e.observations[0].raw,
        RawChatEvidenceInput::Omitted { .. }
    ));
    assert_eq!(
        e.observations[0].source_event_id.as_deref(),
        Some("large-frame")
    );
}
#[test]
fn fragmented_message_updates_one_original_event_and_only_complete_frame_gets_evidence() {
    let (mut h, mut t, run) = source();
    let first = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::StreamMessage {
            id: "item".into(),
            text: "part".into(),
            complete: false,
        },
    );
    assert!(first.evidence.is_none());
    assert!(matches!(first.bookkeeping, OrdinarySendBookkeeping::None));
    let sequence = t.events[0].sequence;
    let last = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::StreamMessage {
            id: "item".into(),
            text: "complete".into(),
            complete: true,
        },
    );
    assert_eq!(t.events.len(), 1);
    assert_eq!(t.events[0].sequence, sequence);
    assert_eq!(t.events[0].text, "complete");
    let e = last.evidence.unwrap();
    assert!(
        matches!(&e.observations[0].data,ChatEvidenceData::AssistantMessage{text,complete:true} if text=="complete")
    );
    assert!(matches!(
        last.bookkeeping,
        OrdinarySendBookkeeping::Activity(ActivityUpdate {
            kind: ActivityKind::Intention,
            ..
        })
    ));
}
#[test]
fn negative_or_missing_command_exit_never_becomes_observed_check_result() {
    for (code, is_check) in [(Some(-1), false), (None, false), (Some(0), true)] {
        let (mut h, mut t, run) = source();
        let result = prepare_one(
            &mut h,
            &mut t,
            run,
            Effect::CommandCompleted {
                command: "cargo test".into(),
                output: "output".into(),
                exit_code: code,
            },
        );
        let OrdinarySendBookkeeping::Activity(activity) = result.bookkeeping else {
            panic!()
        };
        assert_eq!(activity.kind == ActivityKind::CheckResult, is_check);
        assert_eq!(t.events[0].text.contains("unconfirmed"), !is_check);
        if is_check {
            assert!(t.events[0]
                .text
                .starts_with("Provider reported command exit: 0"));
        }
        assert!(
            matches!(&result.evidence.unwrap().observations[0].data, ChatEvidenceData::ProviderCommandResult{exit_code,..} if *exit_code == code.map(|value| value as i32))
        );
    }
}
#[test]
fn settings_and_session_update_header_without_changing_immutable_input_or_claiming_actual_runtime()
{
    let (mut h, mut t, run) = source();
    let original = t.prompt.clone();
    let requested = t.requested_settings.clone();
    let settings = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::Settings {
            model: Some("observed".into()),
            effort: None,
        },
    );
    assert_eq!(t.effective_model.as_deref(), Some("observed"));
    let inherited = settings.evidence.unwrap().identity;
    let session:NativeSession=serde_json::from_value(json!({"id":"source-session","provider":"codex","runtimeVersion":"adapter-pin","rootPath":"/historical/never-opened","rootDevice":1,"rootInode":2,"account":"observed-account"})).unwrap();
    let prepared = prepare(
        &mut h,
        &mut t,
        Some(&inherited),
        run,
        Uuid::new_v4(),
        Effect::Session(session),
    )
    .unwrap();
    assert_eq!(h.native_session.as_ref().unwrap().id, "source-session");
    let evidence = prepared.evidence.unwrap();
    assert_eq!(
        evidence.identity.native_session_id.as_deref(),
        Some("source-session")
    );
    assert!(
        evidence.identity.runtime_version.is_none() && evidence.identity.account_binding.is_none()
    );
    assert_eq!(t.prompt, original);
    assert_eq!(
        serde_json::to_value(&t.requested_settings).unwrap(),
        serde_json::to_value(requested).unwrap()
    );
}
#[test]
fn inherited_foreign_run_refuses_before_body_mutation() {
    let (mut h, mut t, run) = source();
    let first = prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::Usage(DemoUsage {
            input_tokens: 1,
            output_tokens: 2,
            cached_input_tokens: 0,
        }),
    );
    let identity = first.evidence.unwrap().identity;
    let before = serde_json::to_value(&t).unwrap();
    assert!(prepare(
        &mut h,
        &mut t,
        Some(&identity),
        Uuid::new_v4(),
        Uuid::new_v4(),
        Effect::Event(DemoEventKind::Message, "foreign".into())
    )
    .is_err());
    assert_eq!(serde_json::to_value(&t).unwrap(), before);
}
#[test]
fn request_written_only_advances_original_writing_state_and_resolve_stays_observation() {
    let (mut h, mut t, run) = source();
    let request:PendingRequest=serde_json::from_value(json!({"id":"permission","kind":"command","text":"native","questions":[],"state":"awaiting","response":null,"commandId":null})).unwrap();
    prepare_one(&mut h, &mut t, run, Effect::Request(request));
    prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::RequestWritten("permission".into()),
    );
    assert_eq!(t.requests[0].state, RequestState::Awaiting);
    t.requests[0].state = RequestState::Writing;
    prepare_one(
        &mut h,
        &mut t,
        run,
        Effect::RequestWritten("permission".into()),
    );
    assert_eq!(t.requests[0].state, RequestState::Written);
    prepare_one(&mut h, &mut t, run, Effect::Resolved("permission".into()));
    assert_eq!(t.requests[0].state, RequestState::Resolved);
    assert!(matches!(t.phase, Phase::Running));
}
#[test]
fn delivered_and_context_observations_keep_exact_native_manifest_and_acknowledgement() {
    let (mut h, mut t, run) = source();
    let original = Uuid::new_v4();
    let value = prepare(
        &mut h,
        &mut t,
        None,
        run,
        original,
        Effect::Delivered(false),
    )
    .unwrap();
    assert!(
        matches!(value.bookkeeping,OrdinarySendBookkeeping::Delivery{manifest,acknowledged:false} if manifest==original)
    );
    let later = Uuid::new_v4();
    let value = prepare(
        &mut h,
        &mut t,
        None,
        run,
        original,
        Effect::ContextDelivery {
            manifest_id: later,
            acknowledged: true,
        },
    )
    .unwrap();
    assert!(
        matches!(value.bookkeeping,OrdinarySendBookkeeping::Delivery{manifest,acknowledged:true} if manifest==later)
    );
}

#[test]
fn actual_activated_callback_refuses_uncaptured_run_without_rebuilding_matching_legacy_history() {
    use super::super::store_fixture::Fixture;
    use codeswitch_orchestrator::project_activity::ProjectRunInput;
    let f = Fixture::new();
    let b = &f.chat.backend;
    let scope = working_set::WorkingScope {
        project: f.identity.project_id,
        conversation: f.identity.conversation_id,
    };
    let loaded = working_set::load::load(&b.service, &b.session, &b.blobs, scope).unwrap();
    let working_set::WorkingLookup::Present(header) = loaded.entry.header() else {
        panic!()
    };
    let working_set::WorkingLookup::Present(turn) = loaded.entry.exact(&f.identity) else {
        panic!()
    };
    let mut cached = header.conversation_without_turns().clone();
    cached.turns.push(turn.clone());
    // A matching full legacy cache is deliberately present as a tempting but
    // unauthorized fallback. Its history is not a captured native Send owner.
    f.chat
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .push(cached);
    let before = serde_json::to_value(&f.chat.inner.lock().unwrap().journal).unwrap();
    let copy = b
        .service
        .resolve_working_copy(&b.session, f.identity.project_id, "original")
        .unwrap();
    let writer = b
        .service
        .reserve_working_copy_writer(&b.session, &copy.binding, f.identity.turn_id)
        .unwrap();
    let run = b
        .service
        .register_project_run(
            &b.session,
            &writer,
            ProjectRunInput {
                conversation_id: f.identity.conversation_id.to_string(),
                task_id: None,
                parent_run_id: None,
                provider: codeswitch_orchestrator::Provider::Codex,
                objective: "Uncaptured original callback fixture".into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    // This genuine queued run is never started or exposed as an accepting
    // runtime. Neither matching IDs nor its real handle may adopt archived Send.
    let error = f
        .chat
        .record_effect(
            &f.identity.conversation_id.to_string(),
            &f.identity.turn_id.to_string(),
            &run,
            Uuid::new_v4(),
            Effect::Event(DemoEventKind::Message, "Must not record".into()),
        )
        .unwrap_err();
    assert!(error.contains("No original live archived callback owner"));
    let inner = f.chat.inner.lock().unwrap();
    assert_eq!(serde_json::to_value(&inner.journal).unwrap(), before);
    assert!(inner.evidence_identities.is_empty());
    assert!(f.chat.archive_runtime.lock().unwrap().is_none());
    assert_eq!(
        b.service
            .inspect_project_run(&b.session, &run)
            .unwrap()
            .phase,
        codeswitch_orchestrator::project_activity::RunPhase::Queued
    );
}

#[test]
fn retained_output_reducer_cannot_mint_delivery_or_request_actions() {
    let (mut header, mut turn, run) = source();
    for effect in [
        Effect::Delivered(true),
        Effect::ContextDelivery {
            manifest_id: Uuid::new_v4(),
            acknowledged: true,
        },
        Effect::Resolved("request".into()),
        Effect::RequestWritten("request".into()),
    ] {
        assert!(prepare_output(&mut header, &mut turn, None, run, effect).is_err());
    }
    assert!(turn.events.is_empty());
    let effect = prepare_output(
        &mut header,
        &mut turn,
        None,
        run,
        Effect::StreamMessage {
            id: "item".into(),
            text: "provider text".into(),
            complete: true,
        },
    )
    .unwrap();
    assert!(matches!(
        effect.evidence.unwrap().observations[0].data,
        ChatEvidenceData::AssistantMessage { complete: true, .. }
    ));
}
