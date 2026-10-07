//! Actual private helper, durable admission and held workspace; synthetic native
//! child, account/profile evidence and mounted backend. No provider inference.
use super::{
    managed::ManagedHarness,
    native_dispatch::{packaged_helper, synthetic_command},
    *,
};
use codeswitch_orchestrator::{
    approval_desktop::{ApprovalRegistry, ToolDecisionInput},
    native_dispatch::UserApprovalOptions,
    native_worker::{
        setup_snapshot, PreparedNativeWorkerTurn, WorkerLaunchConfiguration, WorkerSetupStage,
    },
    tool_approvals::{
        record_qualified_policy, QualifiedToolPolicyObservation, ToolDecision, ToolEffect,
    },
};
use codeswitch_workspace::VolumeOperationOptions;
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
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
fn observe_starts(f: &Fixture, hang: bool) {
    let path = f.directory.path().join("native-child.py");
    let text = fs::read_to_string(&path).unwrap();
    let suffix = if hang {
        "\n    while True:\n        time.sleep(0.01)"
    } else {
        ""
    };
    fs::write(path, text.replace("    scenario = sys.argv[2]", &format!(
        "    scenario = sys.argv[2]\n    with open(sys.argv[3] + '.started', 'ab') as started:\n        started.write(b'started\\n'){suffix}"))).unwrap();
}
fn no_turn(marker: &std::path::Path) {
    assert!(!marker.exists(), "model input was written before admission");
}

// Only the temporary synthetic child changes. It verifies the actual request
// received through the packaged runner before simulating pinned startup output.
fn startup_status_fixture(f: &Fixture, mode: &str, method: &str) {
    assert!(matches!(mode, "compliant" | "coalesced" | "preview"));
    let path = f.directory.path().join("native-child.py");
    let source = fs::read_to_string(&path).unwrap();
    let original = "            send({\"id\": value[\"id\"], \"result\": {\"userAgent\": \"synthetic codex\"}})";
    assert_eq!(source.matches(original).count(), 1);
    let replacement = r#"            expected = {"experimentalApi": False, "optOutNotificationMethods": ["remoteControl/status/changed"]}
            assert value["params"]["capabilities"] == expected
            assert value["params"]["clientInfo"] == {"name": "codeswitchos", "title": "CodeSwitchOS", "version": "0.1.0"}
            with open(sys.argv[3] + ".initialize.jsonl", "ab") as captured:
                captured.write(line)
            response = {"id": value["id"], "result": {"userAgent": "codeswitchos/0.153.4 (Mac OS 99.1; arm64) unknown (codeswitchos; 0.1.0)", "platformFamily": "unix", "platformOs": "macos", "codexHome": "/synthetic/private-home"}}
            notification = {"method": NOTIFICATION_METHOD, "params": {"status": "disabled", "serverName": "PRIVATE-HOST", "installationId": "PRIVATE-ID"}}
            if FIXTURE_MODE == "coalesced":
                os.write(1, b"".join((json.dumps(v) + "\n").encode() for v in [response, notification]))
            else:
                send(response)"#
        .replace("NOTIFICATION_METHOD", &serde_json::to_string(method).unwrap())
        .replace("FIXTURE_MODE", &serde_json::to_string(mode).unwrap());
    let source = source.replace(original, &replacement);
    let anchor = "        elif method == \"turn/start\":";
    assert_eq!(source.matches(anchor).count(), 1);
    let preview = r#"            if FIXTURE_MODE == "preview":
                def notify_after_preview():
                    deadline = time.monotonic() + 5
                    while not os.path.exists(sys.argv[3] + ".notify"):
                        if time.monotonic() >= deadline:
                            return
                        time.sleep(0.005)
                    send({"method": NOTIFICATION_METHOD, "params": {"status": "disabled", "serverName": "PRIVATE-HOST", "installationId": "PRIVATE-ID"}})
                threading.Thread(target=notify_after_preview, daemon=True).start()
        elif method == "turn/start":"#
        .replace("NOTIFICATION_METHOD", &serde_json::to_string(method).unwrap())
        .replace("FIXTURE_MODE", &serde_json::to_string(mode).unwrap());
    fs::write(path, source.replace(anchor, &preview)).unwrap();
}

fn one_exact_initialize(marker: &std::path::Path) {
    let path = format!("{}.initialize.jsonl", marker.display());
    let bytes = fs::read_to_string(path).unwrap();
    let frames = bytes.lines().collect::<Vec<_>>();
    assert_eq!(frames.len(), 1, "initialization must never be replayed");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(frames[0]).unwrap(),
        codeswitch_providers::codex_initialize(0, "0.1.0")
    );
}

#[test]
fn pinned_startup_suppression_allows_preparation_without_sending_model_input() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    startup_status_fixture(&f, "compliant", "remoteControl/status/changed");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let cancellation = Arc::new(AtomicBool::new(false));
    let mut prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        cancellation.clone(),
    )
    .unwrap();
    let exact_turn = prepared.frame_digest();
    prepared.poll_waiting().unwrap();
    one_exact_initialize(&marker);
    no_turn(&marker);
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    assert_eq!(prepared.frame_digest(), exact_turn);
    let saved = setup_snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(saved.stage, WorkerSetupStage::Ready);
    assert_eq!(saved.frame_digest.as_deref(), Some(exact_turn.as_str()));
    cancellation.store(true, Ordering::Release);
    assert!(prepared.poll_waiting().is_err());
    no_turn(&marker);
}

#[test]
fn startup_notification_despite_opt_out_rejects_setup_without_retry_or_turn() {
    for method in ["remoteControl/status/changed", "unexpected/startup"] {
        let f = Fixture::new(ChargeExposure::Unknown, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        startup_status_fixture(&f, "coalesced", method);
        let p = h.run_with_launch(&workspace, &command, &policy);
        assert!(PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .is_err());
        one_exact_initialize(&marker);
        no_turn(&marker);
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        assert_ne!(
            setup_snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
                .unwrap()
                .unwrap()
                .stage,
            WorkerSetupStage::Ready
        );
    }
}

#[test]
fn delayed_startup_notification_rejects_consent_wait_and_keeps_original_frame() {
    for method in ["remoteControl/status/changed", "unexpected/startup"] {
        let f = Fixture::new(ChargeExposure::Unknown, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        startup_status_fixture(&f, "preview", method);
        let p = h.run_with_launch(&workspace, &command, &policy);
        let mut prepared = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
        let exact_turn = prepared.frame_digest();
        prepared.poll_waiting().unwrap();
        fs::write(format!("{}.notify", marker.display()), b"notify").unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if prepared.poll_waiting().is_err() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "notification did not reject preview"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            prepared.poll_waiting().is_err(),
            "rejection must remain latched"
        );
        assert_eq!(prepared.frame_digest(), exact_turn);
        one_exact_initialize(&marker);
        no_turn(&marker);
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    }
}

#[test]
fn default_worker_preparation_does_not_adopt_fixture_publisher_trust() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let prepared = PreparedNativeWorkerTurn::prepare(
        &f.store,
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let error = prepared
        .drive(
            f.revision(),
            None,
            UserApprovalOptions::bounded(Duration::from_secs(2)).unwrap(),
            &ApprovalRegistry::default(),
        )
        .unwrap_err();
    assert!(error
        .to_string()
        .contains("publisher signature is not trusted"));
    no_turn(&marker);
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
}

#[test]
fn bridge_general_stop_after_admission_needs_no_tool_prompt() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "accepted_hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let cancellation = Arc::new(AtomicBool::new(false));
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        cancellation.clone(),
    )
    .unwrap();
    let registry = Arc::new(ApprovalRegistry::default());
    thread::scope(|scope| {
        let reader = registry.clone();
        let marker = &marker;
        let stopper = scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if marker.exists() {
                    let view = reader.views().unwrap().remove(0);
                    assert!(view.live && view.requests.is_empty() && view.commands.is_empty());
                    cancellation.store(true, Ordering::Release);
                    return;
                }
                assert!(Instant::now() < deadline);
                thread::sleep(Duration::from_millis(5));
            }
        });
        prepared
            .drive(
                f.revision(),
                None,
                UserApprovalOptions::bounded(Duration::from_secs(3)).unwrap(),
                &registry,
            )
            .unwrap();
        stopper.join().unwrap();
    });
    assert!(!registry.views().unwrap()[0].live);
    assert!(registry.views().unwrap()[0].requests.is_empty());
    let saved = codeswitch_orchestrator::native_dispatch::snapshot(
        &f.store,
        p.subject.run_id(),
        p.subject.action_id(),
    )
    .unwrap()
    .unwrap();
    assert!(saved.stop_requested && saved.terminal.is_some());
    assert_eq!(saved.effects, "unknown");
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
}

#[test]
fn setup_history_rejects_latest_projection_tampering_and_keeps_original_receipts() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    observe_starts(&f, false);
    let p = h.run_with_launch(&workspace, &command, &policy);
    let request = f.request(&p);
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request.clone(),
        configuration(&p, command.clone(), policy.clone()),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let key = format!(
        "native.worker.setup.v1:{}:{}",
        p.subject.run_id(),
        p.subject.action_id()
    );
    let command_id = format!("native-worker-setup-ready.{}", request.dispatch_id);
    let receipt = f
        .store
        .load_command_evidence(&key, &command_id)
        .unwrap()
        .unwrap();
    let mut forged = receipt.projection.clone();
    forged["revision"] = 3.into();
    forged["requestDigest"] = "f".repeat(64).into();
    f.store.commit(&key, 2, &id(), &forged, &[]).unwrap();
    assert!(setup_snapshot(&f.store, p.subject.run_id(), p.subject.action_id()).is_err());
    assert_eq!(
        f.store
            .load_command_evidence(&key, &command_id)
            .unwrap()
            .unwrap(),
        receipt
    );
    assert!(PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request,
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false))
    )
    .is_err());
    drop(prepared);
    no_turn(&marker);
    assert_eq!(
        fs::read_to_string(marker.with_extension("started"))
            .unwrap()
            .lines()
            .count(),
        1
    );
}

#[test]
fn prepared_bridge_retains_exact_frame_for_fresh_acknowledgment_and_one_submission() {
    let f = Fixture::new(ChargeExposure::Unknown, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    observe_starts(&f, false);
    let p = h.run_with_launch(&workspace, &command, &policy);
    let request = f.request(&p);
    let mut prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request.clone(),
        configuration(&p, command.clone(), policy.clone()),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    no_turn(&marker);
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    let frame_digest = prepared.frame_digest();
    let saved = setup_snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(saved.stage, WorkerSetupStage::Ready);
    assert_eq!(saved.frame_digest.as_deref(), Some(frame_digest.as_str()));
    assert_eq!(
        saved.native_session_id.as_deref(),
        prepared.native_session_id()
    );
    // An exact duplicate request cannot create another session before admission.
    assert!(PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request.clone(),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false))
    )
    .is_err());
    prepared.poll_waiting().unwrap();
    let ack = DirectedTurnAcknowledgment {
        id: Uuid::new_v4(),
        subject: p.subject.clone(),
        project_id: f.project,
        profile_id: request.profile_id,
        policy_revision: f.policy_revision(),
        request_hash: frame_digest.clone(),
        expires_at_ms: now() + 30_000,
        consumed_by: None,
    };
    f.setting(AdmissionSetting::Acknowledge(ack.clone()));
    let registry = ApprovalRegistry::default();
    prepared
        .drive(
            f.revision(),
            Some(ack.id),
            UserApprovalOptions::bounded(Duration::from_secs(2)).unwrap(),
            &registry,
        )
        .unwrap();
    let admission = f.admission().snapshot().unwrap();
    let attempt = &admission.attempts[&request.dispatch_id];
    assert_eq!(attempt.request_hash, frame_digest);
    assert_eq!(attempt.acknowledged_by, Some(ack.id));
    assert_eq!(
        admission.acknowledgments[&ack.id].consumed_by,
        Some(request.dispatch_id)
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
    assert_eq!(
        fs::read_to_string(marker.with_extension("started"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_ne!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
            .lease
            .state,
        LeaseState::Released
    );
}

#[test]
fn bridge_rejects_missing_or_foreign_exact_frame_consent_without_sending_input() {
    for wrong_ack in [false, true] {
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
        let ack = wrong_ack.then(|| DirectedTurnAcknowledgment {
            id: Uuid::new_v4(),
            subject: p.subject.clone(),
            project_id: f.project,
            profile_id: p.profile_id,
            policy_revision: f.policy_revision(),
            request_hash: "f".repeat(64),
            expires_at_ms: now() + 30_000,
            consumed_by: None,
        });
        if let Some(ack) = &ack {
            f.setting(AdmissionSetting::Acknowledge(ack.clone()));
        }
        assert!(prepared
            .drive(
                f.revision(),
                ack.map(|a| a.id),
                UserApprovalOptions::bounded(Duration::from_secs(2)).unwrap(),
                &ApprovalRegistry::default(),
            )
            .is_err());
        no_turn(&marker);
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        assert_eq!(f.action(&p).state, ExecutionActionState::Prepared);
    }
}

#[test]
fn bridge_routes_approve_deny_and_stop_through_actual_helper_without_releasing_unknown_effects() {
    for choice in [
        ToolDecision::ApproveOnce,
        ToolDecision::Deny,
        ToolDecision::Stop,
    ] {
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
        if choice == ToolDecision::ApproveOnce {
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
        }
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
        let registry = Arc::new(ApprovalRegistry::default());
        thread::scope(|scope| {
            let reader = registry.clone();
            let decision = scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    for view in reader.views().unwrap() {
                        if let Some(pending) =
                            view.requests.iter().find(|r| r.user_decision_available)
                        {
                            let input = ToolDecisionInput {
                                dispatch_id: view.dispatch_id,
                                approval_id: pending.approval_id,
                                expected_revision: view.revision,
                                identity_digest: pending.identity_digest.clone(),
                                command_id: id(),
                                choice,
                            };
                            assert_eq!(reader.decide(input.clone()).unwrap().request, input);
                            assert_eq!(reader.decide(input.clone()).unwrap().request, input);
                            return;
                        }
                    }
                    assert!(Instant::now() < deadline, "approval did not appear");
                    thread::sleep(Duration::from_millis(5));
                }
            });
            prepared
                .drive(
                    f.revision(),
                    None,
                    UserApprovalOptions::bounded(Duration::from_secs(3)).unwrap(),
                    &registry,
                )
                .unwrap();
            decision.join().unwrap();
        });
        assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
        assert_eq!(
            workspace.root().join("approval-tool-effect").exists(),
            choice == ToolDecision::ApproveOnce
        );
        if choice == ToolDecision::Stop {
            assert!(!workspace.root().join("approval-replies.jsonl").exists());
        } else {
            assert_eq!(
                fs::read_to_string(workspace.root().join("approval-replies.jsonl"))
                    .unwrap()
                    .lines()
                    .count(),
                1
            );
        }
        assert!(!registry.views().unwrap()[0].live);
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
    }
}

#[test]
fn bridge_stop_is_available_during_silent_handshake_and_before_or_after_preview() {
    for timing in ["before", "handshake", "preview"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        observe_starts(&f, timing == "handshake");
        let p = h.run_with_launch(&workspace, &command, &policy);
        let cancellation = Arc::new(AtomicBool::new(timing == "before"));
        let stopper = if timing == "handshake" {
            let cancellation = cancellation.clone();
            let started = marker.with_extension("started");
            Some(thread::spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(3);
                while !started.exists() {
                    assert!(Instant::now() < deadline);
                    thread::sleep(Duration::from_millis(5));
                }
                cancellation.store(true, Ordering::Release);
            }))
        } else {
            None
        };
        let result = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration(&p, command, policy),
            VolumeOperationOptions::default(),
            cancellation.clone(),
        );
        if let Some(stopper) = stopper {
            stopper.join().unwrap();
        }
        if timing == "preview" {
            let mut prepared = result.unwrap();
            cancellation.store(true, Ordering::Release);
            assert!(prepared.poll_waiting().is_err());
            cancellation.store(false, Ordering::Release);
            assert!(prepared.poll_waiting().is_err(), "Stop must stay latched");
        } else {
            assert!(result.is_err());
        }
        no_turn(&marker);
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        if timing == "before" {
            assert!(
                setup_snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
                    .unwrap()
                    .is_none()
            );
        }
    }
}

#[test]
fn bridge_rechecks_account_and_exact_configuration_before_any_model_input() {
    for change in ["configuration", "account", "plan", "policy", "profile"] {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let execution = workspace
            .execution_binding(&h.binding, &VolumeOperationOptions::default())
            .unwrap();
        let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
        observe_starts(&f, false);
        let p = h.run_with_launch(&workspace, &command, &policy);
        let mut configuration = configuration(&p, command, policy);
        if change == "configuration" {
            configuration.command.arguments.push("unqualified".into());
        }
        let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
            policy_fixture::admission(&f.store),
            &f.session,
            &execution,
            f.request(&p),
            configuration,
            VolumeOperationOptions::default(),
            Arc::new(AtomicBool::new(false)),
        );
        if change == "configuration" {
            assert!(prepared.is_err());
            assert!(!marker.with_extension("started").exists());
        } else {
            let mut prepared = prepared.unwrap();
            match change {
                "account" => f.disconnect(),
                "plan" => {
                    f.plan(PlanOperation::Stop);
                }
                "policy" => {
                    let mut policy = f.admission().snapshot().unwrap().policies[&f.project].clone();
                    policy.revision += 1;
                    f.setting(AdmissionSetting::SetProjectPolicy(policy));
                }
                "profile" => {
                    f.setting(AdmissionSetting::RevokeProfile {
                        profile_id: p.profile_id,
                    });
                }
                _ => unreachable!(),
            }
            assert!(prepared.poll_waiting().is_err());
        }
        no_turn(&marker);
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    }
}

#[test]
fn retained_expired_confirmation_keeps_original_owner_without_input_or_rearm() {
    use codeswitch_orchestrator::worker_turn_desktop::{WorkerTurnRegistry, WorkerTurnWaitOptions};
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let cancellation = Arc::new(AtomicBool::new(false));
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        cancellation.clone(),
    )
    .unwrap();
    let registry = WorkerTurnRegistry::default();
    let mut retained = registry.drive_retained(
        &f.store,
        &f.session,
        prepared,
        &ApprovalRegistry::default(),
        WorkerTurnWaitOptions::bounded(Duration::from_millis(80), Duration::from_secs(2)).unwrap(),
    );
    assert!(!retained.failed());
    assert!(!registry.views().unwrap()[0].live);
    no_turn(&marker);
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
    // A stale external atomic cannot rearm the opaque owner or its deadline.
    cancellation.store(false, Ordering::Release);
    retained.request_stop();
    assert!(cancellation.load(Ordering::Acquire));
    let limit = Instant::now() + Duration::from_secs(4);
    while retained.state().settlement_available {
        retained.poll_settlement();
        assert!(Instant::now() < limit);
        thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..3 {
        retained.request_stop();
        retained.poll_settlement();
    }
    assert!(!retained.state().settlement_available);
    assert!(!retained.state().execution_available && !retained.state().quiescence_verified);
    no_turn(&marker);
    assert_ne!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
            .lease
            .state,
        LeaseState::Released
    );
}

#[cfg(feature = "fixture-dispatch")]
fn retained_submitted_case(
    failure: Option<codeswitch_orchestrator::native_dispatch::FixtureDispatchFailure>,
) {
    use codeswitch_orchestrator::worker_turn_desktop::{
        WorkerTurnConfirmationInput, WorkerTurnRegistry, WorkerTurnWaitOptions,
    };
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let mut prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        f.request(&p),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    if let Some(failure) = failure {
        prepared.fixture_retained_ack_failure(failure);
    }
    let registry = Arc::new(WorkerTurnRegistry::default());
    thread::scope(|scope| {
        let reader = registry.clone();
        let user = scope.spawn(move || {
            let until = Instant::now() + Duration::from_secs(4);
            loop {
                if let Some(view) = reader
                    .views()
                    .unwrap()
                    .into_iter()
                    .find(|v| v.live && v.confirm_available)
                {
                    reader
                        .confirm(WorkerTurnConfirmationInput {
                            dispatch_id: view.dispatch_id,
                            expected_revision: view.revision,
                            review_digest: view.review_digest,
                            command_id: "retained-confirm".into(),
                            acknowledge_charge_exposure: true,
                        })
                        .unwrap();
                    return;
                }
                assert!(Instant::now() < until);
                thread::sleep(Duration::from_millis(5));
            }
        });
        let mut retained = registry.drive_retained(
            &f.store,
            &f.session,
            prepared,
            &ApprovalRegistry::default(),
            WorkerTurnWaitOptions::bounded(Duration::from_secs(4), Duration::from_secs(3)).unwrap(),
        );
        user.join().unwrap();
        assert_eq!(retained.failed(), failure.is_some());
        assert_eq!(retained.state().persistence_pending, failure.is_some());
        let before = codeswitch_orchestrator::native_dispatch::snapshot(
            &f.store,
            p.subject.run_id(),
            p.subject.action_id(),
        )
        .unwrap()
        .unwrap();
        if failure.is_none() {
            assert!(retained.state().terminal_observed);
            assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
        } else {
            no_turn(&marker);
        }
        let until = Instant::now() + Duration::from_secs(4);
        while retained.state().settlement_available {
            retained.poll_settlement();
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
        let after = codeswitch_orchestrator::native_dispatch::snapshot(
            &f.store,
            p.subject.run_id(),
            p.subject.action_id(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            serde_json::to_value(before).unwrap(),
            serde_json::to_value(after).unwrap(),
            "settlement must not retry or overwrite pending SQL"
        );
        assert!(!retained.state().quiescence_verified && !retained.state().execution_available);
        assert_ne!(
            ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
                .lease
                .state,
            LeaseState::Released
        );
        assert!(!registry.views().unwrap()[0].live);
        if failure.is_some() {
            no_turn(&marker);
        }
    });
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn retained_completed_turn_is_terminal_evidence_without_writer_release() {
    retained_submitted_case(None);
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn retained_before_commit_failure_keeps_exact_pending_observation_without_replay() {
    retained_submitted_case(Some(
        codeswitch_orchestrator::native_dispatch::FixtureDispatchFailure::BeforeCommit,
    ));
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn retained_lost_ack_keeps_exact_pending_observation_without_replay() {
    retained_submitted_case(Some(
        codeswitch_orchestrator::native_dispatch::FixtureDispatchFailure::AfterCommit,
    ));
}

#[test]
fn approval_registry_finishes_a_persistent_completed_child_and_preserves_actual_input_receipts() {
    use codeswitch_orchestrator::{approval_desktop::ApprovalTurnPhase, native_dispatch};
    use codeswitch_providers::TurnStatus;
    use codeswitch_runner::StopReason;
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let execution = workspace
        .execution_binding(&h.binding, &VolumeOperationOptions::default())
        .unwrap();
    let (command, policy, marker) =
        synthetic_command(&f, workspace.root(), "persistent_completion_completed");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let request = f.request(&p);
    let cancellation = Arc::new(AtomicBool::new(false));
    let prepared = PreparedNativeWorkerTurn::prepare_with_admission(
        policy_fixture::admission(&f.store),
        &f.session,
        &execution,
        request.clone(),
        configuration(&p, command, policy),
        VolumeOperationOptions::default(),
        cancellation.clone(),
    )
    .unwrap();
    // Completion is immediate when the original turn reaches the child. The
    // actual packaged runner controls all receipt ordering; no synthetic receipt
    // or claimed late-order assumption is inserted by this test.
    fs::write(
        format!("{}.complete", marker.display()),
        b"complete original turn",
    )
    .unwrap();
    let registry = ApprovalRegistry::default();
    prepared
        .drive(
            f.revision(),
            None,
            UserApprovalOptions::bounded(Duration::from_secs(3)).unwrap(),
            &registry,
        )
        .unwrap();
    let views = registry.views().unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].dispatch_id, request.dispatch_id);
    assert_eq!(views[0].phase, ApprovalTurnPhase::Finished);
    assert!(!views[0].live);
    assert!(
        views[0].requests.is_empty() && views[0].commands.is_empty() && views[0].error.is_none()
    );
    assert!(
        !cancellation.load(Ordering::Acquire),
        "provider completion did not require a User Stop"
    );
    let saved = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(saved.provider_status, Some(TurnStatus::Completed));
    assert!(saved.stop_requested && saved.input_written && saved.provider_accepted);
    assert!(saved.fault.is_none());
    assert_eq!(
        saved.terminal.as_ref().unwrap().reason,
        StopReason::StopRequested
    );
    assert_eq!(saved.effects, "unknown");
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_ne!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
            .lease
            .state,
        LeaseState::Released
    );
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
    assert_eq!(fs::read_to_string(&marker).unwrap().lines().count(), 1);
    assert!(!PathBuf::from(format!("{}.after-completion-input", marker.display())).exists());
    let delivered = super::native_dispatch::delivery(&f, &p).record;
    assert_eq!(delivered.state, ContextDeliveryState::ProviderAccepted);
    assert!(!delivered.whole_manifest_acknowledged);
    let reopened = Store::open(f.path(), &KEY).unwrap();
    let original = native_dispatch::snapshot(&reopened, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(original).unwrap(),
        serde_json::to_value(saved).unwrap()
    );
}
