use super::*;
use codeswitch_orchestrator::chat_evidence::{ChatEvidenceIdentity, RawChatEvidence};
use codeswitch_storage::{
    ordinary_archive::{
        ArchiveBodyView, ArchivePhase, ArchiveProvider, CatalogMetadata, IndexedConversationRecord,
        ProtectedRequestRecord, RecoveryReason, RedactionReason, RedactionTombstone,
        RequestIdentity, TurnRecord, INDEXED_RECORD_FORMAT,
    },
    BlobRef,
};
use serde_json::{json, Value};
fn canonical(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, value)| (key.clone(), canonical(value)))
                .collect::<BTreeMap<_, _>>()
                .into_iter()
                .collect(),
        ),
        Value::Array(values) => Value::Array(values.iter().map(canonical).collect()),
        _ => value.clone(),
    }
}
fn body(value: &Value) -> Vec<u8> {
    serde_json::to_vec(&canonical(value)).unwrap()
}
fn blob(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
struct Case {
    identity: RequestIdentity,
    header: Value,
    turn: Value,
}
impl Case {
    fn new() -> Self {
        let identity = RequestIdentity {
            project_id: Uuid::new_v4(),
            conversation_id: Uuid::new_v4(),
            request_id: Uuid::new_v4(),
            turn_id: Uuid::new_v4(),
            descriptor_digest: "a".repeat(64),
        };
        let header = json!({"id":identity.conversation_id,"projectId":identity.project_id,"title":"Question history","updatedAt":9,"provider":"codex", "nativeSession":{"id":"original-thread","provider":"codex","runtimeVersion":"historical-runtime","rootPath":"/historical-unread-path","rootDevice":1,"rootInode":2,"account":"original-account"},"workingCopy":{"projectId":identity.project_id,"workingCopyId":"original","rootGeneration":"generation"}});
        let turn = json!({"id":identity.turn_id,"commandId":identity.request_id,"prompt":"Original","phase":"completed","events":[{"sequence":1,"kind":"message","text":"Question text"}],"messageEvents":{"original-item":1},"usage":null,"error":null});
        Self {
            identity,
            header,
            turn,
        }
    }
    fn view(&self) -> OrdinaryHistoryOriginalView {
        let header = body(&self.header);
        let turn = body(&self.turn);
        OrdinaryHistoryOriginalView {
            conversation: ArchiveBodyView {
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: self.identity.project_id,
                    conversation_id: self.identity.conversation_id,
                    body: blob(&header),
                    catalog: CatalogMetadata {
                        title: "Question history".into(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 9,
                        phase: Some(ArchivePhase::Completed),
                        needs_attention: false,
                    },
                    first_turn: Some(self.identity.clone()),
                    last_turn_ordinal: 501,
                    closed_through_ordinal: 501,
                    redaction_generation: 1,
                },
                body: header,
                epoch: Uuid::new_v4(),
                lifecycle_revision: 0,
                revision: 7,
            },
            original: ExactRequestRead::Present {
                request: ProtectedRequestRecord {
                    format: 1,
                    identity: self.identity.clone(),
                    provenance: RequestProvenance::Live,
                    publication_digest: None,
                },
                turn: TurnRecord {
                    format: 1,
                    identity: self.identity.clone(),
                    body: blob(&turn),
                },
                body: turn,
            },
        }
    }
    fn owner(&self) -> Result<QuestionOwner> {
        owner_from_original(
            self.view(),
            self.identity.project_id,
            self.identity.conversation_id,
            self.identity.turn_id,
            self.identity.request_id,
        )
    }
    fn event(&self) -> ChatEvidenceEvent {
        let identity:ChatEvidenceIdentity=serde_json::from_value(json!({"projectId":self.identity.project_id,"conversationId":self.identity.conversation_id,"turnId":self.identity.turn_id,"originatingRequestId":self.identity.request_id,"runId":self.identity.turn_id,"provider":"codex","nativeSessionId":"original-thread"})).unwrap();
        ChatEvidenceEvent {
            format: 1,
            command_id: Uuid::new_v4(),
            event_id: Uuid::new_v4(),
            conversation_sequence: 2,
            identity,
            source_event_id: None,
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            recorded_at: "fixture".into(),
            data: ChatEvidenceData::AssistantMessage {
                text: "Question text".into(),
                complete: true,
            },
            normalized_redacted: false,
            raw: RawChatEvidence::Omitted {
                reason: "fixture".into(),
            },
        }
    }
}
#[test]
fn historical_original_beyond_visible_latest_is_selected_without_enumerating_turns() {
    let c = Case::new();
    let owner = c.owner().unwrap();
    assert_eq!(owner.turn_id, c.identity.turn_id.to_string());
    assert_eq!(owner.command_id, c.identity.request_id.to_string());
    assert_eq!(
        owner.messages["original-item"],
        (1, "Question text".to_string())
    );
    assert!(
        matches!(owner.source,QuestionOwnerSource::Archive {originating_request} if originating_request==c.identity.request_id)
    );
}
#[test]
fn original_selector_uses_authenticated_event_request_not_evidence_command_or_run() {
    let c = Case::new();
    let event = c.event();
    let selected = original_selector(
        &event,
        c.identity.project_id,
        c.identity.conversation_id,
        c.identity.turn_id,
    )
    .unwrap();
    assert_eq!(selected, c.identity.request_id);
    assert_ne!(selected, event.command_id);
    assert_ne!(selected, event.identity.run_id.unwrap());
}
#[test]
fn foreign_incomplete_and_missing_original_event_identity_are_refused() {
    let c = Case::new();
    for variant in 0..6 {
        let mut event = c.event();
        match variant {
            0 => event.identity.project_id = Uuid::new_v4(),
            1 => event.identity.conversation_id = Uuid::new_v4(),
            2 => event.identity.turn_id = Uuid::new_v4(),
            3 => event.identity.originating_request_id = Uuid::nil(),
            4 => event.identity.provider = codeswitch_orchestrator::Provider::Claude,
            _ => {
                event.data = ChatEvidenceData::AssistantMessage {
                    text: "partial".into(),
                    complete: false,
                }
            }
        }
        assert!(original_selector(
            &event,
            c.identity.project_id,
            c.identity.conversation_id,
            c.identity.turn_id
        )
        .is_err());
    }
}
#[test]
fn exact_body_scope_or_original_identity_mismatch_never_falls_back_to_header() {
    let c = Case::new();
    for variant in 0..5 {
        let mut view = c.view();
        if let ExactRequestRead::Present {
            request,
            turn,
            body,
        } = &mut view.original
        {
            match variant {
                0 => request.identity.request_id = Uuid::new_v4(),
                1 => request.identity.turn_id = Uuid::new_v4(),
                2 => request.identity.conversation_id = Uuid::new_v4(),
                3 => turn.identity.project_id = Uuid::new_v4(),
                _ => body.push(b' '),
            }
        }
        assert!(owner_from_original(
            view,
            c.identity.project_id,
            c.identity.conversation_id,
            c.identity.turn_id,
            c.identity.request_id
        )
        .is_err());
    }
}
#[test]
fn redacted_recovery_and_retained_input_records_cannot_supply_question_owner() {
    let c = Case::new();
    for variant in 0..3 {
        let mut view = c.view();
        match variant {
            0 => {
                view.original = ExactRequestRead::RecoveryRequired {
                    reason: RecoveryReason::ContentUnavailable,
                }
            }
            1 => {
                if let ExactRequestRead::Present { request, .. } = &mut view.original {
                    request.provenance = RequestProvenance::RetainedInput {
                        manifest_digest: "b".repeat(64),
                        stage_revision: 1,
                        source_digest: "c".repeat(64),
                    };
                }
            }
            _ => {
                let request = ProtectedRequestRecord {
                    format: 1,
                    identity: c.identity.clone(),
                    provenance: RequestProvenance::Live,
                    publication_digest: None,
                };
                view.original = ExactRequestRead::Redacted {
                    request,
                    tombstone: RedactionTombstone {
                        format: 1,
                        identity: c.identity.clone(),
                        lifecycle_generation: 1,
                        lifecycle_revision: 1,
                        lifecycle_command_id: Uuid::new_v4().to_string(),
                        reason: RedactionReason::ProjectDeletion,
                    },
                };
            }
        }
        assert!(owner_from_original(
            view,
            c.identity.project_id,
            c.identity.conversation_id,
            c.identity.turn_id,
            c.identity.request_id
        )
        .is_err());
    }
}
#[test]
fn missing_native_copy_or_inconsistent_original_copy_refuses_interpretation() {
    for variant in 0..4 {
        let mut c = Case::new();
        match variant {
            0 => c.header["nativeSession"] = Value::Null,
            1 => c.header["workingCopy"] = Value::Null,
            2 => c.header["workingCopy"]["projectId"] = json!(Uuid::new_v4()),
            _ => c.turn["workingCopyId"] = json!("another-copy"),
        }
        assert!(c.owner().is_err());
    }
}
#[test]
fn unretained_or_ambiguous_display_mapping_never_supplies_target_digest() {
    for variant in 0..3 {
        let mut c = Case::new();
        match variant {
            0 => c.turn["events"] = json!([]),
            1 => c.turn["messageEvents"] = json!({}),
            _ => c.turn["events"]
                .as_array_mut()
                .unwrap()
                .push(json!({"sequence":1,"kind":"message","text":"ambiguous"})),
        }
        match c.owner() {
            Ok(owner) => assert!(owner.target_digest("original-item").is_err()),
            Err(_) => assert_eq!(variant, 2),
        }
    }
}
#[test]
fn terminal_phase_and_unrelated_messages_do_not_change_original_target_digest() {
    let mut c = Case::new();
    let original = c.owner().unwrap().target_digest("original-item").unwrap();
    c.turn["phase"] = json!("failed");
    c.turn["events"]
        .as_array_mut()
        .unwrap()
        .push(json!({"sequence":2,"kind":"message","text":"unrelated"}));
    c.turn["messageEvents"]["later-item"] = json!(2);
    assert_eq!(
        c.owner().unwrap().target_digest("original-item").unwrap(),
        original
    );
}
#[test]
fn changed_text_sequence_native_account_and_copy_generation_change_target_identity() {
    for variant in 0..5 {
        let mut c = Case::new();
        let original = c.owner().unwrap().target_digest("original-item").unwrap();
        match variant {
            0 => c.turn["events"][0]["text"] = json!("changed"),
            1 => {
                c.turn["events"][0]["sequence"] = json!(2);
                c.turn["messageEvents"]["original-item"] = json!(2);
            }
            2 => c.header["nativeSession"]["account"] = json!("other-account"),
            3 => c.header["nativeSession"]["id"] = json!("other-thread"),
            _ => c.header["workingCopy"]["rootGeneration"] = json!("other-generation"),
        }
        assert_ne!(
            c.owner().unwrap().target_digest("original-item").unwrap(),
            original
        );
    }
}
#[test]
fn reader_source_selector_is_not_serialized_or_part_of_historical_target_identity() {
    let c = Case::new();
    let mut owner = c.owner().unwrap();
    let digest = owner.target_digest("original-item").unwrap();
    let archived = serde_json::to_value(&owner).unwrap();
    owner.source = QuestionOwnerSource::Legacy;
    assert_eq!(owner.target_digest("original-item").unwrap(), digest);
    assert_eq!(serde_json::to_value(owner).unwrap(), archived);
    assert!(archived.get("source").is_none());
}
