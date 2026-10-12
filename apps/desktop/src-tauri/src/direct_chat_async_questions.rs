//! Read-only projection of exact historical asynchronous questions. Stored
//! journal/event formats and the synchronous pending-request protocol are unchanged.
use super::*;
use codeswitch_orchestrator::{
    chat_evidence::{ChatEvidenceData, ChatEvidenceEvent},
    chat_evidence_query::ChatEvidenceEventRequest,
    working_copy::WorkingCopyBinding,
};
use sha2::{Digest, Sha256};

#[path = "direct_chat_archive_questions.rs"]
mod archived;
#[path = "direct_chat_question_read.rs"]
mod reader;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionReference {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub command_id: Uuid,
    pub event_id: Uuid,
}
impl QuestionReference {
    fn from_event(event: &ChatEvidenceEvent) -> Self {
        Self {
            project_id: event.identity.project_id,
            conversation_id: event.identity.conversation_id,
            command_id: event.command_id,
            event_id: event.event_id,
        }
    }
    fn request(&self) -> ChatEvidenceEventRequest {
        ChatEvidenceEventRequest {
            project_id: self.project_id,
            conversation_id: self.conversation_id,
            command_id: self.command_id,
            event_id: self.event_id,
        }
    }
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionPageRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub after_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub limit: usize,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QuestionReadRequest {
    pub project_id: String,
    pub conversation_id: String,
    pub turn_id: String,
    pub raw_evidence: QuestionReference,
    pub assistant_evidence: QuestionReference,
    pub expected_identity: Option<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionGroup {
    pub identity: String,
    pub project_id: String,
    pub conversation_id: String,
    pub turn_id: String,
    pub originating_request_id: String,
    pub run_id: Uuid,
    pub native_thread_id: String,
    pub native_turn_id: String,
    pub item_id: String,
    pub message_sequence: u64,
    pub recorded_at: String,
    pub working_copy: WorkingCopyBinding,
    pub lifecycle_generation: u64,
    pub raw_evidence: QuestionReference,
    pub assistant_evidence: QuestionReference,
    pub questions: Vec<super::question_parse::ParsedQuestion>,
    pub execution_available: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionPage {
    pub project_id: String,
    pub conversation_id: String,
    pub groups: Vec<QuestionGroup>,
    pub next_revision: Option<u64>,
    pub through_revision: Option<u64>,
    pub has_more: bool,
    pub unavailable_count: usize,
    /// Only exact delivered historical groups; pending observations are excluded.
    pub coverage: &'static str,
    pub execution_available: bool,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum QuestionOwnerSource {
    Legacy,
    Archive { originating_request: Uuid },
}
#[derive(Serialize)]
struct QuestionOwner {
    #[serde(skip)]
    source: QuestionOwnerSource,
    project_id: String,
    conversation_id: String,
    turn_id: String,
    command_id: String,
    native_session: NativeSession,
    working_copy: WorkingCopyBinding,
    messages: BTreeMap<String, (u64, String)>,
}
impl QuestionOwner {
    fn target_digest(&self, item_id: &str) -> Result<String> {
        let message = self
            .messages
            .get(item_id)
            .ok_or("The original displayed message is no longer retained.")?;
        // Phase and other messages may change while this exact historical
        // question remains the same. Only its own displayed target is bound.
        digest(&(
            1_u32,
            &self.project_id,
            &self.conversation_id,
            &self.turn_id,
            &self.command_id,
            (
                &self.native_session.id,
                &self.native_session.provider,
                &self.native_session.runtime_version,
                &self.native_session.root_path,
                self.native_session.root_device,
                self.native_session.root_inode,
                &self.native_session.account,
            ),
            &self.working_copy,
            item_id,
            message,
        ))
    }
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(value).map_err(|_| "Question evidence could not be identified")?
        )
    ))
}
impl ChatService {
    fn question_owner(
        &self,
        project: &str,
        conversation: &str,
        turn: &str,
    ) -> Result<QuestionOwner> {
        uuid(project)?;
        uuid(conversation)?;
        uuid(turn)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Conversation history is unavailable")?;
        if inner.storage_failed {
            return Err("Conversation evidence needs recovery.".into());
        }
        let c = inner
            .journal
            .conversations
            .iter()
            .find(|c| {
                c.id == conversation && c.project_id == project && c.provider == ChatProvider::Codex
            })
            .ok_or("The original Codex conversation is unavailable")?;
        let t = c
            .turns
            .iter()
            .find(|t| t.id == turn)
            .ok_or("The original conversation turn is unavailable")?;
        let native_session = c
            .native_session
            .clone()
            .ok_or("The original native session is unavailable")?;
        let working_copy = c
            .working_copy
            .clone()
            .ok_or("The original working copy is unavailable")?;
        if working_copy.project_id != uuid(project)? {
            return Err("The original working copy identity changed".into());
        }
        let messages = t
            .message_events
            .iter()
            .filter_map(|(id, sequence)| {
                t.events
                    .iter()
                    .find(|e| e.sequence == *sequence && e.kind == DemoEventKind::Message)
                    .map(|e| (id.clone(), (*sequence, e.text.clone())))
            })
            .collect();
        Ok(QuestionOwner {
            source: QuestionOwnerSource::Legacy,
            project_id: project.into(),
            conversation_id: conversation.into(),
            turn_id: turn.into(),
            command_id: t.command_id.clone(),
            native_session,
            working_copy,
            messages,
        })
    }
    fn read_question_with_owner(
        &self,
        owner: &QuestionOwner,
        request: &QuestionReadRequest,
    ) -> Result<Option<QuestionGroup>> {
        reader::read(&self.backend, owner, request, |original| {
            self.reread_legacy_question_owner(original)
        })
    }
    fn reread_legacy_question_owner(&self, original: &QuestionOwner) -> Result<QuestionOwner> {
        if original.source != QuestionOwnerSource::Legacy {
            return Err("Choose the original question source.".into());
        }
        self.question_owner(
            &original.project_id,
            &original.conversation_id,
            &original.turn_id,
        )
    }
    #[cfg(test)]
    fn verify_question_owner(&self, owner: &QuestionOwner, item_id: &str) -> Result<()> {
        reader::verify_owner(&self.backend, owner, item_id, |original| {
            self.reread_legacy_question_owner(original)
        })
    }
    fn read_async_question(&self, request: QuestionReadRequest) -> Result<QuestionGroup> {
        if request
            .expected_identity
            .as_ref()
            .is_none_or(|id| id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("Select the original question evidence before answering.".into());
        }
        let owner = self.question_owner(
            &request.project_id,
            &request.conversation_id,
            &request.turn_id,
        )?;
        self.read_question_with_owner(&owner, &request)?
            .ok_or_else(|| "The original message has no structured question.".into())
    }
    fn async_question_page(&self, request: QuestionPageRequest) -> Result<QuestionPage> {
        if !(1..=16).contains(&request.limit) {
            return Err("Choose one to 16 evidence batches.".into());
        }
        let project = uuid(&request.project_id)?;
        let conversation = uuid(&request.conversation_id)?;
        let known_turns: std::collections::BTreeSet<String> = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| "Conversation history is unavailable")?;
            if inner.storage_failed {
                return Err("Conversation evidence needs recovery.".into());
            }
            let c = inner
                .journal
                .conversations
                .iter()
                .find(|c| {
                    c.id == request.conversation_id
                        && c.project_id == request.project_id
                        && c.provider == ChatProvider::Codex
                })
                .ok_or("The original Codex conversation is unavailable")?;
            c.turns
                .iter()
                .filter(|t| !t.message_events.is_empty())
                .map(|t| t.id.clone())
                .collect()
        };
        let service = &self.backend.service;
        let session = &self.backend.session;
        let page = service
            .read_chat_evidence(
                session,
                project,
                conversation,
                request.after_revision,
                request.through_revision,
                request.limit,
            )
            .map_err(|e| e.to_string())?;
        let mut previous = if let Some(after) = request.after_revision.filter(|r| *r > 0) {
            service
                .read_chat_evidence(
                    session,
                    project,
                    conversation,
                    (after > 1).then_some(after - 1),
                    Some(after),
                    1,
                )
                .map_err(|e| e.to_string())?
                .batches
                .into_iter()
                .last()
                .and_then(|b| b.events.into_iter().last())
        } else {
            None
        };
        let mut groups = Vec::new();
        let mut unavailable_count = 0;
        for event in page.batches.into_iter().flat_map(|b| b.events) {
            if known_turns.contains(&event.identity.turn_id.to_string())
                && matches!(
                    event.data,
                    ChatEvidenceData::AssistantMessage { complete: true, .. }
                )
            {
                let owner = self.question_owner(
                    &request.project_id,
                    &request.conversation_id,
                    &event.identity.turn_id.to_string(),
                )?;
                if let Some(raw) = previous.as_ref().filter(|raw| matches!(&raw.data, ChatEvidenceData::ProviderObservation { name, summary } if name == "providerProtocol" && summary == "item/completed")) {
                    let candidate = QuestionReadRequest { project_id: owner.project_id.clone(), conversation_id: owner.conversation_id.clone(), turn_id: owner.turn_id.clone(), raw_evidence: QuestionReference::from_event(raw), assistant_evidence: QuestionReference::from_event(&event), expected_identity: None };
                    match self.read_question_with_owner(&owner, &candidate) {
                        Ok(Some(group)) if groups.len() < 8 => groups.push(group),
                        Ok(None) => {},
                        _ => unavailable_count += 1,
                    }
                }
            }
            previous = Some(event);
        }
        Ok(QuestionPage {
            project_id: request.project_id,
            conversation_id: request.conversation_id,
            groups,
            next_revision: page.next_revision,
            through_revision: page.through_revision,
            has_more: page.has_more,
            unavailable_count,
            coverage: "exactDeliveredHistoricalQuestions",
            execution_available: false,
        })
    }
}
fn existing_service(broker: &DirectChatBroker) -> Result<Arc<ChatService>> {
    broker
        .service
        .lock()
        .map_err(|_| "Conversation history is unavailable")?
        .clone()
        .ok_or_else(|| "Open the original conversation before reading its questions.".into())
}
enum ReadSource {
    Legacy(Arc<ChatService>),
    Archive,
}
const FROZEN_QUESTIONS: &str =
    "Conversation storage needs upgrade recovery before its original questions can be read.";
fn select_source(
    backend: &Backend,
    broker: &DirectChatBroker,
) -> Result<(
    codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode,
    ReadSource,
)> {
    use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
    // Native storage mode is selected before touching the legacy broker. No
    // missing history/cache condition can cause another source to be selected.
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    let source = match &mode {
        OrdinaryHistoryMode::Frozen { .. } => return Err(FROZEN_QUESTIONS.into()),
        OrdinaryHistoryMode::Activated { .. } => ReadSource::Archive,
        OrdinaryHistoryMode::Legacy => {
            let service = existing_service(broker)?;
            if !Arc::ptr_eq(&backend.service, &service.backend.service)
                || !Arc::ptr_eq(&backend.session, &service.backend.session)
                || !Arc::ptr_eq(&backend.blobs, &service.backend.blobs)
            {
                return Err("The original conversation reader is no longer current.".into());
            }
            ReadSource::Legacy(service)
        }
    };
    Ok((mode, source))
}
fn recheck_source(
    backend: &Backend,
    original: &codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode,
) -> Result<()> {
    if &backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?
        != original
    {
        return Err("Conversation storage changed while reading its original questions.".into());
    }
    Ok(())
}
pub(super) fn read_routed(
    backend: &Backend,
    broker: &DirectChatBroker,
    request: QuestionReadRequest,
) -> Result<QuestionGroup> {
    let (mode, source) = select_source(backend, broker)?;
    let result = match source {
        ReadSource::Archive => archived::read(backend, request),
        ReadSource::Legacy(service) => service.read_async_question(request),
    }?;
    recheck_source(backend, &mode)?;
    Ok(result)
}
pub(super) fn page_routed(
    backend: &Backend,
    broker: &DirectChatBroker,
    request: QuestionPageRequest,
) -> Result<QuestionPage> {
    let (mode, source) = select_source(backend, broker)?;
    let result = match source {
        ReadSource::Archive => archived::page(backend, request),
        ReadSource::Legacy(service) => service.async_question_page(request),
    }?;
    recheck_source(backend, &mode)?;
    Ok(result)
}
#[tauri::command]
pub async fn read_direct_chat_async_question(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: QuestionReadRequest,
) -> Result<QuestionGroup> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::from_runtime(&runtime)?;
        read_routed(&backend, &broker, request)
    })
    .await
    .map_err(|_| "Question validation was interrupted.")?
}
#[tauri::command]
pub async fn read_direct_chat_async_question_page(
    state: State<'_, DesktopState>,
    broker: State<'_, Arc<DirectChatBroker>>,
    request: QuestionPageRequest,
) -> Result<QuestionPage> {
    let runtime = state.startup.runtime()?;
    let broker = Arc::clone(broker.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::from_runtime(&runtime)?;
        page_routed(&backend, &broker, request)
    })
    .await
    .map_err(|_| "Question evidence could not be read.")?
}

#[cfg(test)]
pub(super) fn test_runtime(
    backend: &Backend,
    directory: &std::path::Path,
) -> Arc<Mutex<DesktopRuntime>> {
    // Idle read fixture only. No startup recovery/capture/ingestion job begins,
    // and the legacy test lease cannot create typed production lock custody.
    Arc::new(Mutex::new(DesktopRuntime {
        service: Arc::clone(&backend.service),
        execution_session: Arc::clone(&backend.session),
        blobs: Arc::clone(&backend.blobs),
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(crate::project_capture::CaptureState::default())),
        recovery: crate::recovery::RecoveryJob::new(),
        _inbox_owner: None,
        application_directory: directory.into(),
        workspace_root: backend.workspace_root.clone(),
        _application_ownership: None,
        _application_lock: backend._application_lock.try_clone().unwrap(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::{Actor, Command, Operation};
    use codeswitch_storage::Store;
    use serde_json::{json, Value};

    struct Fixture {
        temp: tempfile::TempDir,
        service: ChatService,
        project: String,
        conversation: String,
        turn: String,
        run: Uuid,
        root: PathBuf,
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
                        name: "Question evidence fixture".into(),
                        root_path: root.to_string_lossy().into(),
                    },
                })
                .unwrap()
                .project
                .unwrap()
                .id;
            let copy = coordinator
                .resolve_working_copy(&session, uuid(&project).unwrap(), "original")
                .unwrap();
            let service = ChatService::open(
                Backend {
                    service: coordinator,
                    session,
                    _application_lock: File::create(temp.path().join("lock")).unwrap().into(),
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
            let conversation = Uuid::new_v4().to_string();
            let turn = Uuid::new_v4().to_string();
            let native_session = NativeSession::new(
                "fixture-native-thread".into(),
                ChatProvider::Codex,
                &root,
                "synthetic-account".into(),
            )
            .unwrap();
            let c = Conversation {
                id: conversation.clone(),
                project_id: project.clone(),
                title: "Question fixture".into(),
                updated_at: now(),
                turns: vec![Turn {
                    id: turn.clone(),
                    command_id: Uuid::new_v4().to_string(),
                    prompt: "Ask a question".into(),
                    phase: Phase::Running,
                    events: vec![],
                    usage: None,
                    error: None,
                    requests: vec![],
                    message_events: BTreeMap::new(),
                    parallel_enabled: false,
                    working_copy_id: Some("original".into()),
                    selected_skill: None,
                    recall: None,
                    skill_delivery: None,
                    recall_manifest: None,
                    requested_settings: ModelSettings::default(),
                    launch_settings: ModelSettings::default(),
                    effective_model: None,
                    effective_effort: None,
                }],
                provider: ChatProvider::Codex,
                native_session: Some(native_session),
                working_copy: Some(copy.binding),
                working_copy_root: Some(root.clone()),
                checkpoint: None,
                legacy_history: None,
                settings: ModelSettings::default(),
            };
            {
                let mut inner = service.inner.lock().unwrap();
                inner.journal.conversations.push(c);
                service.save(&mut inner).unwrap();
            }
            Self {
                temp,
                service,
                project,
                conversation,
                turn,
                run: Uuid::new_v4(),
                root,
            }
        }
        fn append_question(&self, item: &str) {
            let retained: Value = serde_json::from_str(include_str!(
                "../../../../docs/fixtures/codex-async-question-frames-v1.json"
            ))
            .unwrap();
            let mut raw = retained[1]["frame"].clone();
            raw["params"]["threadId"] = json!("fixture-native-thread");
            raw["params"]["turnId"] = json!("fixture-native-turn");
            raw["params"]["item"]["id"] = json!(item);
            let text = raw["params"]["item"]["text"].as_str().unwrap().to_owned();
            // Use the real durable callback bridge: original staging, encrypted
            // raw blob and authenticated canonical delivery, not fabricated DTOs.
            self.service
                .retain_effect(
                    &self.conversation,
                    &self.turn,
                    self.run,
                    &Effect::ProtocolObservation {
                        source_event_id: Some(item.into()),
                        value: raw,
                    },
                )
                .unwrap();
            self.service
                .retain_effect(
                    &self.conversation,
                    &self.turn,
                    self.run,
                    &Effect::StreamMessage {
                        id: item.into(),
                        text: text.clone(),
                        complete: true,
                    },
                )
                .unwrap();
            self.service
                .update(&self.conversation, &self.turn, |turn| {
                    event(turn, DemoEventKind::Message, &text);
                    turn.message_events
                        .insert(item.into(), turn.events.last().unwrap().sequence);
                })
                .unwrap();
        }
        fn page(&self, after: Option<u64>, through: Option<u64>, limit: usize) -> QuestionPage {
            self.service
                .async_question_page(QuestionPageRequest {
                    project_id: self.project.clone(),
                    conversation_id: self.conversation.clone(),
                    after_revision: after,
                    through_revision: through,
                    limit,
                })
                .unwrap()
        }
        fn request(&self, group: &QuestionGroup) -> QuestionReadRequest {
            QuestionReadRequest {
                project_id: self.project.clone(),
                conversation_id: self.conversation.clone(),
                turn_id: self.turn.clone(),
                raw_evidence: group.raw_evidence.clone(),
                assistant_evidence: group.assistant_evidence.clone(),
                expected_identity: Some(group.identity.clone()),
            }
        }
        fn change(&self, change: impl FnOnce(&mut Conversation)) {
            let mut inner = self.service.inner.lock().unwrap();
            let c = inner
                .journal
                .conversations
                .iter_mut()
                .find(|c| c.id == self.conversation)
                .unwrap();
            change(c);
            self.service.save(&mut inner).unwrap();
        }
        fn lifecycle(&self, state: &str) {
            let store = Store::open(self.temp.path().join("state.db"), &[71; 32]).unwrap();
            store.commit_with_inventory(
                &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(uuid(&self.project).unwrap()),
                0,
                &Uuid::new_v4().to_string(),
                &json!({"schema_version":1,"project_id":self.project,"generation":1,"state":state}),
                &[],
                &[],
                &[],
                &codeswitch_storage::CommitInventory::project(&self.project.to_string(), 0)
            ).unwrap();
        }
    }

    #[test]
    fn authenticated_question_page_and_exact_read_leave_execution_and_history_unchanged() {
        let f = Fixture::new();
        f.append_question("original-question");
        let revision = f.service.inner.lock().unwrap().revision;
        let page = f.page(None, None, 16);
        assert_eq!(page.groups.len(), 1);
        assert_eq!(page.coverage, "exactDeliveredHistoricalQuestions");
        assert!(!page.execution_available);
        let group = &page.groups[0];
        assert_eq!(group.item_id, "original-question");
        assert_eq!(group.message_sequence, 1);
        assert_eq!(
            group.questions[0].options.as_ref().unwrap(),
            &vec!["Reviewed".to_string(), "Needs changes".to_string()]
        );
        assert!(!group.execution_available);
        assert_eq!(
            f.service
                .read_async_question(f.request(group))
                .unwrap()
                .identity,
            group.identity
        );
        assert_eq!(f.service.inner.lock().unwrap().revision, revision);
        assert!(f.service.inner.lock().unwrap().active.is_empty());
        assert_eq!(
            f.service
                .backend
                .service
                .chat_evidence_revision(
                    &f.service.backend.session,
                    uuid(&f.project).unwrap(),
                    uuid(&f.conversation).unwrap()
                )
                .unwrap(),
            2
        );
    }

    #[test]
    fn split_first_batch_pair_preserves_frozen_watermark_and_excludes_late_arrivals() {
        let f = Fixture::new();
        f.append_question("first-question");
        let first = f.page(None, None, 1);
        assert_eq!(first.next_revision, Some(1));
        assert_eq!(first.through_revision, Some(2));
        assert!(first.has_more);
        assert!(first.groups.is_empty());
        f.append_question("later-question");
        let second = f.page(first.next_revision, first.through_revision, 1);
        assert_eq!(second.next_revision, Some(2));
        assert_eq!(second.through_revision, Some(2));
        assert!(!second.has_more);
        assert_eq!(second.groups.len(), 1);
        assert_eq!(second.groups[0].item_id, "first-question");
        let current = f.page(None, None, 16);
        assert_eq!(current.groups.len(), 2);
        assert_eq!(current.groups[0].identity, second.groups[0].identity);
        assert_eq!(current.groups[1].item_id, "later-question");
    }

    #[test]
    fn question_identity_ignores_phase_and_unrelated_message_changes() {
        let f = Fixture::new();
        f.append_question("original-question");
        let group = f.page(None, None, 16).groups.remove(0);
        let owner = f
            .service
            .question_owner(&f.project, &f.conversation, &f.turn)
            .unwrap();
        f.change(|c| {
            c.title = "An updated title".into();
            c.native_session.as_mut().unwrap().model = Some("later-model-setting".into());
            c.turns[0].phase = Phase::Completed;
            event(
                &mut c.turns[0],
                DemoEventKind::Message,
                "An unrelated later message",
            );
            let sequence = c.turns[0].events.last().unwrap().sequence;
            c.turns[0]
                .message_events
                .insert("another-message".into(), sequence);
        });
        f.service
            .verify_question_owner(&owner, "original-question")
            .unwrap();
        assert_eq!(
            f.service
                .read_async_question(f.request(&group))
                .unwrap()
                .identity,
            group.identity
        );
        assert_eq!(f.page(None, None, 16).groups[0].identity, group.identity);
    }

    #[test]
    fn exact_question_read_rejects_other_scope_pair_and_expected_identity() {
        let f = Fixture::new();
        f.append_question("original-question");
        let group = f.page(None, None, 16).groups.remove(0);
        for variant in 0..8 {
            let mut request = f.request(&group);
            match variant {
                0 => request.project_id = Uuid::new_v4().to_string(),
                1 => request.conversation_id = Uuid::new_v4().to_string(),
                2 => request.turn_id = Uuid::new_v4().to_string(),
                3 => request.raw_evidence.project_id = Uuid::new_v4(),
                4 => request.assistant_evidence.event_id = Uuid::new_v4(),
                5 => std::mem::swap(&mut request.raw_evidence, &mut request.assistant_evidence),
                6 => request.expected_identity = Some("0".repeat(64)),
                _ => request.expected_identity = None,
            }
            assert!(
                f.service.read_async_question(request).is_err(),
                "variant {variant}"
            );
        }
    }

    #[test]
    fn changed_truncated_reassigned_or_pruned_target_never_reuses_its_question_identity() {
        for variant in 0..4 {
            let f = Fixture::new();
            f.append_question("original-question");
            let group = f.page(None, None, 16).groups.remove(0);
            let owner = f
                .service
                .question_owner(&f.project, &f.conversation, &f.turn)
                .unwrap();
            f.change(|c| {
                let turn = &mut c.turns[0];
                match variant {
                    0 => {
                        turn.events[0].text.truncate(10);
                    }
                    1 => {
                        turn.events.clear();
                    }
                    2 => {
                        turn.message_events.remove("original-question");
                    }
                    _ => {
                        let text = turn.events[0].text.clone();
                        event(turn, DemoEventKind::Message, &text);
                        turn.message_events.insert(
                            "original-question".into(),
                            turn.events.last().unwrap().sequence,
                        );
                    }
                }
            });
            assert!(
                f.service
                    .verify_question_owner(&owner, "original-question")
                    .is_err(),
                "owner variant {variant}"
            );
            assert!(
                f.service.read_async_question(f.request(&group)).is_err(),
                "read variant {variant}"
            );
            if variant < 3 {
                assert!(f.page(None, None, 16).groups.is_empty());
            }
        }
    }

    #[test]
    fn original_native_account_copy_and_request_identity_changes_invalidate_staged_reference() {
        for variant in 0..4 {
            let f = Fixture::new();
            f.append_question("original-question");
            let group = f.page(None, None, 16).groups.remove(0);
            f.change(|c| match variant {
                0 => c.native_session.as_mut().unwrap().account = "different-account".into(),
                1 => c.native_session.as_mut().unwrap().id = "another-native-thread".into(),
                2 => {
                    c.working_copy.as_mut().unwrap().root_generation = "different-generation".into()
                }
                _ => c.turns[0].command_id = Uuid::new_v4().to_string(),
            });
            assert!(
                f.service.read_async_question(f.request(&group)).is_err(),
                "variant {variant}"
            );
        }
    }

    #[test]
    fn original_folder_replacement_and_lifecycle_changes_fence_question_reads() {
        for variant in 0..4 {
            let f = Fixture::new();
            f.append_question("original-question");
            let group = f.page(None, None, 16).groups.remove(0);
            match variant {
                0 => {
                    std::fs::rename(&f.root, f.temp.path().join("original-root")).unwrap();
                    std::fs::create_dir(&f.root).unwrap();
                }
                1 => f.lifecycle("deleting"),
                2 => f.lifecycle("deleted"),
                _ => {
                    f.service
                        .backend
                        .service
                        .begin_execution_lifecycle()
                        .unwrap();
                }
            }
            assert!(
                f.service.read_async_question(f.request(&group)).is_err(),
                "variant {variant}"
            );
        }
    }

    #[test]
    fn readonly_question_lookup_does_not_open_an_absent_broker() {
        let broker = DirectChatBroker::default();
        assert!(existing_service(&broker).is_err());
        assert!(broker.service.lock().unwrap().is_none());
        assert!(broker.lifecycle.runs.lock().unwrap().is_empty());
    }

    #[test]
    fn legacy_route_uses_only_the_already_open_original_service() {
        let f = Fixture::new();
        f.append_question("original-question");
        let request = QuestionPageRequest {
            project_id: f.project.clone(),
            conversation_id: f.conversation.clone(),
            after_revision: None,
            through_revision: None,
            limit: 16,
        };
        let expected = f.page(None, None, 16).groups.remove(0);
        let read = f.request(&expected);
        let Fixture {
            service,
            temp: _files,
            ..
        } = f;
        let service = Arc::new(service);
        let broker = DirectChatBroker::default();
        *broker.service.lock().unwrap() = Some(Arc::clone(&service));
        let page = page_routed(&service.backend, &broker, request).unwrap();
        assert_eq!(page.groups.len(), 1);
        assert_eq!(page.groups[0].identity, expected.identity);
        assert_eq!(
            read_routed(&service.backend, &broker, read)
                .unwrap()
                .identity,
            expected.identity
        );
        assert!(Arc::ptr_eq(
            broker.service.lock().unwrap().as_ref().unwrap(),
            &service
        ));
    }

    #[test]
    fn legacy_route_cannot_adopt_another_backend_cached_service() {
        let f = Fixture::new();
        let other = Fixture::new();
        let Fixture {
            service,
            temp: _files,
            ..
        } = f;
        let broker = DirectChatBroker::default();
        *broker.service.lock().unwrap() = Some(Arc::new(service));
        assert!(
            matches!(select_source(&other.service.backend, &broker), Err(error) if error == "The original conversation reader is no longer current.")
        );
    }

    #[test]
    fn frozen_route_refuses_before_legacy_broker_and_mode_changes_refuse_results() {
        let f = Fixture::new();
        f.append_question("original-question");
        let group = f.page(None, None, 16).groups.remove(0);
        let read = f.request(&group);
        let request = QuestionPageRequest {
            project_id: f.project.clone(),
            conversation_id: f.conversation.clone(),
            after_revision: None,
            through_revision: None,
            limit: 16,
        };
        let store = Store::open(f.temp.path().join("state.db"), &[71; 32]).unwrap();
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(
                &gate,
                &"a".repeat(64),
                f.service.inner.lock().unwrap().revision,
            )
            .unwrap();
        drop(gate);
        let broker = DirectChatBroker::default();
        assert!(
            matches!(page_routed(&f.service.backend, &broker, request), Err(error) if error == FROZEN_QUESTIONS)
        );
        assert!(
            matches!(read_routed(&f.service.backend, &broker, read), Err(error) if error == FROZEN_QUESTIONS)
        );
        assert!(recheck_source(
            &f.service.backend,
            &codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Legacy
        )
        .is_err());
        assert!(broker.service.lock().unwrap().is_none());
        let Fixture {
            service,
            temp: files,
            ..
        } = f;
        let service = Arc::new(service);
        let runtime = test_runtime(&service.backend, files.path());
        let before = serde_json::to_value(&service.inner.lock().unwrap().journal).unwrap();
        *broker.service.lock().unwrap() = Some(Arc::clone(&service));
        assert!(broker.open(&runtime).is_err());
        assert!(Arc::ptr_eq(
            broker.service.lock().unwrap().as_ref().unwrap(),
            &service
        ));
        assert_eq!(
            serde_json::to_value(&service.inner.lock().unwrap().journal).unwrap(),
            before
        );
    }
}
