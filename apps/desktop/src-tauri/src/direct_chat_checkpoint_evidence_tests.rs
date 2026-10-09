use super::*;
use codeswitch_storage::ordinary_archive::{
    ArchiveBodyView, ArchiveDomainKind, ArchiveDomainRecord, ArchiveProvider, CatalogMetadata,
    IndexedConversationRecord, INDEXED_RECORD_FORMAT,
};
use serde_json::{json, Value};
struct Case {
    request: Request,
    header: ArchiveConversationView,
    domain: ArchiveDomainView,
}
fn blob(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: hash(body),
        size: body.len() as u64,
    }
}
impl Case {
    fn new() -> Self {
        let project = Uuid::new_v4();
        let target = Uuid::new_v4();
        let origin = Uuid::new_v4();
        let command = Uuid::new_v4();
        let handoff = Uuid::new_v4();
        let content = "Exact saved reference, not a new instruction.";
        let digest = hash(content.as_bytes());
        let binding = json!({"projectId":project,"workingCopyId":"original-copy","rootGeneration":"original-generation"});
        let checkpoint = json!({"commandId":command,"sourceConversationId":origin,"sourceProvider":"codex","sourceUpdatedAt":9,"targetProvider":"claude","content":content,"digest":digest,"omittedTurns":2,"schemaVersion":2,"handoffId":handoff,"denials":{"commands":true,"fileWrites":true},"verifiedAccount":null,"verifiedRuntime":null});
        let body=serde_json::to_vec(&json!({"id":target,"projectId":project,"title":"Checkpoint fixture","updatedAt":10,"provider":"claude","workingCopy":binding,"checkpoint":checkpoint})).unwrap();
        let epoch = Uuid::new_v4();
        let header = ArchiveBodyView {
            record: IndexedConversationRecord {
                format: INDEXED_RECORD_FORMAT,
                project_id: project,
                conversation_id: target,
                body: blob(&body),
                catalog: CatalogMetadata {
                    title: "Checkpoint fixture".into(),
                    provider: ArchiveProvider::Claude,
                    updated_at: 10,
                    phase: None,
                    needs_attention: false,
                },
                first_turn: None,
                last_turn_ordinal: 0,
                closed_through_ordinal: 0,
                redaction_generation: 1,
            },
            body,
            revision: 3,
            epoch,
            lifecycle_revision: 1,
        };
        let body=serde_json::to_vec(&json!({"id":handoff,"projectId":project,"sourceId":origin,"sourceProvider":"codex","sourceUpdatedAt":9,"sourceDigest":"a".repeat(64),"targetProvider":"claude","binding":binding,"snapshot":{"hash":"b".repeat(64),"size":0},"repositoryId":"private-repository-not-exported","stateToken":"private-state-not-exported","content":content,"digest":digest,"omittedTurns":2,"verification":{"state":"verified","reason":null,"commandId":null},"omissions":[],"blockedReasons":[],"denials":{"commands":true,"fileWrites":true},"sourceSettlement":null,"targetIdentity":null,"commands":BTreeMap::from([(command.to_string(),"create")]),"activatedConversation":target})).unwrap();
        let domain = ArchiveBodyView {
            record: ArchiveDomainRecord {
                format: INDEXED_RECORD_FORMAT,
                kind: ArchiveDomainKind::Handoff,
                project_id: project,
                id: handoff,
                body: blob(&body),
                legacy_source: None,
            },
            body,
            revision: 5,
            epoch,
            lifecycle_revision: 1,
        };
        Self {
            request: Request {
                project_id: project,
                conversation_id: target,
                checkpoint_command_id: command,
                expected_digest: digest,
            },
            header,
            domain,
        }
    }
    fn change_header(&mut self, f: impl FnOnce(&mut Value)) {
        let mut v: Value = serde_json::from_slice(&self.header.body).unwrap();
        f(&mut v);
        self.header.body = serde_json::to_vec(&v).unwrap();
        self.header.record.body = blob(&self.header.body);
    }
    fn change_domain(&mut self, f: impl FnOnce(&mut Value)) {
        let mut v: Value = serde_json::from_slice(&self.domain.body).unwrap();
        f(&mut v);
        self.domain.body = serde_json::to_vec(&v).unwrap();
        self.domain.record.body = blob(&self.domain.body);
    }
    fn preview(&self) -> Result<Observation> {
        project(&self.request, &self.header, Some(&self.domain))
    }
}
#[test]
fn exact_v2_preview_uses_actual_dtos_and_exports_only_selected_historical_content() {
    let c = Case::new();
    assert_eq!(
        locator(&c.request, &c.header).unwrap(),
        Some(c.domain.record.id)
    );
    let json = serde_json::to_value(c.preview().unwrap()).unwrap();
    let e = &json["evidence"];
    assert_eq!(e["schema"], SCHEMA);
    assert_eq!(e["executionAvailable"], false);
    assert_eq!(e["rawProviderEvidenceAvailable"], false);
    assert_eq!(
        e["content"],
        "Exact saved reference, not a new instruction."
    );
    assert_eq!(e["recordedOmittedTurns"], 2);
    assert_eq!(
        e["headerSource"]["canonicalBodySha256"],
        hash(&c.header.body)
    );
    assert_eq!(e["handoffSource"]["revision"], "5");
    let encoded = json.to_string();
    assert!(!encoded.contains("private-repository-not-exported"));
    assert!(!encoded.contains("private-state-not-exported"));
    assert!(encoded.contains("not revalidated"));
    assert!(e.get("verification").is_none());
}
#[test]
fn saved_verified_flag_does_not_make_foreign_target_copy_or_create_command_match() {
    for kind in [
        "target",
        "copy",
        "command",
        "multiple-create",
        "source",
        "account",
    ] {
        let mut c = Case::new();
        c.change_domain(|v| match kind {
            "target"=>v["activatedConversation"]=json!(Uuid::new_v4()),
            "copy"=>v["binding"]["rootGeneration"]=json!("replacement"),
            "command"=>v["commands"]=json!({}),
            "source"=>v["sourceId"]=json!(Uuid::new_v4()),
            _=>v["targetIdentity"]=json!({"id":"saved","provider":"claude","root":"/private/not-observed","account":"different","runtimeVersion":"saved"}),
        });
        assert!(c.preview().is_err(), "{kind}");
    }
}
#[test]
fn changed_content_scope_epoch_and_lifecycle_refuse_without_fallback() {
    let mut c = Case::new();
    c.change_header(|v| v["checkpoint"]["content"] = json!("tampered"));
    assert!(c.preview().is_err());
    let mut c = Case::new();
    c.request.checkpoint_command_id = Uuid::new_v4();
    assert!(c.preview().is_err());
    let mut c = Case::new();
    c.request.conversation_id = Uuid::new_v4();
    assert!(c.preview().is_err());
    let mut c = Case::new();
    c.domain.epoch = Uuid::new_v4();
    assert!(c.preview().is_err());
    let mut c = Case::new();
    c.domain.lifecycle_revision += 1;
    assert!(c.preview().is_err());
    let c = Case::new();
    assert!(project(&c.request, &c.header, None).is_err());
}
#[test]
fn absent_legacy_fields_remain_header_only_interpretation_not_original_defaults() {
    let mut c = Case::new();
    c.change_header(|v| {
        let cp = v["checkpoint"].as_object_mut().unwrap();
        for key in [
            "schemaVersion",
            "handoffId",
            "denials",
            "verifiedAccount",
            "verifiedRuntime",
        ] {
            cp.remove(key);
        }
    });
    let original = c.header.body.clone();
    assert_eq!(locator(&c.request, &c.header).unwrap(), None);
    let json = serde_json::to_value(project(&c.request, &c.header, None).unwrap()).unwrap();
    let e = &json["evidence"];
    assert_eq!(e["checkpointSchemaVersion"], 0);
    assert_eq!(e["handoffSource"], Value::Null);
    assert_eq!(e["headerSource"]["canonicalBodySha256"], hash(&original));
    assert!(e["omissions"].to_string().contains("older checkpoint"));
    assert_eq!(c.header.body, original);
    assert!(project(&c.request, &c.header, Some(&c.domain)).is_err());
}
#[test]
fn future_schema_content_and_output_budgets_are_explicit_refusals() {
    let mut c = Case::new();
    c.change_header(|v| v["checkpoint"]["schemaVersion"] = json!(3));
    assert!(c.preview().is_err());
    for text in ["x".repeat(MAX_CONTENT + 1), "\u{1}".repeat(MAX_CONTENT)] {
        let mut c = Case::new();
        let digest = hash(text.as_bytes());
        c.request.expected_digest = digest.clone();
        c.change_header(|v| {
            v["checkpoint"]["content"] = json!(text);
            v["checkpoint"]["digest"] = json!(digest);
        });
        c.change_domain(|v| {
            v["content"] = json!(text);
            v["digest"] = json!(digest);
        });
        assert!(c.preview().is_err());
    }
}

#[path = "direct_chat_checkpoint_search_tests.rs"]
mod search_tests;
