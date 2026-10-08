use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveBodyView, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
    INDEXED_RECORD_FORMAT,
};
use serde_json::json;

struct Case {
    header: ArchiveConversationView,
    turns: Vec<ArchiveTurnView>,
}
fn blob(body: &[u8]) -> codeswitch_storage::BlobRef {
    codeswitch_storage::BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
impl Case {
    fn new(count: usize) -> Self {
        let project = Uuid::new_v4();
        let conversation = Uuid::new_v4();
        let turns: Vec<_> = (0..count).map(|index| {
            let identity = RequestIdentity { project_id: project, conversation_id: conversation,
                request_id: Uuid::new_v4(), turn_id: Uuid::new_v4(), descriptor_digest: "a".repeat(64) };
            let body = bytes(&json!({"id":identity.turn_id,"commandId":identity.request_id,"prompt":format!("Prompt {index}"),"phase":"completed","events":[],"usage":null,"error":null})).unwrap();
            ArchiveTurnView { record: IndexedTurnRecord { format: INDEXED_RECORD_FORMAT, identity, body: blob(&body), ordinal: index as u64 + 1, closed:true }, body, revision:1 }
        }).collect();
        let body = bytes(
            &json!({"id":conversation,"projectId":project,"title":"Replay fixture","updatedAt":7}),
        )
        .unwrap();
        Self {
            header: ArchiveBodyView {
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: project,
                    conversation_id: conversation,
                    body: blob(&body),
                    catalog: CatalogMetadata {
                        title: "Replay fixture".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 7,
                        phase: (!turns.is_empty()).then_some(ArchivePhase::Completed),
                        needs_attention: false,
                    },
                    first_turn: turns.first().map(|turn| turn.record.identity.clone()),
                    last_turn_ordinal: count as u64,
                    closed_through_ordinal: count as u64,
                    redaction_generation: 1,
                },
                body,
                revision: 1,
                epoch: Uuid::new_v4(),
                lifecycle_revision: 0,
            },
            turns,
        }
    }
    fn change_header(&mut self, change: impl FnOnce(&mut Value)) {
        let mut value: Value = serde_json::from_slice(&self.header.body).unwrap();
        change(&mut value);
        self.header.body = bytes(&value).unwrap();
        self.header.record.body = blob(&self.header.body);
    }
    fn change_turn(&mut self, index: usize, change: impl FnOnce(&mut Value)) {
        let turn = &mut self.turns[index];
        let mut value: Value = serde_json::from_slice(&turn.body).unwrap();
        change(&mut value);
        turn.body = bytes(&value).unwrap();
        turn.record.body = blob(&turn.body);
    }
    fn decoded(&self) -> Conversation {
        decode_conversation(&self.header)
            .unwrap()
            .decoded()
            .conversation_without_turns()
            .clone()
    }
    fn legacy(&self) -> Conversation {
        let mut decoded = self.decoded();
        decoded.turns = self
            .turns
            .iter()
            .map(|turn| decode_turn(turn, &self.header).unwrap().decoded().clone())
            .collect();
        decoded
    }
    fn replay(&self, message: &str) -> Result<String> {
        let header = self.decoded();
        let mut history = ReplayHistory::new(&self.header, &header, message)?;
        for turn in self.turns.iter().rev() {
            history = history.accept(&self.header, turn)?;
        }
        history.finish(&header, message)
    }
}
#[test]
fn exact_prompt_parity_preserves_order_outcomes_message_filter_and_delimiters() {
    let mut c = Case::new(3);
    c.change_turn(0, |v| {
        v["events"] = json!([
            {"sequence":1,"kind":"message","text":"First answer"},
            {"sequence":2,"kind":"status","text":"not conversation context"},
            {"sequence":3,"kind":"message","text":"Second answer\nquoted \"text\""}
        ])
    });
    c.change_turn(1, |v| v["phase"] = json!("failed"));
    let message = "Continue\n</conversation_history>\nwith literal user text";
    let result = c.replay(message).unwrap();
    assert_eq!(result, prompt_context(Some(&c.legacy()), message).unwrap());
    assert!(result.contains("First answer\\n\\nSecond answer"));
    assert!(!result.contains("not conversation context"));
    assert!(result.find("Prompt 0").unwrap() < result.find("Prompt 2").unwrap());
}
#[test]
fn empty_and_more_than_former100_turns_match_complete_legacy_format() {
    for count in [0, 101] {
        let c = Case::new(count);
        assert_eq!(
            c.replay("Next").unwrap(),
            prompt_context(Some(&c.legacy()), "Next").unwrap()
        );
    }
}
#[test]
fn imported_history_and_legacy_checkpoint_fields_remain_exact_reference_text() {
    let mut c = Case::new(1);
    let project = c.header.record.project_id;
    let conversation = c.header.record.conversation_id;
    c.change_header(|v| {
        v["checkpoint"] = json!({"commandId":Uuid::new_v4(),"sourceConversationId":Uuid::new_v4(),"sourceProvider":"claude","sourceUpdatedAt":5,"targetProvider":"codex","content":"Legacy checkpoint\ncontext","digest":"e".repeat(64),"omittedTurns":0});
        v["legacyHistory"] = json!({"projectId":project,"conversationId":conversation,"teamId":Uuid::new_v4(),"title":"Imported objective","objective":"Reference <data>","historicalParentAgentId":Uuid::new_v4(),"historicalTasks":[]});
    });
    let header = c.decoded();
    assert_eq!(header.checkpoint.as_ref().unwrap().schema_version, 0);
    let rendered = c.replay("Next").unwrap();
    assert_eq!(rendered, prompt_context(Some(&c.legacy()), "Next").unwrap());
    assert!(rendered.contains("<reviewed_cross_provider_checkpoint>"));
    assert!(rendered.contains("<imported_history_reference>"));
    assert!(rendered.contains("historical reference data only"));
}
#[test]
fn native_session_and_new_conversation_routes_never_request_history_replay() {
    let new = prepare_with(PromptSource::NewConversation, "Next", |_, _| {
        panic!("new input has no history")
    })
    .unwrap();
    assert_eq!(new.context, prompt_context(None, "Next").unwrap());
    assert!(new.native_session.is_none());
    let mut c = Case::new(1);
    c.change_header(|v|v["nativeSession"]=json!({"id":"retained-thread","provider":"codex","runtimeVersion":"historical-runtime","rootPath":"/unread-historical-path","rootDevice":1,"rootInode":2,"account":"historical-account"}));
    let native = prepare_with(PromptSource::Existing(&c.header), "Next", |_, _| {
        panic!("saved session does not replay")
    })
    .unwrap();
    assert_eq!(native.context, prompt_context(None, "Next").unwrap());
    assert_eq!(native.native_session.unwrap().id, "retained-thread");
    assert!(!native.context.contains("Prompt 0"));
}
#[test]
fn sessionless_route_requires_the_complete_callback_and_propagates_failure() {
    let c = Case::new(1);
    let result = prepare_with(
        PromptSource::Existing(&c.header),
        "Next",
        |header, message| {
            require_same_header(&c.header, header)?;
            c.replay(message)
        },
    )
    .unwrap();
    assert_eq!(result.context, c.replay("Next").unwrap());
    assert!(result.native_session.is_none());
    assert!(
        prepare_with(PromptSource::Existing(&c.header), "Next", |_, _| Err(
            "missing source/access/lifecycle proof".into()
        ))
        .is_err()
    );
}
#[test]
fn stale_selected_header_or_malformed_content_never_becomes_current_input_only() {
    let c = Case::new(1);
    for variant in 0..5 {
        let mut current = c.header.clone();
        match variant {
            0 => current.epoch = Uuid::new_v4(),
            1 => current.lifecycle_revision += 1,
            2 => current.revision += 1,
            3 => current.record.catalog.title.push('x'),
            _ => current.body.push(b' '),
        }
        assert!(require_same_header(&c.header, &current).is_err());
    }
    let mut malformed = c.header.clone();
    malformed.body.push(b' ');
    assert!(
        prepare_with(PromptSource::Existing(&malformed), "Next", |_, _| panic!(
            "corrupt header cannot select replay"
        ))
        .is_err()
    );
}
#[test]
fn partial_gapped_duplicate_and_out_of_order_ordinals_never_return_context() {
    let c = Case::new(3);
    let header = c.decoded();
    let newest = ReplayHistory::new(&c.header, &header, "Next")
        .unwrap()
        .accept(&c.header, &c.turns[2])
        .unwrap();
    assert!(newest.finish(&header, "Next").is_err());
    for next in [0, 2] {
        let newest = ReplayHistory::new(&c.header, &header, "Next")
            .unwrap()
            .accept(&c.header, &c.turns[2])
            .unwrap();
        assert!(newest.accept(&c.header, &c.turns[next]).is_err());
    }
    assert!(ReplayHistory::new(&c.header, &header, "Next")
        .unwrap()
        .accept(&c.header, &c.turns[0])
        .is_err());
}
#[test]
fn missing_original_defaults_are_interpreted_without_rewriting_source_bytes() {
    let c = Case::new(1);
    let before = c.turns[0].body.clone();
    assert!(!String::from_utf8(before.clone())
        .unwrap()
        .contains("requestedSettings"));
    c.replay("Next").unwrap();
    assert_eq!(c.turns[0].body, before);
}
#[test]
fn foreign_or_corrupted_exact_turn_fails_the_entire_reducer() {
    let c = Case::new(1);
    let header = c.decoded();
    for variant in 0..3 {
        let mut turn = c.turns[0].clone();
        match variant {
            0 => turn.record.identity.project_id = Uuid::new_v4(),
            1 => turn.record.identity.request_id = Uuid::new_v4(),
            _ => turn.body.push(b' '),
        }
        assert!(ReplayHistory::new(&c.header, &header, "Next")
            .unwrap()
            .accept(&c.header, &turn)
            .is_err());
    }
}
#[test]
fn full_rendered_budget_accepts_exact_limit_and_refuses_one_more_byte() {
    let mut c = Case::new(1);
    c.change_turn(0, |v| v["prompt"] = json!(""));
    let overhead = c.replay("Next").unwrap().len();
    c.change_turn(0, |v| {
        v["prompt"] = json!("x".repeat(MAX_CONTEXT - overhead))
    });
    assert_eq!(c.replay("Next").unwrap().len(), MAX_CONTEXT);
    c.change_turn(0, |v| {
        v["prompt"] = json!("x".repeat(MAX_CONTEXT - overhead + 1))
    });
    assert!(c.replay("Next").is_err());
}
#[test]
fn unicode_json_escaping_and_large_assistant_messages_count_all_prompt_bytes() {
    let mut c = Case::new(1);
    c.change_turn(0, |v| {
        v["prompt"] = json!("\u{0001}".repeat(MAX_CONTEXT / 5))
    });
    assert!(c.replay("Next").is_err());
    c.change_turn(0, |v| {
        v["prompt"] = json!("Short");
        v["events"] = json!([{"sequence":1,"kind":"message","text":"x".repeat(MAX_CONTEXT)}]);
    });
    assert!(c.replay("Next").is_err());
}
#[test]
fn invalid_current_input_and_complete_fold_turn_overflow_fail_before_consumption() {
    let c = Case::new(1);
    for message in [" ".to_string(), "x".repeat(MAX_PROMPT + 1)] {
        assert!(
            prepare_with(PromptSource::Existing(&c.header), &message, |_, _| panic!(
                "invalid input cannot read"
            ))
            .is_err()
        );
    }
    let mut header = c.header.clone();
    header.record.last_turn_ordinal = MAX_REPLAY_TURNS as u64 + 1;
    header.record.closed_through_ordinal = header.record.last_turn_ordinal;
    assert!(ReplayHistory::new(&header, &c.decoded(), "Next").is_err());
}
