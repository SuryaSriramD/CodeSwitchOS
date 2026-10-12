//! Pure DTO codec over authenticated fixture bytes. The altered running view is
//! synthetic; these tests do not create native input, a grant, or a live owner.
use super::*;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryUpdateSource;
use serde_json::json;
use std::path::Path;
fn source() -> (
    super::super::store_fixture::Fixture,
    OrdinaryHistoryUpdateSource,
) {
    let f = super::super::store_fixture::Fixture::new();
    let mut source = None;
    let result = f.chat.backend.service.prepare_ordinary_history_update(
        &f.chat.backend.session,
        &f.chat.backend.blobs,
        f.identity.project_id,
        f.identity.request_id,
        |s| {
            source = Some(OrdinaryHistoryUpdateSource {
                original: s.original.clone(),
                conversation: s.conversation.clone(),
                latest: s.latest.clone(),
                active: s.active.clone(),
            });
            Err(codeswitch_orchestrator::Error::InvalidInput(
                "read-only fixture capture".into(),
            ))
        },
    );
    assert!(result.is_err());
    let mut source = source.unwrap();
    let turn = source.latest.turn.as_mut().unwrap();
    let mut value: Value = serde_json::from_slice(&turn.body).unwrap();
    value["phase"] = json!("running");
    value["events"] = json!([]);
    value["messageEvents"] = json!({});
    turn.body = bytes(&value).unwrap();
    turn.record.body = reference(&turn.body);
    turn.record.closed = false;
    source.conversation.record.closed_through_ordinal = 0;
    source.conversation.record.catalog.phase = Some(ArchivePhase::Running);
    source.active.record.identity = Some(source.original.identity.clone());
    (f, source)
}
fn input<'a>(
    source: &'a OrdinaryHistoryUpdateSource,
    frame: &'a Value,
    raw: &'a [u8],
    root: &'a Path,
    session: &'a str,
) -> OrdinaryOutputCodecInput<'a> {
    OrdinaryOutputCodecInput {
        source,
        frame_bytes: raw,
        frame,
        frame_ordinal: 2,
        effect_ordinal: 1,
        source_id: Uuid::new_v4(),
        event_id: Uuid::new_v4(),
        run: Uuid::new_v4(),
        native_session: session,
        working_copy_root: root,
        observed_at: 100,
    }
}
#[test]
fn fixed_codec_reproduces_exact_frame_mutation_evidence_and_bookkeeping() {
    let (_f, source) = source();
    let decoded = decode_conversation(&source.conversation).unwrap();
    let header = decoded.decoded().conversation_without_turns();
    let root = header.working_copy_root.as_deref().unwrap();
    let session = header.native_session.as_ref().unwrap().id.as_str();
    let frame = json!({"method":"item/completed","params":{"threadId":session,"turnId":"fixture-native-turn","item":{"id":"original-message","type":"agentMessage","text":"Exact original answer"}}});
    let raw = serde_json::to_vec(&frame).unwrap();
    let input = input(&source, &frame, &raw, root, session);
    let a = encode(&input).unwrap();
    let b = encode(&input).unwrap();
    assert_eq!(a.content.conversation_body, b.content.conversation_body);
    assert_eq!(a.content.turn_body, b.content.turn_body);
    assert_eq!(
        serde_json::to_value(&a.evidence).unwrap(),
        serde_json::to_value(&b.evidence).unwrap()
    );
    let turn: Value = serde_json::from_slice(a.content.turn_body.as_ref().unwrap()).unwrap();
    assert_eq!(turn["events"][0]["text"], "Exact original answer");
    assert_eq!(turn["prompt"], "Ask a question");
    assert_eq!(a.evidence.command_id, input.source_id);
    assert_eq!(a.evidence.observations[0].event_id, input.event_id);
    assert!(
        matches!(a.bookkeeping,codeswitch_orchestrator::ordinary_history::OrdinarySendBookkeeping::Activity(value) if value.text=="Exact original answer")
    );
    // A different complete effect produces different immutable content; callers
    // cannot supply these crossed candidate bytes to the installed producer.
    let mut crossed = frame.clone();
    crossed["params"]["item"]["text"] = json!("Unrelated answer");
    let crossed_raw = serde_json::to_vec(&crossed).unwrap();
    let crossed_input = OrdinaryOutputCodecInput {
        frame: &crossed,
        frame_bytes: &crossed_raw,
        ..input
    };
    let c = encode(&crossed_input).unwrap();
    assert_ne!(a.content.turn_body, c.content.turn_body);
}
#[test]
fn crossed_raw_source_copy_and_unhandled_child_refuse_before_native_preparation() {
    let (_f, source) = source();
    let decoded = decode_conversation(&source.conversation).unwrap();
    let header = decoded.decoded().conversation_without_turns();
    let root = header.working_copy_root.as_deref().unwrap();
    let session = header.native_session.as_ref().unwrap().id.as_str();
    let frame = json!({"method":"item/completed","params":{"threadId":session,"turnId":"fixture-native-turn","item":{"id":"message","type":"agentMessage","text":"Exact answer"}}});
    let raw = serde_json::to_vec(&frame).unwrap();
    let mut input = input(&source, &frame, &raw, root, session);
    let crossed = json!({"method":"different-frame"});
    input.frame = &crossed;
    assert!(encode(&input).is_err());
    input.frame = &frame;
    input.working_copy_root = Path::new("/unrelated-copy");
    assert!(encode(&input).is_err());
    input.working_copy_root = root;
    input.native_session = "unrelated-session";
    assert!(encode(&input).is_err());
    input.native_session = session;
    input.effect_ordinal = 2;
    assert!(encode(&input).is_err());
    input.effect_ordinal = 1;
    let mut wrong = OrdinaryHistoryUpdateSource {
        original: source.original.clone(),
        conversation: source.conversation.clone(),
        latest: source.latest.clone(),
        active: source.active.clone(),
    };
    wrong.original.identity.turn_id = Uuid::new_v4();
    input.source = &wrong;
    assert!(encode(&input).is_err());
}
