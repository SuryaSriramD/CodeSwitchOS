//! Joined read tests use actual encrypted storage, activation and ordered
//! evidence delivery. The activation callback is a fixture stub, not production
//! owner/quiescence qualification. No provider or account operation is run.
use super::*;
use codeswitch_orchestrator::{
    chat_evidence::{
        AppendChatEvidence, ChatEvidenceData, ChatEvidenceIdentity, ChatObservationInput,
        RawChatEvidenceInput,
    },
    chat_evidence_outbox::ChatEvidenceDeliveryState,
    Actor, Command, Operation,
};
use codeswitch_storage::{
    ordinary_archive::{
        ActiveTurnRecord, ArchiveNativeSession, ArchivePhase, ArchiveProvider, ArchiveRecordChange,
        CatalogMetadata, IndexedConversationRecord, IndexedTurnRecord, ProtectedRequestRecord,
        RequestIdentity, RequestProvenance, INDEXED_RECORD_FORMAT,
    },
    BlobRef, CommitInventory, InventoryAttribution, InventoryOwnership, ProjectionGuard,
    ProjectionUpdate, RequestClaimInspection, RequestClaimSpec,
};
use serde_json::json;

const KEY: [u8; 32] = [71; 32];
const ITEM: &str = "archived-original-question";
const THREAD: &str = "fixture-native-thread";

pub(super) struct Fixture {
    pub(super) chat: ChatService,
    pub(super) identity: RequestIdentity,
    store: Store,
    database: PathBuf,
    original: Conversation,
    turn_blob: BlobRef,
    temp: tempfile::TempDir,
}
impl Fixture {
    pub(super) fn new() -> Self {
        Self::with_provider_requests(vec![])
    }
    pub(super) fn with_provider_current() -> Self {
        Self::with_provider_requests_and_current(vec![], true)
    }
    fn with_provider_requests(requests: Vec<PendingRequest>) -> Self {
        Self::with_provider_requests_and_current(requests, false)
    }
    fn with_provider_requests_and_current(
        requests: Vec<PendingRequest>,
        current_provider: bool,
    ) -> Self {
        use std::os::unix::fs::PermissionsExt;
        let temp = tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let native = current_provider
            .then(|| crate::runtime_policy_fixture::provider_current_backend(temp.path(), &KEY));
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let database = temp.path().join(if current_provider {
            "projects.db"
        } else {
            "state.db"
        });
        let (service, session, blobs, application_lock, workspace_root) =
            if let Some(native) = native {
                (
                    native.service,
                    native.session,
                    native.blobs,
                    native._application_lock,
                    native.workspace_root,
                )
            } else {
                let service = Arc::new(CoordinatorService::new(
                    Store::open(&database, &KEY).unwrap(),
                ));
                let session = Arc::new(service.begin_execution_lifecycle().unwrap());
                let blobs = Arc::new(
                    codeswitch_storage::BlobStore::open(temp.path().join("blobs"), &KEY).unwrap(),
                );
                (
                    service,
                    session,
                    blobs,
                    File::create(temp.path().join("lock")).unwrap().into(),
                    temp.path().join("workspaces"),
                )
            };
        let project: Uuid = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Joined archive read fixture".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap()
            .project
            .unwrap()
            .id
            .parse()
            .unwrap();
        let copy = service
            .resolve_working_copy(&session, project, "original")
            .unwrap();
        // A second Store handle is setup-only; no guard spans a service read.
        let store = Store::open(&database, &KEY).unwrap();
        let native = activate_empty(&store);
        let gate = store.dispatch_guard().unwrap();
        let intent = store
            .mint_native_archive_conversation_request(&gate, &native, project, Uuid::new_v4())
            .unwrap();
        let identity = RequestIdentity {
            request_id: intent.request_id(),
            project_id: project,
            conversation_id: intent.conversation_id(),
            turn_id: intent.turn_id(),
            descriptor_digest: "c".repeat(64),
        };
        let retained: Value = serde_json::from_str(include_str!(
            "../../../../docs/fixtures/codex-async-question-frames-v1.json"
        ))
        .unwrap();
        let mut raw = retained[1]["frame"].clone();
        raw["params"]["threadId"] = json!(THREAD);
        raw["params"]["turnId"] = json!("fixture-native-turn");
        raw["params"]["item"]["id"] = json!(ITEM);
        let text = raw["params"]["item"]["text"].as_str().unwrap().to_owned();
        let turn = Turn {
            id: identity.turn_id.to_string(),
            command_id: identity.request_id.to_string(),
            prompt: "Ask a question".into(),
            phase: Phase::Completed,
            events: vec![DemoEvent {
                sequence: 1,
                kind: DemoEventKind::Message,
                text: text.clone(),
            }],
            usage: None,
            error: None,
            requests,
            message_events: [(ITEM.into(), 1)].into(),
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
        };
        let original = Conversation {
            id: identity.conversation_id.to_string(),
            project_id: project.to_string(),
            title: "Archived question".into(),
            updated_at: 1,
            turns: vec![turn.clone()],
            provider: ChatProvider::Codex,
            native_session: Some(
                NativeSession::new(
                    THREAD.into(),
                    ChatProvider::Codex,
                    &root,
                    "synthetic-account".into(),
                )
                .unwrap(),
            ),
            working_copy: Some(copy.binding),
            working_copy_root: Some(root),
            checkpoint: None,
            legacy_history: None,
            settings: ModelSettings::default(),
        };
        let mut header = serde_json::to_value(&original).unwrap();
        header.as_object_mut().unwrap().remove("turns");
        let header_blob = blobs.put(&bytes(&header).unwrap()).unwrap();
        let turn_blob = blobs
            .put(&bytes(&serde_json::to_value(&turn).unwrap()).unwrap())
            .unwrap();
        // A fresh request is initially open. Complete it through the real
        // original-request update path; a terminal display never settles its
        // independent native ownership pointer.
        let mut queued = turn.clone();
        queued.phase = Phase::Queued;
        queued.requests.clear();
        queued.events.clear();
        queued.message_events.clear();
        let queued_blob = blobs
            .put(&bytes(&serde_json::to_value(&queued).unwrap()).unwrap())
            .unwrap();
        let RequestClaimInspection::UnusedAtRoot { revision, .. } = store
            .inspect_request_claim(project, identity.request_id)
            .unwrap()
        else {
            panic!("new fixture request is occupied")
        };
        let claim = RequestClaimSpec {
            epoch: native.epoch(),
            expected_root_revision: revision,
            request_id: identity.request_id,
            project_id: project,
            conversation_id: identity.conversation_id,
            turn_id: identity.turn_id,
            descriptor_digest: identity.descriptor_digest.clone(),
            lifecycle_guard: ProjectionGuard {
                key: codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(project),
                expected_revision: 0,
            },
        };
        let changes = [
            ArchiveRecordChange::Conversation {
                expected_revision: 0,
                record: IndexedConversationRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: project,
                    conversation_id: identity.conversation_id,
                    body: header_blob,
                    catalog: CatalogMetadata {
                        title: original.title.clone(),
                        provider: ArchiveProvider::Codex,
                        updated_at: 1,
                        phase: Some(ArchivePhase::Queued),
                        needs_attention: false,
                    },
                    last_turn_ordinal: 1,
                    first_turn: Some(identity.clone()),
                    closed_through_ordinal: 0,
                    redaction_generation: 1,
                },
            },
            ArchiveRecordChange::Turn {
                expected_revision: 0,
                record: IndexedTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    identity: identity.clone(),
                    body: queued_blob,
                    ordinal: 1,
                    closed: false,
                },
            },
            // Terminal display phase deliberately does not clear native ownership.
            ArchiveRecordChange::ActiveTurn {
                expected_revision: 0,
                record: ActiveTurnRecord {
                    format: INDEXED_RECORD_FORMAT,
                    project_id: project,
                    conversation_id: identity.conversation_id,
                    identity: Some(identity.clone()),
                },
            },
        ];
        let protected = ProtectedRequestRecord {
            format: 1,
            identity: identity.clone(),
            provenance: RequestProvenance::Live,
            publication_digest: None,
        };
        store
            .publish_prepared_archive_request(
                &gate,
                &blobs,
                intent,
                &claim,
                &protected,
                &changes,
                &[],
            )
            .unwrap();
        let completed = changes
            .iter()
            .filter_map(|change| match change {
                ArchiveRecordChange::Conversation { record, .. } => {
                    let mut record = record.clone();
                    record.catalog.phase = Some(ArchivePhase::Completed);
                    record.closed_through_ordinal = 1;
                    Some(ArchiveRecordChange::Conversation {
                        expected_revision: 1,
                        record,
                    })
                }
                ArchiveRecordChange::Turn { record, .. } => {
                    let mut record = record.clone();
                    record.body = turn_blob.clone();
                    record.closed = true;
                    Some(ArchiveRecordChange::Turn {
                        expected_revision: 1,
                        record,
                    })
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        store
            .publish_archive_update(
                &gate,
                &blobs,
                Uuid::new_v4(),
                identity.request_id,
                identity.project_id,
                &completed,
                &[],
            )
            .unwrap();
        drop(gate);
        let backend = Backend {
            service,
            session,
            _application_lock: application_lock,
            workspace_root,
            blobs,
        };
        let pending_publications = pending::PendingPublications::new(&backend).unwrap();
        let storage_source = super::service::StorageSource::Archive(
            backend
                .service
                .ordinary_history_mode(&backend.session)
                .unwrap(),
        );
        let chat = ChatService {
            storage_source,
            backend,
            pending_publications: Arc::new(Mutex::new(pending_publications)),
            _publication_owner: crate::native_activity::archive_publications::Owner::fixture(),
            archive_runtime: Mutex::new(None),
            tools: Tools {
                codex: None,
                git: None,
                home: temp.path().into(),
                path: "/usr/bin:/bin".into(),
                timeout: Duration::from_secs(1),
            },
            // Actual archived methods must work with an empty legacy cache.
            inner: Mutex::new(Inner {
                revision: 0,
                journal: Journal::default(),
                runtime: BTreeMap::new(),
                inspected: BTreeMap::new(),
                active: BTreeMap::new(),
                storage_failed: false,
                evidence_identities: BTreeMap::new(),
            }),
            inspection: Mutex::new(()),
            model_cache: Mutex::new(models::ModelCache::default()),
            lifecycle: Arc::default(),
            fail_evidence_retention: AtomicBool::new(false),
        };
        let f = Self {
            chat,
            identity,
            store,
            database,
            original,
            turn_blob,
            temp,
        };
        f.deliver_question(raw, text);
        if current_provider {
            let backend = &f.chat.backend;
            crate::runtime_policy_fixture::warm_provider_current(
                &backend.service,
                &backend.session,
                &backend._application_lock,
            );
        }
        f
    }
    /// Actual native request/append and desktop DTO encoding, with fixture-only
    /// activation. No provider, writer reservation or inference is performed.
    pub(super) fn seed_catalogue_conversation(
        &self,
        title: &str,
        provider: ChatProvider,
        updated_at: u64,
    ) -> RequestIdentity {
        let backend = &self.chat.backend;
        let native = backend
            .service
            .mint_ordinary_history_request(&backend.session, self.identity.project_id, None)
            .unwrap();
        let mut header = self.original.clone();
        header.id = native.conversation_id().to_string();
        header.title = title.into();
        header.updated_at = updated_at;
        header.provider = provider;
        header.native_session = None;
        header.turns.clear();
        let mut turn = self.original.turns[0].clone();
        turn.id = native.turn_id().to_string();
        turn.command_id = native.request_id().to_string();
        turn.phase = Phase::Queued;
        turn.events.clear();
        turn.message_events.clear();
        let input = SendRequest {
            settings: None,
            project_id: self.identity.project_id.to_string(),
            conversation_id: None,
            command_id: native.request_id().to_string(),
            prompt: turn.prompt.clone(),
            provider,
            parallel_enabled: false,
            working_copy_id: Some("original".into()),
            selected_skill: None,
            recall: None,
        };
        let mut prepared = append::prepare(
            &backend.service,
            &backend.session,
            &backend.blobs,
            native,
            append::AppendInput {
                original: &input,
                working_copy: header.working_copy.as_ref().unwrap(),
                working_copy_root: header.working_copy_root.as_deref().unwrap(),
                header: &header,
                turn: &turn,
            },
        )
        .unwrap();
        let identity = prepared.identity().clone();
        assert!(matches!(
            backend
                .service
                .publish_ordinary_history_append(&backend.session, &mut prepared,)
                .unwrap(),
            codeswitch_storage::RequestClaimCommit::Fresh { .. }
        ));
        identity
    }
    fn deliver_question(&self, raw: Value, text: String) {
        let native = ChatEvidenceIdentity {
            project_id: self.identity.project_id,
            conversation_id: self.identity.conversation_id,
            turn_id: self.identity.turn_id,
            originating_request_id: self.identity.request_id,
            run_id: Some(Uuid::new_v4()),
            provider: codeswitch_orchestrator::Provider::Codex,
            native_session_id: Some(THREAD.into()),
            account_binding: None,
            runtime_version: None,
            runtime_fingerprint: None,
            requested_model: None,
            effective_model: None,
            requested_effort: None,
            effective_effort: None,
            admission_id: None,
        };
        let pair = [
            (
                ChatEvidenceData::ProviderObservation {
                    name: "providerProtocol".into(),
                    summary: "item/completed".into(),
                },
                RawChatEvidenceInput::Captured {
                    value: raw,
                    pre_redacted: false,
                },
            ),
            (
                ChatEvidenceData::AssistantMessage {
                    text,
                    complete: true,
                },
                RawChatEvidenceInput::Omitted {
                    reason: "normalized assistant observation".into(),
                },
            ),
        ];
        for (revision, (data, raw)) in pair.into_iter().enumerate() {
            let descriptor = AppendChatEvidence {
                command_id: Uuid::new_v4(),
                expected_revision: revision as u64,
                identity: native.clone(),
                observations: vec![ChatObservationInput {
                    event_id: Uuid::new_v4(),
                    source_event_id: Some(ITEM.into()),
                    data,
                    normalized_pre_redacted: false,
                    raw,
                }],
            };
            let b = &self.chat.backend;
            b.service
                .stage_chat_evidence(&b.session, &descriptor)
                .unwrap();
            assert_eq!(
                b.service
                    .flush_chat_evidence(&b.session, &b.blobs, descriptor.command_id)
                    .unwrap()
                    .state,
                ChatEvidenceDeliveryState::Delivered
            );
        }
    }
    /// Drop the setup ChatService/cache completely; retain only actual native
    /// read dependencies and the temporary files for the production route tests.
    pub(super) fn into_backend(self) -> (Backend, tempfile::TempDir) {
        (self.chat.backend, self.temp)
    }
    pub(super) fn into_cached(self) -> (Arc<ChatService>, tempfile::TempDir) {
        (Arc::new(self.chat), self.temp)
    }
    pub(super) fn page_request(&self) -> async_questions::QuestionPageRequest {
        async_questions::QuestionPageRequest {
            project_id: self.identity.project_id.to_string(),
            conversation_id: self.identity.conversation_id.to_string(),
            after_revision: None,
            through_revision: None,
            limit: 16,
        }
    }
    pub(super) fn read_request(
        &self,
        group: &async_questions::QuestionGroup,
    ) -> async_questions::QuestionReadRequest {
        async_questions::QuestionReadRequest {
            project_id: self.identity.project_id.to_string(),
            conversation_id: self.identity.conversation_id.to_string(),
            turn_id: self.identity.turn_id.to_string(),
            raw_evidence: group.raw_evidence.clone(),
            assistant_evidence: group.assistant_evidence.clone(),
            expected_identity: Some(group.identity.clone()),
        }
    }
    pub(super) fn status_request(&self, selected: bool) -> StatusRequest {
        StatusRequest {
            project_id: self.identity.project_id.to_string(),
            conversation_id: selected.then(|| self.identity.conversation_id.to_string()),
            command_id: Some(self.identity.request_id.to_string()),
            provider: ChatProvider::Codex,
        }
    }
    pub(super) fn database_path(&self) -> &std::path::Path {
        &self.database
    }
    pub(super) fn remove_exact_projection(&self, key: &str) {
        let connection = rusqlite::Connection::open(self.database_path()).unwrap();
        connection
            .pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        // Deliberate corruption of this disposable fixture only. Keep the
        // authenticated originals/inventory as independent retained evidence.
        connection
            .pragma_update(None, "foreign_keys", false)
            .unwrap();
        assert_eq!(
            connection
                .execute("DELETE FROM projections WHERE projection_key=?1", [key])
                .unwrap(),
            1
        );
    }
    pub(super) fn remove_active_and_latest_discovery(&self) {
        let connection = rusqlite::Connection::open(self.database_path()).unwrap();
        connection
            .pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
            .execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [format!(
                    "ordinary.archive.v1.active.{}.{}",
                    self.identity.project_id, self.identity.conversation_id
                )],
            )
            .unwrap();
        connection
            .execute("DELETE FROM ordinary_archive_turns", [])
            .unwrap();
    }
    pub(super) fn remove_original_body(&self) {
        std::fs::remove_file(
            self.temp
                .path()
                .join("blobs")
                .join(format!("{}.blob", self.turn_blob.hash)),
        )
        .unwrap();
    }
    pub(super) fn retain_legacy_fallback(&self, corrupt: bool) {
        let mut copy = self.original.clone();
        if corrupt {
            copy.turns[0].events[0].text = "Stale legacy message must not be selected".into();
        }
        self.chat.inner.lock().unwrap().journal.conversations = vec![copy];
    }
    /// Seed only a historical evaluation ledger, then use the real historical
    /// getter. This is deliberately not a prepared/admissible learning candidate
    /// and never constructs a grant capability from public UUID fields.
    pub(super) fn historical_evaluation(
        &self,
        change: impl FnOnce(&mut Value),
    ) -> (
        codeswitch_orchestrator::learning_evaluation::EvaluationRunGrant,
        codeswitch_orchestrator::learning_evaluation::LearningEvaluationView,
    ) {
        use codeswitch_orchestrator::learning_evaluation::{EvaluationArm, LearningEvaluationView};
        let evaluation = Uuid::new_v4();
        let mut view = json!({
            "id":evaluation, "projectId":self.identity.project_id,
            "candidate":{"projectId":self.identity.project_id,"proposalId":Uuid::new_v4(),"version":1,"candidateDigest":"d".repeat(64)},
            "title":"Historical fixture only", "objective":self.original.turns[0].prompt,
            "provider":"codex", "reviewDigest":"e".repeat(64), "baselineDigest":"f".repeat(64),
            "frozenContextDigest":"b".repeat(64), "baselineContext":"", "candidateContext":"",
            "checks":[], "arms":[
                {"arm":"baseline","runId":self.identity.turn_id,"commandId":self.identity.request_id,
                 "workingCopy":self.original.working_copy,"phase":"running","runtime":null,"model":null,"output":"","outputDigest":null,"checks":[]},
                {"arm":"candidate","runId":Uuid::new_v4(),"commandId":Uuid::new_v4(),
                 "workingCopy":self.original.working_copy,"phase":"prepared","runtime":null,"model":null,"output":"","outputDigest":null,"checks":[]}
            ], "phase":"running", "message":"Original historical fixture"
        });
        change(&mut view);
        let parsed: LearningEvaluationView = serde_json::from_value(view.clone()).unwrap();
        // Real project creation already retained an authenticated empty selection.
        // Append this explicitly synthetic historical fixture; never replace or
        // reinitialize the fresh project original at revision zero.
        let gate = self.store.dispatch_guard().unwrap();
        let prior = self
            .store
            .read_learning_evaluation_projection_with_dispatch(&gate, self.identity.project_id)
            .unwrap()
            .unwrap();
        assert_eq!(prior.revision, 1);
        assert_eq!(prior.value["records"], json!([]));
        assert!(prior.value["active"].is_null());
        drop(gate);
        let ledger = json!({"revision":prior.revision + 1,"records":[{
            "view":view,"active_before":null,"checks":[],"claimed":[true,false],
            "core_instance":self.chat.backend.session.instance(),
            "core_generation":self.chat.backend.session.generation(),
            "original":self.original.working_copy,"outputs":[null,null]
        }],"active":null,"previous":[]});
        self.store
            .commit(
                &format!(
                    "project.learning-evaluations.v1.{}",
                    self.identity.project_id
                ),
                prior.revision,
                &Uuid::new_v4().to_string(),
                &ledger,
                &[],
            )
            .unwrap();
        let grant = self
            .chat
            .backend
            .service
            .evaluation_run_grant(
                &self.chat.backend.session,
                self.identity.project_id,
                evaluation,
                EvaluationArm::Baseline,
            )
            .unwrap();
        (grant, parsed)
    }
    pub(super) fn evaluation_ledger(&self) -> Value {
        self.store
            .load_projection(&format!(
                "project.learning-evaluations.v1.{}",
                self.identity.project_id
            ))
            .unwrap()
            .unwrap()
            .value
    }
    pub(super) fn revoke_lifecycle(&self) {
        self.store.commit_with_inventory(
            &codeswitch_orchestrator::project_lifecycle::project_lifecycle_key(self.identity.project_id), 0, &Uuid::new_v4().to_string(),
            &json!({"schema_version":1,"project_id":self.identity.project_id,"generation":1,"state":"deleting"}),
            &[], &[], &[], &CommitInventory::project(&self.identity.project_id.to_string(), 0),
        ).unwrap();
    }
}

fn activate_empty(store: &Store) -> ArchiveNativeSession {
    {
        let gate = store.dispatch_guard().unwrap();
        store
            .begin_archive_migration(&gate, &"a".repeat(64), 0)
            .unwrap();
    }
    let attribution = InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let registry =
        json!({"revision":1,"limit":3,"order":0,"last_project":null,"runs":{},"projects":{}});
    let digest = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&registry).unwrap())
    );
    store
        .commit_with_inventory(
            "project.activity.commit-head.v1",
            0,
            "joined-read-fixture-activity",
            &json!({"registryRevision":1,"registrySha256":digest,"eventCount":0}),
            &[],
            &[ProjectionUpdate {
                key: "project.activity.registry.v1".into(),
                expected_revision: 0,
                value: registry,
            }],
            &[],
            &CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                companions: [("project.activity.registry.v1".into(), attribution)].into(),
                events: vec![],
            },
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    while !store
        .archive_identity_migration_progress(&gate)
        .unwrap()
        .identity_scan_complete
    {
        store.step_archive_migration_identities(&gate).unwrap();
    }
    assert!(store
        .prepare_next_archive_body_item(&gate)
        .unwrap()
        .is_none());
    while !store
        .archive_migration_source_validation_progress(&gate)
        .unwrap()
        .sources_complete
    {
        store
            .step_archive_migration_source_validation(&gate)
            .unwrap();
    }
    while !store
        .step_archive_blocker_accounting(&gate)
        .unwrap()
        .complete
    {}
    let writers = store.observe_direct_chat_writer_keys(&gate).unwrap();
    let activity = store
        .authenticated_projection_from_latest_primary_with_dispatch(
            &gate,
            "project.activity.commit-head.v1",
            "project.activity.registry.v1",
        )
        .unwrap();
    let mut scan = store
        .begin_archive_activation_scan(&gate, &writers, Some(&activity))
        .unwrap();
    while !store
        .step_archive_activation_scan(&gate, &mut scan)
        .unwrap()
        .complete
    {}
    let ready = store
        .finish_archive_activation_scan(&gate, scan, &writers, Some(&activity))
        .unwrap();
    store
        .activate_ordinary_archive(
            &gate,
            &ready,
            &writers,
            Some(&activity),
            &[],
            |_, _, _, _| Ok(()),
        )
        .unwrap()
}

#[path = "direct_chat_archive_auxiliary_joined_tests.rs"]
mod auxiliary_joined_tests;

#[path = "direct_chat_evaluation_controls_joined_tests.rs"]
mod evaluation_controls_joined_tests;

#[path = "direct_chat_checkpoint_search_joined_tests.rs"]
mod checkpoint_search_tests;

#[path = "direct_chat_archive_submit_recovery_tests.rs"]
mod submit_recovery_tests;

#[path = "direct_chat_archive_service_tests.rs"]
mod service_tests;

#[path = "direct_chat_archive_auxiliary_read_tests.rs"]
mod auxiliary_read_tests;
