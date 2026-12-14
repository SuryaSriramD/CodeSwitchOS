//! Real private helper and confirmation/admission services; synthetic native
//! provider, qualification and mount. No credentials or provider inference.
use super::{
    managed::ManagedHarness,
    native_dispatch::{
        packaged_helper, synthetic_command, synthetic_command_runtime, REVOCATION_RUNTIME_MS,
    },
    *,
};
use codeswitch_orchestrator::{
    approval_desktop::{ApprovalRegistry, ToolDecisionInput},
    native_worker::{PreparedNativeWorkerTurn, WorkerLaunchConfiguration},
    tool_approvals::{
        record_qualified_policy, QualifiedToolPolicyObservation, ToolDecision, ToolEffect,
    },
    worker_turn_desktop::{
        WorkerTurnConfirmationInput, WorkerTurnConfirmationState, WorkerTurnPhase,
        WorkerTurnRegistry, WorkerTurnStopInput, WorkerTurnStopState, WorkerTurnView,
        WorkerTurnWaitOptions,
    },
};
use codeswitch_workspace::VolumeOperationOptions;
use std::{
    fs,
    sync::atomic::AtomicBool,
    thread,
    time::{Duration, Instant},
};

fn configuration(
    p: &Prepared,
    command: codeswitch_runner::RunnerCommand,
    policy: codeswitch_runner::RunnerPolicy,
) -> WorkerLaunchConfiguration {
    WorkerLaunchConfiguration {
        helper_path: packaged_helper(),
        command,
        policy,
        profile: p.protocol_profile.clone(),
        app_version: "0.1.0".into(),
        client_message_id: Uuid::new_v4(),
        handshake_timeout: Duration::from_secs(3),
    }
}
fn ready(registry: &WorkerTurnRegistry) -> WorkerTurnView {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Some(view) = registry.views().unwrap().into_iter().find(|v| v.live) {
            return view;
        }
        assert!(
            Instant::now() < deadline,
            "No retained worker confirmation appeared"
        );
        thread::sleep(Duration::from_millis(5));
    }
}
fn confirmation(view: &WorkerTurnView) -> WorkerTurnConfirmationInput {
    WorkerTurnConfirmationInput {
        dispatch_id: view.dispatch_id,
        expected_revision: view.revision,
        review_digest: view.review_digest.clone(),
        command_id: id(),
        acknowledge_charge_exposure: true,
    }
}
fn wait_options() -> WorkerTurnWaitOptions {
    WorkerTurnWaitOptions::bounded(Duration::from_secs(4), Duration::from_secs(3)).unwrap()
}

#[test]
fn confirming_the_frame_does_not_approve_a_subsequent_native_tool_request() {
    for choice in [ToolDecision::ApproveOnce, ToolDecision::Deny] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) =
            synthetic_command(&f, workspace.root(), "approval_transport");
        let p = h.run_with_launch(&workspace, &command, &policy);
        super::tool_approvals::save_scope(&f, true);
        record_qualified_policy(
            &f.store,
            &f.session,
            &id(),
            0,
            QualifiedToolPolicyObservation::observed(
                f.project,
                p.profile_id,
                &p.protocol_profile,
                f.policy_revision(),
                &[ToolEffect::Command {
                    command: "echo synthetic approval".into(),
                    cwd: workspace.root().to_str().unwrap().into(),
                }],
                Uuid::new_v4(),
                now() + 30_000,
            )
            .unwrap(),
        )
        .unwrap();
        let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let registry = Arc::new(WorkerTurnRegistry::default());
        let approvals = Arc::new(ApprovalRegistry::default());
        thread::scope(|scope| {
            let reader = registry.clone();
            let tools = approvals.clone();
            let root = workspace.root();
            let user = scope.spawn(move || {
                let view = ready(&reader);
                let mut input = confirmation(&view);
                input.acknowledge_charge_exposure = false;
                reader.confirm(input).unwrap();
                let deadline = Instant::now() + Duration::from_secs(4);
                loop {
                    for turn in tools.views().unwrap() {
                        if let Some(request) =
                            turn.requests.iter().find(|r| r.user_decision_available)
                        {
                            assert!(!root.join("approval-tool-effect").exists());
                            tools
                                .decide(ToolDecisionInput {
                                    dispatch_id: turn.dispatch_id,
                                    approval_id: request.approval_id,
                                    expected_revision: turn.revision,
                                    identity_digest: request.identity_digest.clone(),
                                    command_id: id(),
                                    choice,
                                })
                                .unwrap();
                            return;
                        }
                    }
                    assert!(
                        Instant::now() < deadline,
                        "Native tool request did not appear"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
            });
            registry
                .drive(&f.store, &f.session, prepared, &approvals, wait_options())
                .unwrap();
            user.join().unwrap();
        });
        assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
        assert_eq!(
            workspace.root().join("approval-tool-effect").exists(),
            choice == ToolDecision::ApproveOnce
        );
        assert_eq!(
            fs::read_to_string(workspace.root().join("approval-replies.jsonl"))
                .unwrap()
                .lines()
                .count(),
            1
        );
        assert_eq!(
            registry.views().unwrap()[0].confirmations[0].state,
            WorkerTurnConfirmationState::Acknowledged
        );
        assert_eq!(approvals.views().unwrap()[0].commands.len(), 1);
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    }
}

#[test]
fn retained_confirmation_records_exact_user_ack_then_one_native_frame_and_retries_receipt() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let request = f.request(&p);
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request.clone(),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let frame_digest = prepared.frame_digest();
    let registry = Arc::new(WorkerTurnRegistry::default());
    let input = thread::scope(|scope| {
        let reader = registry.clone();
        let marker = &marker;
        let f = &f;
        let user = scope.spawn(move || {
            let view = ready(&reader);
            assert_eq!(view.provider, ProviderKind::Codex);
            assert_eq!(view.charge_exposure, ChargeExposure::Unknown);
            assert!(view.confirm_available && view.stop_available && !view.input_truncated);
            assert!(!view.input_preview.is_empty() && !view.native_session_id.is_empty());
            assert!(!marker.exists());
            assert!(f.admission().snapshot().unwrap().acknowledgments.is_empty());
            let input = confirmation(&view);
            let mut wrong = input.clone();
            wrong.acknowledge_charge_exposure = false;
            assert!(reader.confirm(wrong).is_err());
            let mut wrong = input.clone();
            wrong.review_digest = "f".repeat(64);
            assert!(reader.confirm(wrong).is_err());
            let mut wrong = input.clone();
            wrong.expected_revision += 1;
            assert!(reader.confirm(wrong).is_err());
            let mut wrong = input.clone();
            wrong.dispatch_id = Uuid::new_v4();
            assert!(reader.confirm(wrong).is_err());
            assert_eq!(reader.confirm(input.clone()).unwrap().request, input);
            // Simulate losing the first IPC response and navigating away. Both
            // calls identify the original User command, never another frame.
            assert_eq!(reader.confirm(input.clone()).unwrap().request, input);
            input
        });
        registry
            .drive(
                &f.store,
                &f.session,
                prepared,
                &ApprovalRegistry::default(),
                wait_options(),
            )
            .unwrap();
        user.join().unwrap()
    });
    let view = registry.views().unwrap().remove(0);
    assert!(!view.live && !view.confirm_available && !view.stop_available);
    assert_eq!(view.phase, WorkerTurnPhase::Finished);
    assert_eq!(view.frame_digest, frame_digest);
    assert_eq!(view.confirmations.len(), 1);
    assert_eq!(
        view.confirmations[0].state,
        WorkerTurnConfirmationState::Acknowledged
    );
    assert_eq!(
        registry.confirm(input.clone()).unwrap().state,
        WorkerTurnConfirmationState::Acknowledged
    );
    let mut altered = input;
    altered.acknowledge_charge_exposure = false;
    assert!(registry.confirm(altered).is_err());
    let admission = f.admission().snapshot().unwrap();
    assert_eq!(admission.acknowledgments.len(), 1);
    let ack = admission.acknowledgments.values().next().unwrap();
    assert_eq!(ack.request_hash, frame_digest);
    assert_eq!(ack.consumed_by, Some(request.dispatch_id));
    assert_eq!(ack.expires_at_ms, view.expires_at_ms);
    assert_eq!(
        admission.attempts[&request.dispatch_id].request_hash,
        frame_digest
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_ne!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
            .lease
            .state,
        LeaseState::Released
    );
    // A fresh registry cannot reconstruct a callback from durable acknowledgment.
    let reopened = WorkerTurnRegistry::default();
    assert!(reopened.views().unwrap().is_empty());
    assert!(reopened
        .confirm(view.confirmations[0].request.clone())
        .is_err());
}

#[test]
fn confirmation_stop_remains_available_before_consent_and_during_a_promptless_turn() {
    for running in [false, true] {
        let f = Fixture::new(ChargeExposure::Unknown, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "accepted_hang");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let registry = Arc::new(WorkerTurnRegistry::default());
        let approvals = ApprovalRegistry::default();
        let stop = thread::scope(|scope| {
            let reader = registry.clone();
            let marker = &marker;
            let user = scope.spawn(move || {
                let view = ready(&reader);
                if running {
                    reader.confirm(confirmation(&view)).unwrap();
                    let deadline = Instant::now() + Duration::from_secs(4);
                    while !marker.exists() {
                        assert!(Instant::now() < deadline);
                        thread::sleep(Duration::from_millis(5));
                    }
                }
                // Use the earlier review revision even after the owner moves
                // into Running. Stop is monotonic for this immutable dispatch.
                let stop = WorkerTurnStopInput {
                    dispatch_id: view.dispatch_id,
                    expected_revision: view.revision,
                    command_id: id(),
                };
                assert_eq!(
                    reader.stop(stop.clone()).unwrap().state,
                    WorkerTurnStopState::Requested
                );
                assert_eq!(reader.stop(stop.clone()).unwrap().request, stop);
                stop
            });
            registry
                .drive(&f.store, &f.session, prepared, &approvals, wait_options())
                .unwrap();
            user.join().unwrap()
        });
        assert!(!registry.views().unwrap()[0].live);
        assert_eq!(
            registry.stop(stop.clone()).unwrap().state,
            WorkerTurnStopState::Requested
        );
        let mut later = stop;
        later.command_id = id();
        assert_eq!(
            registry.stop(later).unwrap().state,
            WorkerTurnStopState::AlreadyEnded
        );
        assert_eq!(marker.exists(), running);
        assert_eq!(
            f.admission().snapshot().unwrap().acknowledgments.len(),
            usize::from(running)
        );
        assert!(approvals
            .views()
            .unwrap()
            .iter()
            .all(|v| v.requests.is_empty()));
        if running {
            assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        }
    }
}

#[test]
fn bounded_confirmation_expiry_never_acknowledges_or_sends_a_model_turn() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let registry = WorkerTurnRegistry::default();
    registry
        .drive(
            &f.store,
            &f.session,
            prepared,
            &ApprovalRegistry::default(),
            WorkerTurnWaitOptions::bounded(Duration::from_millis(80), Duration::from_secs(2))
                .unwrap(),
        )
        .unwrap();
    let view = registry.views().unwrap().remove(0);
    assert_eq!(view.phase, WorkerTurnPhase::Expired);
    assert!(!view.live && !view.confirm_available);
    assert!(registry.confirm(confirmation(&view)).is_err());
    assert!(f.admission().snapshot().unwrap().acknowledgments.is_empty());
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    assert!(!marker.exists());
}

#[test]
fn changed_authority_after_review_cannot_turn_queued_user_intent_into_inference() {
    for change in ["account", "plan", "profile", "core"] {
        let f = Fixture::new(ChargeExposure::Unknown, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command_runtime(&f, workspace.root(), "normal", REVOCATION_RUNTIME_MS);
        let p = h.run_with_launch(&workspace, &command, &policy);
        let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let registry = Arc::new(WorkerTurnRegistry::default());
        thread::scope(|scope| {
            let reader = registry.clone();
            let f = &f;
            let p = &p;
            let user = scope.spawn(move || {
                let view = ready(&reader);
                match change {
                    "account" => f.disconnect(),
                    "plan" => {
                        f.plan(PlanOperation::Stop);
                    }
                    "profile" => {
                        f.setting(AdmissionSetting::RevokeProfile {
                            profile_id: p.profile_id,
                        });
                    }
                    "core" => {
                        let execution = ExecutionAuthority::new(&f.store);
                        execution
                            .begin_core(&id(), execution.snapshot().unwrap().revision)
                            .unwrap();
                    }
                    _ => unreachable!(),
                }
                // The owner may have noticed revocation already; either an
                // immediate rejection or queued-but-rejected intent is safe.
                let _ = reader.confirm(confirmation(&view));
            });
            assert!(registry
                .drive(
                    &f.store,
                    &f.session,
                    prepared,
                    &ApprovalRegistry::default(),
                    wait_options()
                )
                .is_err());
            user.join().unwrap();
        });
        assert!(!marker.exists());
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        assert!(f.admission().snapshot().unwrap().acknowledgments.is_empty());
        let view = registry.views().unwrap().remove(0);
        assert!(!view.live && !view.confirm_available);
        assert_eq!(view.phase, WorkerTurnPhase::ReconciliationRequired);
    }
}

#[test]
fn confirmation_rejects_foreign_store_and_renderer_authority_fields() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let other = Store::open(f.path(), &KEY).unwrap();
    let registry = WorkerTurnRegistry::default();
    assert!(registry
        .drive(
            &other,
            &f.session,
            prepared,
            &ApprovalRegistry::default(),
            wait_options()
        )
        .is_err());
    assert!(registry.views().unwrap().is_empty());
    assert!(!marker.exists());
    let input = WorkerTurnConfirmationInput {
        dispatch_id: Uuid::new_v4(),
        expected_revision: 1,
        review_digest: "a".repeat(64),
        command_id: id(),
        acknowledge_charge_exposure: true,
    };
    for field in [
        "actor",
        "profileId",
        "acknowledgmentId",
        "frame",
        "nativeCommand",
        "policyRevision",
    ] {
        let mut value = serde_json::to_value(&input).unwrap();
        value[field] = "forged".into();
        assert!(serde_json::from_value::<WorkerTurnConfirmationInput>(value).is_err());
    }
    let mut stop =
        serde_json::json!({"dispatchId":input.dispatch_id,"expectedRevision":1,"commandId":id()});
    stop["actor"] = "supervisor".into();
    assert!(serde_json::from_value::<WorkerTurnStopInput>(stop).is_err());
}
