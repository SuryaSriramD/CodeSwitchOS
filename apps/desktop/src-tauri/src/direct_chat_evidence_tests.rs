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
        crate::startup::initialize_admission_fixture(&coordinator, &session);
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
            recall: None,
            skill_delivery: None,
            recall_manifest: None,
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
    let delivery = f
        .service
        .backend
        .service
        .chat_evidence_delivery(&f.service.backend.session, input_id(&t.command_id))
        .unwrap()
        .unwrap();
    assert!(!delivery.execution_available);
    let inner = f.service.inner.lock().unwrap();
    assert!(inner.active.is_empty());
    assert!(inner.evidence_identities.is_empty());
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
    f.service.retain_effect(&f.conversation.id,&t.id,uuid(&t.id).unwrap(),&Effect::ProtocolObservation {source_event_id:Some("native-item-7".into()),value:serde_json::json!({"method":"item/completed","params":{"item":{"id":"native-item-7","type":"commandExecution","aggregatedOutput":"fixture output"}}})}).unwrap();
    f.service
        .retain_effect(
            &f.conversation.id,
            &t.id,
            uuid(&t.id).unwrap(),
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

#[test]
fn historical_retry_does_not_borrow_replaced_session_or_effective_settings() {
    let mut f = Fixture::new();
    f.conversation.turns[0].requested_settings.model = Some("original-request".into());
    f.conversation.turns[0].requested_settings.effort = Some("low".into());
    f.conversation.turns[0].effective_model = Some("later-observation".into());
    f.conversation.turns[0].effective_effort = Some("high".into());
    f.conversation.native_session = Some(
        NativeSession::new(
            "replacement-session".into(),
            ChatProvider::Codex,
            &f._temp.path().join("project"),
            "fixture-account".into(),
        )
        .unwrap(),
    );
    let command = f.conversation.turns[0].command_id.clone();
    {
        let inner = f.service.inner.lock().unwrap();
        f.service
            .reconcile_accepted_input(&inner, &f.conversation, &command)
            .unwrap();
    }
    f.conversation.native_session.as_mut().unwrap().id = "another-session".into();
    {
        let inner = f.service.inner.lock().unwrap();
        f.service
            .reconcile_accepted_input(&inner, &f.conversation, &command)
            .unwrap();
    }
    let page = f.page();
    assert_eq!(page.batches.len(), 1);
    let event = &page.batches[0].events[0];
    assert_eq!(
        event.identity.turn_id,
        uuid(&f.conversation.turns[0].id).unwrap()
    );
    assert_eq!(
        event.identity.originating_request_id,
        uuid(&command).unwrap()
    );
    assert_eq!(
        event.identity.requested_model.as_deref(),
        Some("original-request")
    );
    assert_eq!(event.identity.requested_effort.as_deref(), Some("low"));
    assert!(event.identity.native_session_id.is_none());
    assert!(event.identity.account_binding.is_none());
    assert!(event.identity.runtime_version.is_none());
    assert!(event.identity.runtime_fingerprint.is_none());
    assert!(event.identity.admission_id.is_none());
    assert!(event.identity.run_id.is_none());
    assert!(event.identity.effective_model.is_none());
    assert!(event.identity.effective_effort.is_none());
    assert!(
        matches!(&event.data, ChatEvidenceData::UserMessage { text } if text == &f.conversation.turns[0].prompt)
    );
    assert!(matches!(&page.batches[0].events[1].data,
        ChatEvidenceData::ProviderObservation { name, summary }
        if name == "historicalAcceptedInput" && summary.contains("provenanceOmission")));
}

#[test]
fn session_pin_does_not_claim_measured_runtime_or_execution_admission() {
    let f = Fixture::new();
    let t = &f.conversation.turns[0];
    f.service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .push(f.conversation.clone());
    let session = NativeSession::new(
        "observed-session".into(),
        ChatProvider::Codex,
        &f._temp.path().join("project"),
        "fixture-account".into(),
    )
    .unwrap();
    assert_eq!(session.runtime_version, ChatProvider::Codex.version());
    let run_id = Uuid::new_v4();
    f.service
        .retain_effect(&f.conversation.id, &t.id, run_id, &Effect::Session(session))
        .unwrap();
    let page = f.page();
    let event = &page.batches[0].events[0];
    assert_eq!(
        event.identity.native_session_id.as_deref(),
        Some("observed-session")
    );
    assert_eq!(event.identity.run_id, Some(run_id));
    assert!(event.identity.runtime_version.is_none());
    assert!(event.identity.runtime_fingerprint.is_none());
    assert!(event.identity.account_binding.is_none());
    assert!(event.identity.admission_id.is_none());
    assert!(
        matches!(&event.data, ChatEvidenceData::ProviderObservation { summary, .. }
        if summary.contains("pinned adapter runtime") && summary.contains("actual runtime version unavailable"))
    );
}

impl Fixture {
    fn live_reply(&mut self, response: RequestReply) -> (ReplyRequest, Arc<AtomicBool>) {
        let request_id = Uuid::new_v4().to_string();
        let questions = match &response {
            RequestReply::Questions { answers } => answers
                .keys()
                .map(|id| codeswitch_providers::session::InputQuestion {
                    id: id.clone(),
                    header: "Fixture".into(),
                    question: "Choose a value".into(),
                    is_other: true,
                    is_secret: false,
                    options: None,
                })
                .collect(),
            _ => vec![],
        };
        let turn = &mut self.conversation.turns[0];
        turn.phase = Phase::Running;
        turn.requests.push(PendingRequest {
            id: request_id.clone(),
            kind: if questions.is_empty() {
                "command"
            } else {
                "questions"
            }
            .into(),
            text: "Native fixture request".into(),
            questions,
            state: RequestState::Awaiting,
            response: None,
            command_id: None,
        });
        let reply = ReplyRequest {
            project_id: self.conversation.project_id.clone(),
            conversation_id: self.conversation.id.clone(),
            turn_id: turn.id.clone(),
            request_id,
            command_id: Uuid::new_v4().to_string(),
            response,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let mut inner = self.service.inner.lock().unwrap();
        inner.journal.conversations.push(self.conversation.clone());
        inner
            .active
            .insert(reply.turn_id.clone(), Arc::clone(&stop));
        self.service.save(&mut inner).unwrap();
        (reply, stop)
    }
    fn persisted_turn(&self) -> Turn {
        let (_, value) = self
            .service
            .backend
            .service
            .read_direct_chat_journal(&self.service.backend.session)
            .unwrap()
            .unwrap();
        let journal: Journal = serde_json::from_value(value).unwrap();
        journal.conversations[0].turns[0].clone()
    }
}

#[test]
fn original_approval_receipt_precedes_transport_and_retry_does_not_rearm_it() {
    let mut f = Fixture::new();
    let (request, _) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::ApproveOnce,
    });
    f.service.reply(request.clone()).unwrap();
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Answered);
    let page = f.page();
    assert_eq!(page.batches.len(), 1);
    let event = &page.batches[0].events[0];
    assert_eq!(
        event.source_event_id.as_deref(),
        Some(request.request_id.as_str())
    );
    let ChatEvidenceData::ProviderObservation { name, summary } = &event.data else {
        panic!("reply evidence")
    };
    assert_eq!(name, "acceptedUserReply");
    let choice: serde_json::Value = serde_json::from_str(summary).unwrap();
    assert_eq!(choice["replyCommandId"], request.command_id);
    assert_eq!(choice["requestId"], request.request_id);
    assert_eq!(
        choice["response"],
        serde_json::to_value(&request.response).unwrap()
    );
    assert!(event.identity.native_session_id.is_none());
    assert!(event.identity.admission_id.is_none());
    assert_eq!(
        f.service
            .take_replies(&request.conversation_id, &request.turn_id)
            .unwrap(),
        vec![(request.request_id.clone(), request.response.clone())]
    );
    f.service.reply(request.clone()).unwrap();
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Writing);
    assert!(f
        .service
        .take_replies(&request.conversation_id, &request.turn_id)
        .unwrap()
        .is_empty());
    assert_eq!(f.page().batches.len(), 1);
    let mut changed = request;
    changed.response = RequestReply::Approval {
        decision: provider::ApprovalDecision::Decline,
    };
    assert!(f.service.reply(changed).is_err());
    assert_eq!(f.page().batches.len(), 1);
}

#[test]
fn exact_question_answers_survive_session_replacement_without_new_provenance() {
    let mut f = Fixture::new();
    let (request, _) = f.live_reply(RequestReply::Questions {
        answers: BTreeMap::from([
            ("database".into(), "SQLite".into()),
            ("region".into(), "local".into()),
        ]),
    });
    f.service.reply(request.clone()).unwrap();
    {
        let mut inner = f.service.inner.lock().unwrap();
        inner.journal.conversations[0].native_session = Some(
            NativeSession::new(
                "replacement-session".into(),
                ChatProvider::Codex,
                &f._temp.path().join("project"),
                "fixture-account".into(),
            )
            .unwrap(),
        );
        inner.journal.conversations[0].turns[0].effective_model = Some("later-model".into());
        f.service.save(&mut inner).unwrap();
    }
    f.service.reply(request.clone()).unwrap();
    let page = f.page();
    assert_eq!(page.batches.len(), 1);
    let event = &page.batches[0].events[0];
    assert!(event.identity.native_session_id.is_none());
    assert!(event.identity.effective_model.is_none());
    let ChatEvidenceData::ProviderObservation { summary, .. } = &event.data else {
        panic!("reply evidence")
    };
    let value: serde_json::Value = serde_json::from_str(summary).unwrap();
    assert_eq!(
        value["response"],
        serde_json::to_value(request.response).unwrap()
    );
}

#[test]
fn missing_legacy_reply_evidence_is_retained_before_transport() {
    let mut f = Fixture::new();
    let (request, _) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::Decline,
    });
    {
        let mut inner = f.service.inner.lock().unwrap();
        let target = &mut inner.journal.conversations[0].turns[0].requests[0];
        target.command_id = Some(request.command_id.clone());
        target.response = Some(request.response.clone());
        target.state = RequestState::Answered;
        f.service.save(&mut inner).unwrap();
    }
    assert!(f.page().batches.is_empty());
    assert_eq!(
        f.service
            .take_replies(&request.conversation_id, &request.turn_id)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(f.page().batches.len(), 1);
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Writing);
}

#[test]
fn failed_reply_evidence_never_publishes_an_answer_or_allows_transport() {
    let mut f = Fixture::new();
    let (request, stop) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::ApproveOnce,
    });
    f.service
        .fail_evidence_retention
        .store(true, Ordering::Release);
    assert!(f
        .service
        .reply(request.clone())
        .unwrap_err()
        .contains("Injected evidence"));
    assert!(stop.load(Ordering::Acquire));
    let inner = f.service.inner.lock().unwrap();
    assert!(inner.storage_failed);
    assert_eq!(
        inner.journal.conversations[0].turns[0].requests[0].state,
        RequestState::Awaiting
    );
    assert!(inner.journal.conversations[0].turns[0].requests[0]
        .response
        .is_none());
    drop(inner);
    assert!(f
        .service
        .take_replies(&request.conversation_id, &request.turn_id)
        .is_err());
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Awaiting);
    assert!(f.page().batches.is_empty());
}

#[test]
fn retained_reply_without_confirmed_journal_never_rearms_original_request() {
    let mut f = Fixture::new();
    let (request, stop) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::ApproveOnce,
    });
    let turn = &f.conversation.turns[0];
    f.service
        .retain_user_reply(&f.conversation, turn, &turn.requests[0], &request, false)
        .unwrap();
    assert!(f
        .service
        .reply(request.clone())
        .unwrap_err()
        .contains("requires recovery"));
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Awaiting);
    assert!(stop.load(Ordering::Acquire));
    assert!(f
        .service
        .take_replies(&request.conversation_id, &request.turn_id)
        .is_err());
    assert_eq!(f.page().batches.len(), 1);
}

#[test]
fn journal_conflict_after_reply_staging_retains_choice_without_ack_or_transport() {
    let mut f = Fixture::new();
    let (request, stop) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::ApproveOnce,
    });
    f.service.inner.lock().unwrap().revision += 1;
    assert!(f.service.reply(request.clone()).is_err());
    assert!(stop.load(Ordering::Acquire));
    let inner = f.service.inner.lock().unwrap();
    assert!(inner.storage_failed);
    assert_eq!(
        inner.journal.conversations[0].turns[0].requests[0].state,
        RequestState::Awaiting
    );
    drop(inner);
    assert_eq!(f.persisted_turn().requests[0].state, RequestState::Awaiting);
    assert_eq!(f.page().batches.len(), 1);
    assert!(f.service.reply(request.clone()).is_err());
    assert!(f
        .service
        .take_replies(&request.conversation_id, &request.turn_id)
        .is_err());
}

#[test]
fn failed_status_evidence_cannot_publish_completion_even_with_healthy_journal() {
    let mut f = Fixture::new();
    let (request, stop) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::Decline,
    });
    f.service
        .fail_evidence_retention
        .store(true, Ordering::Release);
    assert!(f
        .service
        .update(&request.conversation_id, &request.turn_id, |turn| {
            turn.phase = Phase::Completed;
        })
        .unwrap_err()
        .contains("Injected evidence"));
    assert!(stop.load(Ordering::Acquire));
    {
        let mut inner = f.service.inner.lock().unwrap();
        assert!(inner.storage_failed);
        assert_eq!(
            inner.journal.conversations[0].turns[0].phase,
            Phase::Running
        );
        // This independent successful write proves failure was confined to the
        // evidence path, and mirrors final cleanup's save without publishing the candidate.
        f.service.save(&mut inner).unwrap();
        let status = snapshot(
            &inner,
            &StatusRequest {
                project_id: request.project_id,
                conversation_id: Some(request.conversation_id),
                command_id: None,
                provider: ChatProvider::Codex,
            },
        )
        .unwrap();
        assert!(status.error.unwrap().contains("could not be saved"));
    }
    assert_eq!(f.persisted_turn().phase, Phase::Running);
    assert!(f.page().batches.is_empty());
}

#[test]
fn failed_status_journal_keeps_previous_visible_state_and_retains_candidate_evidence() {
    let mut f = Fixture::new();
    let (request, stop) = f.live_reply(RequestReply::Approval {
        decision: provider::ApprovalDecision::Decline,
    });
    f.service.inner.lock().unwrap().revision += 1;
    assert!(f
        .service
        .update(&request.conversation_id, &request.turn_id, |turn| {
            turn.phase = Phase::Completed;
        })
        .is_err());
    let inner = f.service.inner.lock().unwrap();
    assert!(inner.storage_failed);
    assert_eq!(
        inner.journal.conversations[0].turns[0].phase,
        Phase::Running
    );
    drop(inner);
    assert!(stop.load(Ordering::Acquire));
    assert_eq!(f.persisted_turn().phase, Phase::Running);
    assert_eq!(f.page().batches.len(), 1);
}

fn preflight_evidence_request(f: &Fixture) -> AppendChatEvidence {
    AppendChatEvidence {
        command_id: Uuid::new_v4(),
        expected_revision: 0,
        identity: identity(&f.conversation, &f.conversation.turns[0], None).unwrap(),
        observations: vec![observation(
            Uuid::new_v4(),
            ChatEvidenceData::ProviderObservation {
                name: "preflight-fixture".into(),
                summary: "Previously observed local evidence".into(),
            },
            None,
        )],
    }
}

#[test]
fn preflight_recovers_more_than_one_delivered_page_and_pending_later_evidence() {
    let f = Fixture::new();
    for _ in 0..17 {
        f.service
            .retain_chat_evidence(&preflight_evidence_request(&f))
            .unwrap();
    }
    let pending = preflight_evidence_request(&f);
    f.service
        .backend
        .service
        .stage_chat_evidence(&f.service.backend.session, &pending)
        .unwrap();
    assert_eq!(
        f.service
            .backend
            .service
            .chat_evidence_delivery(&f.service.backend.session, pending.command_id)
            .unwrap()
            .unwrap()
            .state,
        ChatEvidenceDeliveryState::Pending
    );
    f.service.recover_pending_chat_evidence().unwrap();
    assert_eq!(
        f.service
            .backend
            .service
            .chat_evidence_delivery(&f.service.backend.session, pending.command_id)
            .unwrap()
            .unwrap()
            .state,
        ChatEvidenceDeliveryState::Delivered
    );
    let complete = f
        .service
        .backend
        .service
        .recover_chat_evidence_step(&f.service.backend.session, &f.service.backend.blobs, 16)
        .unwrap();
    assert_eq!(complete.after_stage_revision, 18);
    assert!(complete.deliveries.is_empty());
    assert!(!complete.has_more);
    assert!(!complete.execution_available);
    assert!(f.service.inner.lock().unwrap().active.is_empty());
}

#[test]
fn shutdown_refuses_preflight_without_flushing_or_starting_provider_work() {
    let f = Fixture::new();
    let pending = preflight_evidence_request(&f);
    f.service
        .backend
        .service
        .stage_chat_evidence(&f.service.backend.session, &pending)
        .unwrap();
    f.service.lifecycle.closing.store(true, Ordering::Release);
    assert!(f
        .service
        .recover_pending_chat_evidence()
        .unwrap_err()
        .contains("closing"));
    assert_eq!(
        f.service
            .backend
            .service
            .chat_evidence_delivery(&f.service.backend.session, pending.command_id)
            .unwrap()
            .unwrap()
            .state,
        ChatEvidenceDeliveryState::Pending
    );
    assert!(f.service.inner.lock().unwrap().active.is_empty());
}

#[test]
fn command_status_classification_preserves_provider_values_without_promoting_unknown_checks() {
    let f = Fixture::new();
    let turn = &f.conversation.turns[0];
    let project = uuid(&f.conversation.project_id).unwrap();
    let coordinator = &f.service.backend.service;
    let session = &f.service.backend.session;
    let binding = coordinator
        .resolve_working_copy(session, project, "original")
        .unwrap()
        .binding;
    let writer = coordinator
        .reserve_working_copy_writer(session, &binding, uuid(&turn.id).unwrap())
        .unwrap();
    let run = coordinator
        .register_project_run(
            session,
            &writer,
            ProjectRunInput {
                conversation_id: f.conversation.id.clone(),
                task_id: None,
                parent_run_id: None,
                provider: codeswitch_orchestrator::Provider::Codex,
                objective: "Classify native command observations without launching a provider"
                    .into(),
                depends_on: vec![],
                parallel_enabled: false,
            },
        )
        .unwrap();
    assert!(coordinator.try_start_project_run(session, &run).unwrap());
    let manifest = coordinator
        .prepare_project_brief(session, &run, &turn.id)
        .unwrap()
        .manifest_id;
    f.service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .push(f.conversation.clone());
    for (index, (command, code, expected_kind, expected_label)) in [
        (
            "cargo test --lib",
            Some(0),
            ActivityKind::CheckResult,
            "Observed command exit: 0",
        ),
        (
            "cargo test --lib",
            Some(1),
            ActivityKind::CheckResult,
            "Observed command exit: 1",
        ),
        (
            "cargo test --lib",
            Some(143),
            ActivityKind::CheckResult,
            "Observed command exit: 143",
        ),
        (
            "cargo test --lib",
            Some(-1),
            ActivityKind::Progress,
            "Provider reported command status: -1; command exit is unconfirmed.",
        ),
        (
            "cargo test --lib",
            Some(-15),
            ActivityKind::Progress,
            "Provider reported command status: -15; command exit is unconfirmed.",
        ),
        (
            "cargo test --lib",
            None,
            ActivityKind::Progress,
            "Command exit is unconfirmed; the provider supplied no exit code.",
        ),
        (
            "echo 'tests passed'",
            Some(0),
            ActivityKind::Progress,
            "Observed command exit: 0",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let output = format!("STATUS_CLASSIFICATION_FIXTURE_{index}");
        f.service
            .record_effect(
                &f.conversation.id,
                &turn.id,
                &run,
                manifest,
                Effect::CommandCompleted {
                    command: command.into(),
                    output: output.clone(),
                    exit_code: code,
                },
            )
            .unwrap();
        let inner = f.service.inner.lock().unwrap();
        let event = inner.journal.conversations[0].turns[0]
            .events
            .last()
            .unwrap();
        assert_eq!(event.kind, DemoEventKind::Command);
        assert_eq!(event.text, format!("{expected_label}\n{command}\n{output}"));
        drop(inner);
        let activity = coordinator.project_activity(session, project).unwrap();
        let activity_event = activity
            .events
            .iter()
            .find(|event| event.text.contains(&output))
            .unwrap();
        assert_eq!(activity_event.kind, expected_kind);
        if code.is_none_or(|value| value < 0) {
            assert!(!activity_event.text.contains("Observed command exit"));
        }
        let evidence = f.page();
        let retained = &evidence.batches.last().unwrap().events[0];
        assert!(matches!(
            &retained.data,
            ChatEvidenceData::ProviderCommandResult { command: recorded_command, output: recorded_output, exit_code }
                if recorded_command == command && recorded_output == &output
                    && *exit_code == code.map(|value| value as i32)
        ));
        assert_eq!(retained.identity.run_id, Some(run.run_id));
        // Publishing either an observed outcome or an unknown status cannot
        // settle the current writer or admit a replacement execution owner.
        assert!(coordinator
            .reserve_working_copy_writer(session, &binding, Uuid::new_v4())
            .is_err());
        writer.verify().unwrap();
    }
    coordinator
        .finish_project_run(
            session,
            &run,
            RunOutcome::Completed,
            "Evidence-only classification fixture finished; no process launched",
        )
        .unwrap();
    coordinator
        .finish_direct_chat_writer(session, &writer, true)
        .unwrap();
}
