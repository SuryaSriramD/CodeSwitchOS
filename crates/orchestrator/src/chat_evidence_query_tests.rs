use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::{BlobStore, Store};

struct Fixture {
    _dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    blobs: BlobStore,
    project: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[69; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Evidence fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id.parse().unwrap();
        let blobs = BlobStore::open(dir.path().join("blobs"), &[69; 32]).unwrap();
        Self {
            _dir: dir,
            service,
            session,
            blobs,
            project,
        }
    }
    fn request(&self) -> AppendChatEvidence {
        AppendChatEvidence {
            command_id: Uuid::new_v4(),
            expected_revision: 0,
            identity: ChatEvidenceIdentity {
                project_id: self.project,
                conversation_id: Uuid::new_v4(),
                turn_id: Uuid::new_v4(),
                originating_request_id: Uuid::new_v4(),
                run_id: None,
                provider: Provider::Codex,
                native_session_id: None,
                account_binding: None,
                runtime_version: None,
                runtime_fingerprint: None,
                requested_model: Some("fixture-model".into()),
                effective_model: None,
                requested_effort: None,
                effective_effort: None,
                admission_id: None,
            },
            observations: vec![ChatObservationInput {
                event_id: Uuid::new_v4(),
                source_event_id: None,
                data: ChatEvidenceData::UserMessage {
                    text: "Keep the original evidence".into(),
                },
                normalized_pre_redacted: false,
                raw: RawChatEvidenceInput::Unavailable {
                    reason: "No provider protocol event exists for user input".into(),
                },
            }],
        }
    }
}

#[test]
fn bounded_search_keeps_scope_provenance_and_exact_full_event() {
    let f = Fixture::new();
    let mut request = f.request();
    request.observations.clear();
    for _ in 0..23 {
        request.observations.push(ChatObservationInput {
            event_id: Uuid::new_v4(), source_event_id: None,
            data: ChatEvidenceData::AssistantMessage { text: format!("needle {} Bearer abcdef1234567890", "🙂".repeat(600)), complete: true },
            normalized_pre_redacted: false,
            raw: RawChatEvidenceInput::Captured { value: serde_json::json!({"authorization":"Bearer abcdef1234567890","type":"assistant"}), pre_redacted: false },
        });
    }
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let mut query = ChatEvidenceSearchRequest {
        project_id: f.project,
        query: "needle".into(),
        conversation_id: Some(request.identity.conversation_id),
        provider: Some(Provider::Codex),
        kind: Some(ChatEvidenceKind::AssistantMessage),
        limit: 20,
    };
    let results = f.service.search_chat_evidence(&f.session, &query).unwrap();
    assert_eq!(results.project_id, f.project);
    assert_eq!(results.lifecycle_generation, 0);
    assert!(!results.execution_available);
    assert_eq!(results.matches.len(), 20);
    assert!(results.has_more);
    for hit in &results.matches {
        assert!(hit.preview.len() <= 2048);
        assert!(hit.preview_truncated);
        assert!(hit.normalized_redacted);
        assert!(matches!(
            hit.raw,
            RawChatEvidence::Captured { redacted: true, .. }
        ));
        assert_eq!(hit.identity.project_id, f.project);
        assert_eq!(
            hit.identity.conversation_id,
            request.identity.conversation_id
        );
    }
    let selected = &results.matches[0];
    let exact = f
        .service
        .read_chat_evidence_event(
            &f.session,
            &ChatEvidenceEventRequest {
                project_id: f.project,
                conversation_id: selected.identity.conversation_id,
                command_id: selected.command_id,
                event_id: selected.event_id,
            },
        )
        .unwrap();
    assert!(!exact.execution_available);
    assert_eq!(exact.project_id, f.project);
    let ChatEvidenceData::AssistantMessage { text, .. } = exact.event.data else {
        panic!("wrong data")
    };
    assert!(text.len() > 2048);
    assert!(!text.contains("abcdef1234567890"));
    assert!(text.contains("[REDACTED]"));
    query.provider = Some(Provider::Claude);
    let empty = f.service.search_chat_evidence(&f.session, &query).unwrap();
    assert!(empty.matches.is_empty());
    assert!(!empty.has_more);
    assert_eq!(empty.project_id, f.project);
    query.provider = None;
    query.project_id = Uuid::new_v4();
    assert!(matches!(
        f.service.search_chat_evidence(&f.session, &query),
        Err(Error::Permission(_))
    ));
    query.limit = 21;
    assert!(f.service.search_chat_evidence(&f.session, &query).is_err());
}

#[test]
fn exact_reads_validate_every_reference_and_lifecycle_even_for_empty_search() {
    let f = Fixture::new();
    let lifecycle = crate::project_lifecycle::project_lifecycle_key(f.project);
    f.service.store.commit_with_inventory(
        &lifecycle,
        0,
        "active-generation",
        &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":4,"state":"active"}),
        &[],
        &[],
        &[],
        &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0)
    ).unwrap();
    let request = f.request();
    f.service
        .append_chat_evidence(&f.session, &f.blobs, &request)
        .unwrap();
    let exact = ChatEvidenceEventRequest {
        project_id: f.project,
        conversation_id: request.identity.conversation_id,
        command_id: request.command_id,
        event_id: request.observations[0].event_id,
    };
    assert_eq!(
        f.service
            .read_chat_evidence_event(&f.session, &exact)
            .unwrap()
            .lifecycle_generation,
        4
    );
    for variant in 0..4 {
        let mut forged = exact.clone();
        match variant {
            0 => forged.project_id = Uuid::new_v4(),
            1 => forged.conversation_id = Uuid::new_v4(),
            2 => forged.command_id = Uuid::new_v4(),
            _ => forged.event_id = Uuid::new_v4(),
        }
        assert!(f
            .service
            .read_chat_evidence_event(&f.session, &forged)
            .is_err());
    }
    let query = ChatEvidenceSearchRequest {
        project_id: f.project,
        query: String::new(),
        conversation_id: None,
        provider: None,
        kind: None,
        limit: 20,
    };
    assert_eq!(
        f.service
            .search_chat_evidence(&f.session, &query)
            .unwrap()
            .lifecycle_generation,
        4
    );
    for (index, state) in ["deleting", "deleted"].into_iter().enumerate() {
        f.service.store.commit_with_inventory(
            &lifecycle,
            index as u64 + 1,
            &format!("lifecycle-{state}"),
            &serde_json::json!({"schema_version":1,"project_id":f.project,"generation":5,"state":state}),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&f.project.to_string(), 0)
        ).unwrap();
        assert!(f
            .service
            .read_chat_evidence_event(&f.session, &exact)
            .is_err());
        assert!(f.service.search_chat_evidence(&f.session, &query).is_err());
    }
}

#[test]
fn serialized_wire_fixture_preserves_persisted_variant_field_names() {
    let identity = ChatEvidenceIdentity {
        project_id: Uuid::from_u128(1),
        conversation_id: Uuid::from_u128(2),
        turn_id: Uuid::from_u128(3),
        originating_request_id: Uuid::from_u128(4),
        run_id: None,
        provider: Provider::Codex,
        native_session_id: None,
        account_binding: None,
        runtime_version: None,
        runtime_fingerprint: None,
        requested_model: Some("fixture-model".into()),
        effective_model: None,
        requested_effort: None,
        effective_effort: None,
        admission_id: None,
    };
    let event = ChatEvidenceEvent {
        format: 1,
        command_id: Uuid::from_u128(5),
        event_id: Uuid::from_u128(6),
        conversation_sequence: 1,
        identity,
        source_event_id: None,
        core_instance: Uuid::from_u128(7),
        core_generation: 2,
        recorded_at: "2026-10-04T00:00:00Z".into(),
        data: ChatEvidenceData::ProviderCommandResult {
            command: "cargo test".into(),
            output: "observed output".into(),
            exit_code: None,
        },
        normalized_redacted: false,
        raw: RawChatEvidence::Captured {
            blob: codeswitch_storage::BlobRef {
                hash: "0".repeat(64),
                size: 18,
            },
            redacted: true,
            redaction_version: 1,
        },
    };
    let read = ChatEvidenceReadResult {
        project_id: event.identity.project_id,
        lifecycle_generation: 4,
        event: event.clone(),
        execution_available: false,
    };
    let search = ChatEvidenceSearchResult {
        project_id: event.identity.project_id,
        lifecycle_generation: 4,
        matches: vec![hit(event.clone())],
        has_more: false,
        execution_available: false,
    };
    let mut historical = event;
    historical.event_id = Uuid::from_u128(8);
    historical.data = ChatEvidenceData::HistoricalSnapshot {
        source: crate::chat_evidence_backfill::JournalEvidenceSource {
            projection_key: "desktop.direct-chat-journal.v1".into(),
            command_id: "legacy-save".into(),
            revision: 12,
            snapshot_sha256: "1".repeat(64),
            entry_sha256: "2".repeat(64),
            conversation_index: 0,
            turn_index: 1,
            entry_index: 2,
            legacy_event_sequence: None,
            omissions: vec!["Original raw protocol bytes are unavailable.".into()],
        },
        entry_kind: "assistant".into(),
        text: "Retained historical snapshot.".into(),
    };
    historical.raw = RawChatEvidence::Unavailable {
        reason: "Recovered journal snapshots do not contain raw protocol evidence.".into(),
    };
    assert_eq!(hit(historical.clone()).omissions.len(), 1);
    let actual =
        serde_json::json!({"readResult":read,"searchResult":search,"historicalEvent":historical});
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../docs/fixtures/chat-evidence-wire-v1.json"
    ))
    .unwrap();
    assert_eq!(actual, expected);
    // Missing provider provenance remains explicitly unavailable rather than inferred.
    assert!(actual["readResult"]["event"]["identity"]["effectiveModel"].is_null());
}

#[path = "chat_evidence_query_scope_tests.rs"]
mod scope_tests;
