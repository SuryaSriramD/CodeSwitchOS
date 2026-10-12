use super::*;
fn binding() -> WorkingCopyBinding {
    WorkingCopyBinding {
        project_id: Uuid::new_v4(),
        working_copy_id: "original".into(),
        root_generation: "fixture-root".into(),
    }
}
#[test]
fn cleanup_and_stopped_labels_never_become_global_settlement() {
    let copy = binding();
    for scope in [SettlementScope::Unknown, SettlementScope::ProcessGroupOnly] {
        let receipt = SourceSettlement {
            scope,
            launched: true,
            submitted: true,
            failure_class: None,
            settled: true,
            run_id: Uuid::new_v4().to_string(),
            working_copy: copy.clone(),
        };
        assert!(!receipt.allows_handoff());
    }
    let receipt = SourceSettlement {
        scope: SettlementScope::NoSubmission,
        launched: false,
        submitted: false,
        failure_class: None,
        settled: false,
        run_id: Uuid::new_v4().to_string(),
        working_copy: copy,
    };
    assert!(!receipt.allows_handoff());
}
#[test]
fn no_runtime_start_is_the_only_current_safe_receipt_class() {
    let receipt = SourceSettlement {
        scope: SettlementScope::NoSubmission,
        launched: false,
        submitted: false,
        failure_class: None,
        settled: true,
        run_id: Uuid::new_v4().to_string(),
        working_copy: binding(),
    };
    assert!(receipt.allows_handoff());
}
#[test]
fn failover_defaults_off_with_one_attempt() {
    let policy = FailoverPolicy::default();
    assert!(!policy.enabled);
    assert_eq!(policy.revision, 0);
    assert_eq!(policy.max_automatic_attempts, 1);
}
#[test]
fn snapshot_tools_cannot_read_live_parent_paths() {
    let root = tempfile::tempdir().unwrap();
    let repository = git2::Repository::init(root.path()).unwrap();
    std::fs::write(root.path().join("answer.txt"), "captured\n").unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(std::path::Path::new("answer.txt")).unwrap();
    index.write().unwrap();
    let tree_id = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_id).unwrap();
    let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository
        .commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
        .unwrap();
    let baseline = capture_baseline(root.path(), limits()).unwrap();
    std::fs::write(root.path().join("answer.txt"), "later\n").unwrap();
    assert_eq!(
        baseline.snapshot().read_captured_file("answer.txt"),
        Some(b"captured\n".as_slice())
    );
    assert!(baseline
        .snapshot()
        .read_captured_file("../answer.txt")
        .is_none());
    assert!(baseline.verify_source().is_err());
}
#[test]
fn credentials_have_no_model_snapshot_read_path() {
    for path in [
        ".env",
        "auth.json",
        "config/.env.production",
        "nested/id_rsa",
        "key.pem",
    ] {
        assert!(credential_path(path));
    }
    assert!(!credential_path(".env.example"));
    assert!(!credential_path("src/main.rs"));
}
#[test]
fn legacy_checkpoint_deserializes_without_verified_authority() {
    let checkpoint:ContinuationCheckpoint=serde_json::from_value(serde_json::json!({"commandId":Uuid::new_v4(),"sourceConversationId":Uuid::new_v4(),"sourceProvider":"codex","sourceUpdatedAt":1,"targetProvider":"claude","content":"old reference","digest":"old","omittedTurns":0})).unwrap();
    assert_eq!(checkpoint.schema_version, 0);
    assert!(checkpoint.handoff_id.is_none());
    assert!(checkpoint.verified_account.is_none());
}

#[test]
fn unavailable_policy_refuses_arming_and_preserves_exact_receipts() {
    let mut record = PolicyRecord::default();
    let enable = PolicyRequest {
        project_id: Uuid::new_v4().to_string(),
        command_id: Uuid::new_v4().to_string(),
        enabled: true,
        expected_revision: 0,
    };
    assert!(apply_policy(&mut record, &enable, Some(FAILOVER_UNAVAILABLE)).is_err());
    assert_eq!(record.policy.revision, 0);
    assert!(record.receipts.is_empty());
    // Pure transition fixture represents a formerly qualified build's retained receipt.
    let accepted = apply_policy(&mut record, &enable, None).unwrap();
    let disable = PolicyRequest {
        command_id: Uuid::new_v4().to_string(),
        enabled: false,
        expected_revision: 1,
        ..enable.clone()
    };
    assert!(
        !apply_policy(&mut record, &disable, Some(FAILOVER_UNAVAILABLE))
            .unwrap()
            .enabled
    );
    let retry = apply_policy(&mut record, &enable, Some(FAILOVER_UNAVAILABLE)).unwrap();
    assert_eq!(retry.revision, accepted.revision);
    assert!(retry.enabled);
    assert!(retry.unavailable_reason.is_some());
    assert_eq!(record.policy.revision, 2);
    let conflict = PolicyRequest {
        enabled: false,
        ..enable.clone()
    };
    assert!(apply_policy(&mut record, &conflict, None).is_err());
    let stale = PolicyRequest {
        command_id: Uuid::new_v4().to_string(),
        ..disable
    };
    assert!(apply_policy(&mut record, &stale, Some(FAILOVER_UNAVAILABLE)).is_err());
    let stored = serde_json::to_value(&record).unwrap();
    assert!(stored["policy"].get("unavailableReason").is_none());
    assert!(serde_json::to_value(record.policy.status()).unwrap()["unavailableReason"].is_string());
}

struct HandoffFixture {
    _temp: tempfile::TempDir,
    service: Arc<ChatService>,
    source: Conversation,
}
impl HandoffFixture {
    fn new() -> Self {
        use codeswitch_orchestrator::{Actor, Command, Operation};
        use fs2::FileExt;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let repository = git2::Repository::init(&root).unwrap();
        std::fs::write(root.join("answer.txt"), "captured\n").unwrap();
        let mut index = repository.index().unwrap();
        index.add_path(std::path::Path::new("answer.txt")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repository.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
        repository
            .commit(Some("HEAD"), &sig, &sig, "fixture", &tree, &[])
            .unwrap();
        let coordinator = Arc::new(CoordinatorService::new(
            codeswitch_storage::Store::open(temp.path().join("state.db"), &[91; 32]).unwrap(),
        ));
        let session = Arc::new(coordinator.begin_execution_lifecycle().unwrap());
        crate::startup::initialize_admission_fixture(&coordinator, &session);
        let state = coordinator
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Handoff fixture".into(),
                    root_path: root.to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let project = state.project.unwrap().id;
        let binding = coordinator
            .resolve_working_copy(&session, uuid(&project).unwrap(), "original")
            .unwrap()
            .binding;
        let lock = File::create(temp.path().join("application.lock")).unwrap();
        lock.try_lock_exclusive().unwrap();
        let service = Arc::new(
            ChatService::open(
                Backend {
                    service: coordinator,
                    session,
                    _application_lock: lock.into(),
                    workspace_root: temp.path().join("workspaces"),
                    blobs: Arc::new(
                        codeswitch_storage::BlobStore::open(temp.path().join("blobs"), &[91; 32])
                            .unwrap(),
                    ),
                },
                Tools {
                    codex: None,
                    git: Some("/usr/bin/git".into()),
                    home: temp.path().into(),
                    path: "/usr/bin:/bin".into(),
                    timeout: Duration::from_secs(2),
                },
                Arc::default(),
            )
            .unwrap(),
        );
        let source: Conversation = serde_json::from_value(serde_json::json!({
            "id":Uuid::new_v4(),"projectId":project,"title":"Retained objective","updatedAt":1,"provider":"codex","workingCopy":binding,
            "turns":[{"id":Uuid::new_v4(),"commandId":Uuid::new_v4(),"prompt":"Preserve the original constraint","phase":"stopped","events":[],"usage":null,"error":null}]
        })).unwrap();
        let receipt = SourceSettlement {
            scope: SettlementScope::NoSubmission,
            launched: false,
            submitted: false,
            failure_class: Some(provider::FailureClass::Cancelled),
            settled: true,
            run_id: source.turns[0].id.clone(),
            working_copy: binding,
        };
        {
            let mut inner = service.inner.lock().unwrap();
            inner.journal.conversations.push(source.clone());
            inner
                .journal
                .source_settlements
                .insert(receipt.run_id.clone(), receipt);
            service.save(&mut inner).unwrap();
        }
        Self {
            _temp: temp,
            service,
            source,
        }
    }
    fn preview(&self) -> Preview {
        self.service
            .continuation_preview(PreviewRequest {
                project_id: self.source.project_id.clone(),
                conversation_id: self.source.id.clone(),
                target_provider: ChatProvider::Claude,
            })
            .unwrap()
    }
    fn request(&self, preview: &Preview) -> CreateRequest {
        CreateRequest {
            project_id: self.source.project_id.clone(),
            conversation_id: self.source.id.clone(),
            target_provider: ChatProvider::Claude,
            digest: preview.digest.clone(),
            command_id: Uuid::new_v4().to_string(),
        }
    }
}
#[test]
fn native_cancellation_renews_identity_without_replaying_old_request() {
    let f = HandoffFixture::new();
    let first = f.preview();
    assert!(first.blocked_reasons.is_empty());
    let cancel = f.request(&first);
    assert_eq!(
        f.service
            .cancel_continuation(cancel.clone())
            .unwrap()
            .verification
            .state,
        VerificationState::Cancelled
    );
    let second = f.preview();
    assert_ne!(first.handoff_id, second.handoff_id);
    assert_ne!(first.digest, second.digest);
    assert_eq!(
        f.service.cancel_continuation(cancel).unwrap().handoff_id,
        first.handoff_id
    );
    let unavailable = f.service.verify_continuation(f.request(&second)).unwrap();
    assert_eq!(
        unavailable.verification.state,
        VerificationState::Unavailable
    );
    assert!(unavailable
        .verification
        .reason
        .unwrap()
        .contains("spending admission"));
    assert!(f.service.create_continuation(f.request(&second)).is_err());
    assert_eq!(
        f.service.inner.lock().unwrap().journal.conversations.len(),
        1
    );
    assert_eq!(f.service.lifecycle.active.load(Ordering::Acquire), 0);
    assert!(f.service.inner.lock().unwrap().active.is_empty());
    assert_ne!(f.preview().digest, second.digest);
}
#[test]
fn native_uncertain_cancelled_verifier_cannot_be_superseded() {
    let f = HandoffFixture::new();
    let first = f.preview();
    {
        let mut inner = f.service.inner.lock().unwrap();
        let record = inner
            .journal
            .handoffs
            .get_mut(first.handoff_id.as_ref().unwrap())
            .unwrap();
        record.verification_owner_settled = false;
        record.verification.state = VerificationState::Running;
    }
    f.service.cancel_continuation(f.request(&first)).unwrap();
    assert_eq!(f.preview().digest, first.digest);
    {
        let mut inner = f.service.inner.lock().unwrap();
        let record = inner
            .journal
            .handoffs
            .get_mut(first.handoff_id.as_ref().unwrap())
            .unwrap();
        record.verification.state = VerificationState::Running;
        assert!(recover_interrupted(&mut inner.journal));
    }
    assert_eq!(
        f.preview().verification.state,
        VerificationState::RecoveryRequired
    );
    assert!(f.service.create_continuation(f.request(&first)).is_err());
}
#[test]
fn complete_context_retains_old_constraints_and_refuses_partial_capture() {
    let f = HandoffFixture::new();
    let mut source = f.source.clone();
    source
        .turns
        .extend(std::iter::repeat_n(source.turns[0].clone(), 7));
    source.turns[0].prompt = "oldest unique constraint".into();
    let (context, omitted) = reference(&source, ChatProvider::Claude).unwrap();
    assert!(context.contains("oldest unique constraint"));
    assert_eq!(omitted, 0);
    source.turns[0].prompt = "x".repeat(65 * 1024);
    assert!(reference(&source, ChatProvider::Claude)
        .unwrap_err()
        .contains("No partial handoff"));
}

#[test]
fn no_launch_turn_cannot_erase_prior_uncontained_copy_effects() {
    let f = HandoffFixture::new();
    {
        let mut inner = f.service.inner.lock().unwrap();
        let id = Uuid::new_v4().to_string();
        inner.journal.source_settlements.insert(
            id.clone(),
            SourceSettlement {
                scope: SettlementScope::ProcessGroupOnly,
                launched: true,
                submitted: true,
                settled: true,
                failure_class: Some(provider::FailureClass::RateLimit),
                run_id: id,
                working_copy: f.source.working_copy.clone().unwrap(),
            },
        );
    }
    let preview = f.preview();
    assert!(preview
        .blocked_reasons
        .iter()
        .any(|reason| reason.contains("Earlier run lineage")));
    assert!(f.service.verify_continuation(f.request(&preview)).is_err());
    assert!(f.service.create_continuation(f.request(&preview)).is_err());
}

#[test]
fn retained_native_replies_precede_editor_revalidation() {
    let f = HandoffFixture::new();
    let preview = f.preview();
    let verify = f.request(&preview);
    assert!(f
        .service
        .verify_continuation_guarded(verify.clone(), Err("dirty".into()))
        .is_err());
    let unavailable = f.service.verify_continuation(verify.clone()).unwrap();
    let replay = f
        .service
        .verify_continuation_guarded(verify, Err("dirty".into()))
        .unwrap();
    assert_eq!(
        replay.verification.command_id,
        unavailable.verification.command_id
    );
    // A durable create receipt is a read-only lookup even after editor state changes.
    let create = f.request(&preview);
    let destination = Uuid::new_v4().to_string();
    {
        let mut inner = f.service.inner.lock().unwrap();
        let mut target = f.source.clone();
        target.id = destination.clone();
        target.provider = ChatProvider::Claude;
        inner.journal.conversations.push(target);
        let record = inner
            .journal
            .handoffs
            .get_mut(preview.handoff_id.as_ref().unwrap())
            .unwrap();
        record
            .commands
            .insert(create.command_id.clone(), "create".into());
        record.activated_conversation = Some(destination.clone());
        let receipt = record.preview().activation.unwrap();
        assert_eq!(receipt.command_id, create.command_id);
        assert_eq!(receipt.conversation_id, destination);
    }
    let replay = f
        .service
        .create_continuation_guarded(create.clone(), Err("dirty".into()))
        .unwrap();
    assert_eq!(replay.conversation.unwrap().id, destination);
    // Public read-only discovery must retain the receipt even after repository
    // and source drift; it neither captures a new checkpoint nor restores authority.
    std::fs::write(f._temp.path().join("project/new-draft.txt"), "later edit").unwrap();
    {
        let mut inner = f.service.inner.lock().unwrap();
        let source = inner
            .journal
            .conversations
            .iter_mut()
            .find(|c| c.id == f.source.id)
            .unwrap();
        source.updated_at += 1;
        source.turns[0].prompt.push_str("; newer context");
    }
    let recovered = f
        .service
        .continuation_receipt(PreviewRequest {
            project_id: f.source.project_id.clone(),
            conversation_id: f.source.id.clone(),
            target_provider: ChatProvider::Claude,
        })
        .unwrap()
        .unwrap();
    let activation = recovered.activation.unwrap();
    assert_eq!(activation.command_id, create.command_id);
    assert_eq!(activation.conversation_id, destination);
    assert_eq!(f.service.inner.lock().unwrap().journal.handoffs.len(), 1);
    assert_eq!(
        f.service.inner.lock().unwrap().journal.conversations.len(),
        2
    );
}

#[test]
fn restored_history_never_restores_verification_or_settlement_authority() {
    let f = HandoffFixture::new();
    let preview = f.preview();
    let mut inner = f.service.inner.lock().unwrap();
    let record = inner
        .journal
        .handoffs
        .get_mut(preview.handoff_id.as_ref().unwrap())
        .unwrap();
    record.verification.state = VerificationState::Verified;
    assert!(recover_interrupted(&mut inner.journal));
    assert_eq!(
        inner.journal.handoffs[preview.handoff_id.as_ref().unwrap()]
            .verification
            .state,
        VerificationState::RecoveryRequired
    );
    assert!(inner
        .journal
        .source_settlements
        .values()
        .all(|receipt| !receipt.allows_handoff()));
    assert_eq!(inner.journal.conversations.len(), 1);
    assert!(!recover_interrupted(&mut inner.journal));
}

#[test]
fn native_policy_refuses_unavailable_arming_but_retains_disable_receipt() {
    let f = HandoffFixture::new();
    let request = PolicyRequest {
        project_id: f.source.project_id.clone(),
        command_id: Uuid::new_v4().to_string(),
        enabled: true,
        expected_revision: 0,
    };
    assert!(f
        .service
        .set_failover_policy(request.clone())
        .unwrap_err()
        .contains("unavailable"));
    let disable = PolicyRequest {
        command_id: Uuid::new_v4().to_string(),
        enabled: false,
        ..request
    };
    let result = f.service.set_failover_policy(disable.clone()).unwrap();
    assert!(!result.enabled);
    assert!(result.unavailable_reason.is_some());
    assert_eq!(f.service.set_failover_policy(disable).unwrap(), result);
}
#[test]
fn draft_denial_profile_cannot_launch_with_only_catalogue_filtering() {
    let f = HandoffFixture::new();
    let tools = Tools {
        codex: Some("/usr/bin/false".into()),
        ..f.service.tools.clone()
    };
    let profile = provider::ExecutionProfile {
        deny_file_writes: true,
        ..provider::ExecutionProfile::synthetic_fixture(
            &tools,
            f._temp.path(),
            provider::ChatProvider::Codex,
        )
        .unwrap()
    };
    // Supply the preceding signed-policy binding so this still exercises the
    // independent native enforcement denial, without launching the fixture.
    assert!(profile
        .command_spec(&tools, "/usr/bin/false".into(), f._temp.path(), vec![])
        .unwrap_err()
        .contains("native enforcement"));
}
