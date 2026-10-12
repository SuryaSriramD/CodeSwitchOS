use super::*;
use codeswitch_orchestrator::connections::{
    ConnectionCommand, ConnectionOperation, ConnectionStatus,
};
use codeswitch_providers::{
    AuthenticationState, BillingSource, ConnectionAuthMode, ConnectionObservation, ProviderKind,
};

#[test]
fn signed_disable_blocks_new_turn_while_original_receipt_and_stop_remain_available() {
    let f = Fixture::held_with_provider_current("hold");
    let request = f.request("Original turn", None);
    let first = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    crate::runtime_policy_fixture::install(&f.service.backend.service, 2, false);
    let blocked = f
        .service
        .send(f.request("Disabled new turn", None))
        .unwrap();
    assert!(blocked.error.unwrap().contains("signed runtime policy"));
    assert!(blocked.conversation.is_none());
    assert_eq!(
        f.service.send(request).unwrap().conversation.unwrap().id,
        first.id
    );
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: first.id.clone(),
            turn_id: first.turns[0].id.clone(),
        })
        .unwrap();
    assert_eq!(f.wait(&first.id).turns[0].phase, Phase::Stopped);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
}
#[test]
fn signed_disable_allows_only_original_negative_approval_reply() {
    for decision in [
        provider::ApprovalDecision::Decline,
        provider::ApprovalDecision::ApproveOnce,
    ] {
        let f = Fixture::with_provider_current("approval");
        let first = f.start("Await permission");
        let awaiting = f.await_request(&first.id);
        crate::runtime_policy_fixture::install(&f.service.backend.service, 2, false);
        let decline = decision == provider::ApprovalDecision::Decline;
        f.service
            .reply(ReplyRequest {
                project_id: f.project.clone(),
                conversation_id: first.id.clone(),
                turn_id: awaiting.turns[0].id.clone(),
                request_id: awaiting.turns[0].requests[0].id.clone(),
                command_id: Uuid::new_v4().to_string(),
                response: RequestReply::Approval { decision },
            })
            .unwrap();
        let finished = f.wait(&first.id);
        if decline {
            assert_eq!(finished.turns[0].phase, Phase::Completed);
            let reply: serde_json::Value =
                serde_json::from_slice(&fs::read(f.root.join("answer.json")).unwrap()).unwrap();
            assert_eq!(reply["result"]["decision"], "decline");
        } else {
            assert_eq!(finished.turns[0].phase, Phase::Interrupted);
            assert!(!f.root.join("answer.json").exists());
        }
    }
}

fn connect(f: &Fixture, fingerprint: char) {
    let observation = ConnectionObservation {
        provider: ProviderKind::Codex,
        installed: true,
        version: Some("0.153.4".into()),
        authentication: AuthenticationState::Authenticated,
        auth_mode: ConnectionAuthMode::Subscription,
        account_fingerprint: Some(fingerprint.to_string().repeat(64)),
        account_label: None,
        observed_at: chrono::Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Synthetic fixture account".into(),
    };
    let service = &f.service.backend.service;
    service
        .update_connection(
            &ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Connect {
                    provider: ProviderKind::Codex,
                    expected_fingerprint: observation.account_fingerprint.clone().unwrap(),
                    expected_runtime_version: observation.version.clone().unwrap(),
                },
            },
            Some(&observation),
        )
        .unwrap();
}
fn disconnect(f: &Fixture) {
    let service = &f.service.backend.service;
    service
        .update_connection(
            &ConnectionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: service.connections().unwrap().revision,
                actor: Actor::User,
                operation: ConnectionOperation::Disconnect {
                    provider: ProviderKind::Codex,
                },
            },
            None,
        )
        .unwrap();
}

#[test]
fn saved_disconnect_blocks_send_and_refresh_does_not_reconnect_signed_in_cli() {
    let f = Fixture::with_provider_current("success");
    connect(&f, 'a');
    disconnect(&f);
    f.service.inspect(ChatProvider::Codex, true).unwrap();
    assert!(f.service.inner.lock().unwrap().runtime[&ChatProvider::Codex].signed_in);
    assert_eq!(
        f.service.backend.service.connections().unwrap().connections[0].status,
        ConnectionStatus::Disconnected
    );
    let status = f.service.send(f.request("Do not dispatch", None)).unwrap();
    assert!(status.error.unwrap().contains("disconnected"));
    assert!(status.conversation.is_none());
    assert!(!f.root.join("calls").exists());
    assert!(f
        .service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
}

#[test]
fn lost_original_send_receipt_remains_readable_after_disconnect_without_resubmission() {
    let f = Fixture::with_provider_current("success");
    connect(&f, 'a');
    let request = f.request("One original dispatch", None);
    let started = f
        .service
        .send(request.clone())
        .unwrap()
        .conversation
        .unwrap();
    let completed = f.wait(&started.id);
    assert_eq!(completed.turns[0].phase, Phase::Completed);
    disconnect(&f);
    let retry = f.service.send(request).unwrap().conversation.unwrap();
    assert_eq!(retry.id, started.id);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
    let followup = f
        .service
        .send(f.request("New turn must stop", Some(started.id)))
        .unwrap();
    assert!(followup.error.unwrap().contains("disconnected"));
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
}

#[test]
fn queued_provider_binding_is_invalidated_while_original_stop_remains_available() {
    let f = Fixture::held_with_provider_current("hold");
    init_git(&f.root);
    connect(&f, 'a');
    f.service
        .backend
        .service
        .set_project_concurrency_limit(&f.service.backend.session, 1)
        .unwrap();
    let first = f.start("Hold the first slot");
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    let second = f.start("Queued before connection change");
    assert_eq!(second.turns[0].phase, Phase::Queued);
    disconnect(&f);
    // Reconnecting the same account must not reauthorize the queued old run.
    connect(&f, 'a');
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: first.id.clone(),
            turn_id: first.turns[0].id.clone(),
        })
        .unwrap();
    assert_eq!(f.wait(&first.id).turns[0].phase, Phase::Stopped);
    let second = f.wait(&second.id);
    assert_eq!(second.turns[0].phase, Phase::Failed);
    assert!(second.turns[0]
        .error
        .as_ref()
        .unwrap()
        .contains("disconnected or replaced"));
    assert!(!second.working_copy_root.unwrap().join("calls").exists());
}

#[test]
fn disconnect_prevents_pending_permission_input_without_erasing_original_owner() {
    let f = Fixture::with_provider_current("approval");
    connect(&f, 'a');
    let started = f.start("Run check after permission");
    let awaiting = f.await_request(&started.id);
    let request = &awaiting.turns[0].requests[0];
    disconnect(&f);
    f.service
        .reply(ReplyRequest {
            project_id: f.project.clone(),
            conversation_id: started.id.clone(),
            turn_id: awaiting.turns[0].id.clone(),
            request_id: request.id.clone(),
            command_id: Uuid::new_v4().to_string(),
            response: RequestReply::Approval {
                decision: provider::ApprovalDecision::ApproveOnce,
            },
        })
        .unwrap();
    let final_state = f.wait(&started.id);
    assert_eq!(final_state.turns[0].phase, Phase::Interrupted);
    assert!(!f.root.join("answer.json").exists());
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
    assert!(f
        .service
        .backend
        .service
        .with_settled_working_copy(
            &f.service.backend.session,
            final_state.working_copy.as_ref().unwrap(),
            |_| Ok(())
        )
        .is_err());
}

#[test]
fn saved_disconnect_blocks_helpers_of_an_original_live_parent() {
    let f = Fixture::held_with_provider_current("hold");
    init_git(&f.root);
    connect(&f, 'a');
    let mut request = f.request("Original parent", None);
    request.parallel_enabled = true;
    let parent = f.service.send(request).unwrap().conversation.unwrap();
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    disconnect(&f);
    let mut accepted = false;
    let error = f
        .service
        .send_owned(
            f.request("Helper must not dispatch", None),
            &mut accepted,
            Some(parallel::PeerOrigin {
                project_id: uuid(&f.project).unwrap(),
                parent_run_id: uuid(&parent.turns[0].id).unwrap(),
                task_id: Uuid::new_v4(),
                run_id: Uuid::new_v4(),
                depends_on: vec![],
            }),
        )
        .unwrap_err();
    assert!(error.contains("disconnected"), "{error}");
    assert!(!accepted);
    let activity = f
        .service
        .backend
        .service
        .project_activity(&f.service.backend.session, uuid(&f.project).unwrap())
        .unwrap();
    assert_eq!(activity.runs.len(), 1);
    assert_eq!(activity.runs[0].run_id.to_string(), parent.turns[0].id);
    assert_eq!(fs::read_to_string(f.root.join("calls")).unwrap(), "x");
    f.service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: parent.id.clone(),
            turn_id: parent.turns[0].id.clone(),
        })
        .unwrap();
    assert_eq!(f.wait(&parent.id).turns[0].phase, Phase::Stopped);
}

#[test]
fn saved_disconnect_blocks_both_native_evaluation_arms_before_claiming_their_grants() {
    use super::evaluation_admission_tests::LearningFixture;
    use codeswitch_orchestrator::learning_evaluation::{EvaluationArm, PrepareLearningEvaluation};
    let f = Fixture::with_provider_current("context");
    init_git(&f.root);
    connect(&f, 'a');
    let native = &f.service.backend;
    let fixture = LearningFixture {
        service: &native.service,
        session: &native.session,
        blobs: &native.blobs,
        project: uuid(&f.project).unwrap(),
    };
    let candidate = fixture.stage(None);
    fixture.approve_check();
    let evaluation = native
        .service
        .prepare_learning_evaluation(
            &native.session,
            &native.blobs,
            &PrepareLearningEvaluation {
                id: Uuid::new_v4(),
                candidate,
                objective: "Compare the fixture task".into(),
                provider: codeswitch_orchestrator::Provider::Codex,
            },
            &f._temp.path().join("evaluation-copies"),
        )
        .unwrap();
    disconnect(&f);
    for arm in [EvaluationArm::Baseline, EvaluationArm::Candidate] {
        let grant = native
            .service
            .evaluation_run_grant(&native.session, fixture.project, evaluation.id, arm)
            .unwrap();
        let root = native
            .service
            .verify_working_copy(&native.session, grant.working_copy())
            .unwrap();
        let error = f.service.start_evaluation(grant).unwrap_err();
        assert!(error.contains("disconnected"), "{error}");
        assert!(!root.join("calls").exists());
        // The rejected submission did not consume the native evaluation grant.
        native
            .service
            .evaluation_run_grant(&native.session, fixture.project, evaluation.id, arm)
            .unwrap();
    }
    assert!(native
        .service
        .project_activity(&native.session, fixture.project)
        .unwrap()
        .runs
        .is_empty());
    assert!(f
        .service
        .inner
        .lock()
        .unwrap()
        .journal
        .conversations
        .is_empty());
}
