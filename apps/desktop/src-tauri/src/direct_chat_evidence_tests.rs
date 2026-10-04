use super::*;
use codeswitch_orchestrator::{Actor, Command, Operation};
use codeswitch_storage::Store;

struct Fixture {
    _temp: tempfile::TempDir,
    service: ChatService,
    conversation: Conversation,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let coordinator = Arc::new(CoordinatorService::new(
            Store::open(temp.path().join("state.db"), &[71; 32]).unwrap(),
        ));
        let session = Arc::new(coordinator.begin_execution_lifecycle().unwrap());
        let project = coordinator
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "evidence fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id;
        let service = ChatService::open(
            Backend {
                service: coordinator,
                session,
                _application_lock: File::create(temp.path().join("lock")).unwrap(),
                workspace_root: temp.path().join("workspaces"),
                blobs: Arc::new(
                    codeswitch_storage::BlobStore::open(temp.path().join("blobs"), &[71; 32])
                        .unwrap(),
                ),
            },
            Tools {
                codex: None,
                git: None,
                home: temp.path().into(),
                path: "/usr/bin:/bin".into(),
                timeout: Duration::from_secs(1),
            },
            Arc::default(),
        )
        .unwrap();
        let turn = Turn {
            id: Uuid::new_v4().to_string(),
            command_id: Uuid::new_v4().to_string(),
            prompt: "Retain this exact user input".into(),
            phase: Phase::Queued,
            events: vec![],
            usage: None,
            error: None,
            requests: vec![],
            message_events: BTreeMap::new(),
            parallel_enabled: false,
            working_copy_id: None,
            selected_skill: None,
            skill_delivery: None,
            requested_settings: ModelSettings::default(),
            launch_settings: ModelSettings::default(),
            effective_model: None,
            effective_effort: None,
        };
        let conversation = Conversation {
            id: Uuid::new_v4().to_string(),
            project_id: project,
            title: "evidence".into(),
            updated_at: now(),
            turns: vec![turn],
            provider: ChatProvider::Codex,
            native_session: None,
            working_copy: None,
            working_copy_root: None,
            checkpoint: None,
            legacy_history: None,
            settings: ModelSettings::default(),
        };
        Self {
            _temp: temp,
            service,
            conversation,
        }
    }
    fn page(&self) -> codeswitch_orchestrator::chat_evidence::ChatEvidencePage {
        self.service
            .backend
            .service
            .read_chat_evidence(
                &self.service.backend.session,
                uuid(&self.conversation.project_id).unwrap(),
                uuid(&self.conversation.id).unwrap(),
                None,
                None,
                16,
            )
            .unwrap()
    }
}
#[test]
fn exact_input_retention_reconciles_original_and_rejects_changed_retry() {
    let f = Fixture::new();
    let t = &f.conversation.turns[0];
    f.service.retain_accepted_input(&f.conversation, t).unwrap();
    f.service.retain_accepted_input(&f.conversation, t).unwrap();
    let page = f.page();
    assert_eq!(page.batches.len(), 1);
    assert_eq!(page.batches[0].events.len(), 2);
    assert_eq!(
        page.batches[0].events[0].identity.originating_request_id,
        uuid(&t.command_id).unwrap()
    );
    let mut changed = t.clone();
    changed.prompt = "Different input under the same request identity".into();
    assert!(f
        .service
        .retain_accepted_input(&f.conversation, &changed)
        .is_err());
    assert_eq!(f.page().batches.len(), 1);
}
#[test]
fn retained_input_without_journal_never_creates_a_replacement_turn() {
    let f = Fixture::new();
    let t = &f.conversation.turns[0];
    f.service.retain_accepted_input(&f.conversation, t).unwrap();
    let error = f
        .service
        .refuse_orphaned_input_retry(&t.command_id)
        .unwrap_err();
    assert!(error.contains("no new provider request"));
    assert!(f
        .service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
    f.service.recover_pending_chat_evidence().unwrap();
    assert!(f
        .service
        .refuse_orphaned_input_retry(&t.command_id)
        .is_err());
    assert_eq!(f.page().batches.len(), 1);
}
#[test]
fn normalized_command_evidence_keeps_unknown_exit_and_raw_source_identity() {
    let f = Fixture::new();
    let t = &f.conversation.turns[0];
    f.service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .push(f.conversation.clone());
    f.service.retain_effect(&f.conversation.id,&t.id,&Effect::ProtocolObservation {source_event_id:Some("native-item-7".into()),value:serde_json::json!({"method":"item/completed","params":{"item":{"id":"native-item-7","type":"commandExecution","aggregatedOutput":"fixture output"}}})}).unwrap();
    f.service
        .retain_effect(
            &f.conversation.id,
            &t.id,
            &Effect::CommandCompleted {
                command: "fixture-check".into(),
                output: "fixture output".into(),
                exit_code: None,
            },
        )
        .unwrap();
    let page = f.page();
    assert_eq!(page.batches.len(), 2);
    let raw = &page.batches[0].events[0];
    assert_eq!(raw.source_event_id.as_deref(), Some("native-item-7"));
    assert!(matches!(
        &raw.raw,
        codeswitch_orchestrator::chat_evidence::RawChatEvidence::Captured { .. }
    ));
    let result = &page.batches[1].events[0];
    assert!(matches!(
        &result.data,
        ChatEvidenceData::ProviderCommandResult {
            exit_code: None,
            ..
        }
    ));
    assert!(result.identity.admission_id.is_none());
    assert!(result.identity.runtime_fingerprint.is_none());
}
