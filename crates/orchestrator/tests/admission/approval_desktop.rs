//! Actual private-helper integration; native child, profile and mount are synthetic.
use super::{
    managed::ManagedHarness,
    native_dispatch::{native_session, synthetic_command},
    *,
};
use codeswitch_orchestrator::{
    approval_desktop::{
        history, ApprovalHistoryInput, ApprovalRegistry, ApprovalTurnPhase, ToolDecisionInput,
        ToolDecisionState,
    },
    native_dispatch::{ManagedNativeTurn, UserApprovalOptions},
    tool_approvals::{
        record_qualified_policy, QualifiedToolPolicyObservation, ToolDecision, ToolEffect,
    },
};
use std::{
    fs,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

#[test]
fn general_stop_cancels_actual_helper_without_an_approval_and_retains_unknown_effects() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "accepted_hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let turn = ManagedNativeTurn::submit_with_user_approvals(
        managed,
        &f.session,
        request.clone(),
        frame,
        transport,
        UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
    )
    .unwrap();
    let registry = Arc::new(ApprovalRegistry::default());
    let cancellation = Arc::new(AtomicBool::new(false));
    thread::scope(|scope| {
        let reader = registry.clone();
        let stop = cancellation.clone();
        let marker = &marker;
        let controls = scope.spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                let views = reader.views().unwrap();
                if let Some(view) = views.first() {
                    assert!(view.requests.is_empty() && view.commands.is_empty());
                    if fs::read_to_string(marker).is_ok_and(|s| s.lines().count() == 1) {
                        assert!(view.live);
                        // Navigation consumes display data only. General Stop
                        // does not need or invent a tool callback/decision ID.
                        drop(views);
                        stop.store(true, Ordering::Release);
                        stop.store(true, Ordering::Release);
                        return;
                    }
                }
                assert!(
                    Instant::now() < deadline,
                    "The synthetic turn never started"
                );
                thread::sleep(Duration::from_millis(5));
            }
        });
        registry
            .drive_with_cancellation(turn, cancellation)
            .unwrap();
        controls.join().unwrap();
    });
    let final_view = registry.views().unwrap().remove(0);
    assert!(!final_view.live);
    assert_eq!(final_view.phase, ApprovalTurnPhase::Finished);
    assert!(final_view.requests.is_empty() && final_view.commands.is_empty());
    assert_eq!(fs::read_to_string(marker).unwrap().lines().count(), 1);
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    assert!(!workspace.root().join("approval-tool-effect").exists());
    let native = codeswitch_orchestrator::native_dispatch::snapshot(
        &f.store,
        p.subject.run_id(),
        p.subject.action_id(),
    )
    .unwrap()
    .unwrap();
    assert!(native.stop_requested && native.terminal.is_some());
    assert!(native.input_written);
    assert_eq!(native.effects, "unknown");
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    assert_ne!(
        execution.runs[&p.subject.run_id()].lease.state,
        LeaseState::Released
    );
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
}

#[test]
fn desktop_owner_routes_real_approve_deny_stop_and_keeps_only_redacted_history() {
    for choice in [
        ToolDecision::ApproveOnce,
        ToolDecision::Deny,
        ToolDecision::Stop,
    ] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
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
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let turn = ManagedNativeTurn::submit_with_user_approvals(
            managed,
            &f.session,
            request.clone(),
            frame,
            transport,
            UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
        )
        .unwrap();
        let registry = Arc::new(ApprovalRegistry::default());
        let decision = thread::scope(|scope| {
            let reader = registry.clone();
            let controls = scope.spawn(move || {
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    // Navigation drops only a DTO. The actual turn stays in drive.
                    let views = reader.views().unwrap();
                    if let Some(view) = views
                        .iter()
                        .find(|v| v.requests.iter().any(|r| r.user_decision_available))
                    {
                        let pending = view
                            .requests
                            .iter()
                            .find(|r| r.user_decision_available)
                            .unwrap();
                        assert_eq!(
                            pending.approve_once_available,
                            choice == ToolDecision::ApproveOnce
                        );
                        let command = ToolDecisionInput {
                            dispatch_id: view.dispatch_id,
                            approval_id: pending.approval_id,
                            expected_revision: view.revision,
                            identity_digest: pending.identity_digest.clone(),
                            command_id: id(),
                            choice,
                        };
                        let copy = serde_json::to_value(view).unwrap();
                        assert!(copy.get("attempt").is_none());
                        for forbidden in [
                            "claimId",
                            "wireDigest",
                            "nativeIdentityDigest",
                            "profileHash",
                            "accountFingerprint",
                        ] {
                            assert!(!copy.to_string().contains(forbidden));
                        }
                        drop(views);
                        assert_eq!(reader.decide(command.clone()).unwrap().request, command);
                        assert_eq!(reader.decide(command.clone()).unwrap().request, command);
                        return command;
                    }
                    assert!(
                        Instant::now() < deadline,
                        "No desktop request appeared: {views:?}"
                    );
                    thread::sleep(Duration::from_millis(5));
                }
            });
            registry.drive(turn).unwrap();
            controls.join().unwrap()
        });
        let views = registry.views().unwrap();
        let final_view = &views[0];
        assert!(!final_view.live);
        assert_eq!(final_view.phase, ApprovalTurnPhase::Finished);
        assert_eq!(final_view.commands[0].state, ToolDecisionState::Applied);
        assert_eq!(final_view.commands[0].request, decision);
        assert!(final_view
            .requests
            .iter()
            .all(|r| !r.user_decision_available && !r.approve_once_available));
        assert_eq!(
            registry.decide(decision).unwrap().state,
            ToolDecisionState::Applied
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
        assert_eq!(
            workspace.root().join("approval-tool-effect").exists(),
            choice == ToolDecision::ApproveOnce
        );
        let saved = history(
            &f.store,
            &f.session,
            &ApprovalHistoryInput {
                project_id: Some(f.project),
                after: None,
                limit: 1,
            },
        )
        .unwrap();
        assert_eq!(saved.turns.len(), 1);
        assert_eq!(saved.turns[0].dispatch_id, request.dispatch_id);
        assert!(!saved.turns[0].live && saved.turns[0].commands.is_empty());
        assert!(saved.turns[0]
            .requests
            .iter()
            .all(|r| !r.user_decision_available && !r.approve_once_available));
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
    }
}

#[test]
fn history_pagination_filters_bounded_pages_and_fences_old_core_cursors() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn = ManagedNativeTurn::submit_with_user_approvals(
        managed,
        &f.session,
        request.clone(),
        frame,
        transport,
        UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let snapshot = loop {
        turn.tick().unwrap();
        if let Some(snapshot) = turn.tool_approvals().unwrap() {
            if !snapshot.requests.is_empty() {
                break snapshot;
            }
        }
        assert!(Instant::now() < deadline);
    };
    turn.cancel().unwrap();
    while turn.record().terminal.is_none() {
        turn.tick().unwrap();
        assert!(Instant::now() < deadline);
    }
    drop(turn);
    // Synthetic historical records test pagination only; these never create authority.
    for dispatch in [Uuid::from_u128(1), Uuid::from_u128(2)] {
        let mut copy = snapshot.clone();
        copy.revision = 1;
        copy.attempt.dispatch_id = dispatch;
        f.store
            .commit(
                &format!("native.tool.requests.v1:{dispatch}"),
                0,
                &id(),
                &serde_json::to_value(copy).unwrap(),
                &[],
            )
            .unwrap();
    }
    let first = history(
        &f.store,
        &f.session,
        &ApprovalHistoryInput {
            project_id: Some(Uuid::new_v4()),
            after: None,
            limit: 1,
        },
    )
    .unwrap();
    assert!(first.turns.is_empty() && first.next_cursor.is_some());
    let first = history(
        &f.store,
        &f.session,
        &ApprovalHistoryInput {
            project_id: Some(f.project),
            after: None,
            limit: 1,
        },
    )
    .unwrap();
    assert_eq!(first.turns.len(), 1);
    assert_eq!(first.turns[0].dispatch_id, Uuid::from_u128(1));
    assert_eq!(first.turns[0].phase, ApprovalTurnPhase::RetryRequired);
    let cursor = first.next_cursor.clone().unwrap();
    let next = history(
        &f.store,
        &f.session,
        &ApprovalHistoryInput {
            project_id: Some(f.project),
            after: Some(cursor.clone()),
            limit: 1,
        },
    )
    .unwrap();
    assert_eq!(next.turns[0].dispatch_id, Uuid::from_u128(2));
    assert!(history(
        &f.store,
        &f.session,
        &ApprovalHistoryInput {
            project_id: None,
            after: Some(cursor.clone()),
            limit: 1
        }
    )
    .is_err());
    let new = ExecutionAuthority::new(&f.store)
        .begin_core(
            &id(),
            ExecutionAuthority::new(&f.store)
                .snapshot()
                .unwrap()
                .revision,
        )
        .unwrap()
        .session;
    assert!(history(
        &f.store,
        &f.session,
        &ApprovalHistoryInput {
            project_id: Some(f.project),
            after: None,
            limit: 1
        }
    )
    .is_err());
    assert!(history(
        &f.store,
        &new,
        &ApprovalHistoryInput {
            project_id: Some(f.project),
            after: Some(cursor),
            limit: 1
        }
    )
    .is_err());
    let restarted = history(
        &f.store,
        &new,
        &ApprovalHistoryInput {
            project_id: Some(f.project),
            after: None,
            limit: 16,
        },
    )
    .unwrap();
    assert_eq!(restarted.turns.len(), 3);
    assert!(restarted
        .turns
        .iter()
        .flat_map(|v| &v.requests)
        .all(|r| !r.user_decision_available));
}
