use super::*;
use crate::direct_chat::archive_codec::{bytes, decode_conversation, decode_turn};
use crate::direct_chat::continuation::reference;
use codeswitch_storage::ordinary_archive::{
    ArchiveBodyView, CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord,
    INDEXED_RECORD_FORMAT,
};
use codeswitch_storage::ordinary_archive::{ArchivePhase, ArchiveProvider, RequestIdentity};
use serde_json::{json, Value};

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
    fn render(&self) -> Result<HistoricalReference> {
        let mut context = Context::new(&self.header, ChatProvider::Claude)?;
        for turn in self.turns.iter().rev() {
            context = context.accept(turn)?;
        }
        context.finish()
    }
}
#[test]
fn complete_reference_matches_legacy_bytes_including_requests_and_every_event() {
    let mut c = Case::new(3);
    c.change_turn(0, |v| {
        v["events"] = json!([{"sequence":1,"kind":"message","text":"Exact report"},{"sequence":2,"kind":"status","text":"Retained command observation"}]);
        v["requests"] = json!([{"id":"original-denial","kind":"command","text":"Do not run this","questions":[],"state":"answered","response":{"kind":"approval","decision":"decline"},"commandId":Uuid::new_v4()}]);
    });
    let rendered = c.render().unwrap();
    assert_eq!(
        rendered.context,
        reference(&c.legacy(), ChatProvider::Claude).unwrap().0
    );
    assert_eq!(rendered.digest, hash(rendered.context.as_bytes()));
    assert_eq!(rendered.omitted_turns, 0);
    assert!(rendered.denials.commands);
    assert!(rendered.context.contains("Retained command observation"));
    assert!(rendered.context.contains("original-denial"));
    assert!(
        rendered.context.find("Prompt 0").unwrap() < rendered.context.find("Prompt 2").unwrap()
    );
}
#[test]
fn missing_or_reordered_turns_never_return_partial_reference() {
    let c = Case::new(2);
    assert!(Context::new(&c.header, ChatProvider::Claude)
        .unwrap()
        .accept(&c.turns[0])
        .is_err());
    assert!(Context::new(&c.header, ChatProvider::Claude)
        .unwrap()
        .accept(&c.turns[1])
        .unwrap()
        .finish()
        .is_err());
}
#[test]
fn context_budget_counts_full_requests_and_json_encoding_without_truncation() {
    let mut c = Case::new(2);
    c.change_turn(0, |v| v["prompt"] = json!("x".repeat(32 * 1024)));
    c.change_turn(1, |v| v["prompt"] = json!("x".repeat(32 * 1024)));
    assert!(c.render().is_err());
    assert!(reference(&c.legacy(), ChatProvider::Claude).is_err());
    c.change_turn(0, |v| v["prompt"] = json!("\"".repeat(20 * 1024)));
    assert!(c.render().is_err());
}
#[test]
fn terminal_display_does_not_make_open_ordinal_or_active_phase_usable() {
    let mut c = Case::new(1);
    c.header.record.closed_through_ordinal = 0;
    assert!(c.render().is_err());
    c.header.record.closed_through_ordinal = 1;
    c.change_turn(0, |v| v["phase"] = json!("running"));
    c.header.record.catalog.phase = Some(ArchivePhase::Running);
    assert!(c.render().is_err());
}
#[test]
fn empty_unimported_or_same_provider_sources_refuse() {
    let c = Case::new(0);
    assert!(c.render().is_err());
    let c = Case::new(1);
    assert!(Context::new(&c.header, ChatProvider::Codex).is_err());
}
#[test]
fn inherited_checkpoint_and_header_bytes_count_even_without_new_turns() {
    let mut c = Case::new(1);
    let source = c.header.record.conversation_id;
    c.change_header(|v| v["checkpoint"] = json!({"commandId":Uuid::new_v4(),"sourceConversationId":source,"sourceProvider":"claude","sourceUpdatedAt":1,"targetProvider":"codex","content":"Inherited exact text","digest":"a".repeat(64),"omittedTurns":0,"schemaVersion":2,"handoffId":Uuid::new_v4(),"denials":{"commands":false,"fileWrites":true},"verifiedAccount":null,"verifiedRuntime":null}));
    let rendered = c.render().unwrap();
    assert_eq!(
        rendered.context,
        reference(&c.legacy(), ChatProvider::Claude).unwrap().0
    );
    assert!(rendered.denials.file_writes);
    assert!(rendered.context.contains("Inherited exact text"));
    c.change_header(|v| v["checkpoint"]["content"] = json!("x".repeat(CONTEXT_BYTES)));
    assert!(c.render().is_err());
}

#[test]
fn complete_history_can_cross_old_page_size_with_zero_omissions() {
    let c = Case::new(101);
    let rendered = c.render().unwrap();
    assert_eq!(rendered.omitted_turns, 0);
    assert_eq!(
        rendered.context,
        reference(&c.legacy(), ChatProvider::Claude).unwrap().0
    );
    assert!(rendered.context.contains("Prompt 100"));
}
