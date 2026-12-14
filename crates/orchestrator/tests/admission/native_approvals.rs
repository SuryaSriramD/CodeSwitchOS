//! Opt-in managed owner, real helper pipes, synthetic child/mount/qualification.
//! The default native-dispatch stop policy remains covered by its existing suite.
use super::{
    managed::ManagedHarness,
    native_dispatch::{
        native_session, synthetic_command, synthetic_command_runtime, REVOCATION_RUNTIME_MS,
    },
    *,
};
#[cfg(feature = "fixture-dispatch")]
use codeswitch_orchestrator::native_dispatch::FixtureDispatchFailure;
use codeswitch_orchestrator::{
    native_dispatch::{ManagedNativeTurn, NativeDispatchRecord, UserApprovalOptions},
    tool_approvals::*,
};
use std::{
    fs,
    time::{Duration, Instant},
};

fn qualify(f: &Fixture, p: &Prepared) {
    super::tool_approvals::save_scope(f, true);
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
                cwd: p.protocol_profile.cwd().to_str().unwrap().into(),
            }],
            Uuid::new_v4(),
            now() + 30_000,
        )
        .unwrap(),
    )
    .unwrap();
}
fn waiting(turn: &mut ManagedNativeTurn<'_, '_, '_>) -> ToolApprovalSnapshot {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let record = turn.tick().unwrap();
        assert!(!record.stop_requested, "{record:?}");
        if let Some(snapshot) = turn.tool_approvals().unwrap() {
            if !snapshot.requests.is_empty() {
                return snapshot;
            }
        }
        assert!(Instant::now() < deadline, "approval did not arrive");
    }
}
fn terminal(turn: &mut ManagedNativeTurn<'_, '_, '_>) -> NativeDispatchRecord {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let record = turn.tick().unwrap();
        if record.terminal.is_some() {
            return record;
        }
        assert!(Instant::now() < deadline, "task did not terminate");
    }
}
fn decision(
    turn: &mut ManagedNativeTurn<'_, '_, '_>,
    snapshot: &ToolApprovalSnapshot,
    choice: ToolDecision,
) -> String {
    let record = snapshot.requests.values().next().unwrap();
    let command = id();
    let committed = turn
        .decide_tool(
            &Actor::User,
            &command,
            snapshot.revision,
            record.id,
            &record.identity_digest,
            choice,
        )
        .unwrap();
    assert_eq!(committed.requests[&record.id].decision, Some(choice));
    command
}

#[test]
fn managed_user_approve_deny_and_stop_preserve_separate_delivery_and_effect_facts() {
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
            qualify(&f, &p);
        }
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let runtime = transport.remaining_runtime();
        assert!(runtime <= Duration::from_secs(10));
        assert!(transport.remaining_runtime() <= runtime);
        let mut turn = ManagedNativeTurn::submit_with_user_approvals(
            managed,
            &f.session,
            request.clone(),
            frame,
            transport,
            UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
        )
        .unwrap();
        let observed = waiting(&mut turn);
        let record = observed.requests.values().next().unwrap();
        assert_eq!(record.response, ResponseState::None);
        assert!(!workspace.root().join("approval-replies.jsonl").exists());
        assert!(turn
            .decide_tool(
                &Actor::Supervisor {
                    team_id: f.team.to_string(),
                    generation: 1
                },
                &id(),
                observed.revision,
                record.id,
                &record.identity_digest,
                ToolDecision::ApproveOnce
            )
            .is_err());
        let command = decision(&mut turn, &observed, choice);
        let receipt = turn
            .decide_tool(
                &Actor::User,
                &command,
                observed.revision,
                record.id,
                &record.identity_digest,
                choice,
            )
            .unwrap();
        assert_eq!(receipt.requests[&record.id].decision, Some(choice));
        let ended = terminal(&mut turn);
        assert_eq!(ended.effects, "unknown");
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        assert_eq!(
            f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
            AdmissionState::Claimed
        );
        let final_view = turn.tool_approvals().unwrap().unwrap();
        let result = &final_view.requests[&record.id];
        if choice == ToolDecision::Stop {
            assert_eq!(result.response, ResponseState::None);
            assert!(!workspace.root().join("approval-replies.jsonl").exists());
        } else {
            assert_eq!(result.response, ResponseState::Written);
            assert!(result.written.is_some() && result.native_resolved);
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
        let delivery = super::native_dispatch::delivery(&f, &p).record;
        assert_eq!(delivery.state, ContextDeliveryState::ProviderAccepted);
        assert_eq!(
            delivery.evidence.len(),
            2,
            "tool reply cannot add Included evidence"
        );
        assert!(turn
            .decide_tool(
                &Actor::User,
                &id(),
                final_view.revision,
                record.id,
                &record.identity_digest,
                ToolDecision::ApproveOnce
            )
            .is_err());
    }
}

#[test]
fn managed_wait_expiry_and_account_revocation_stop_without_native_reply() {
    for reason in ["expiry", "account"] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command_runtime(
            &f,
            workspace.root(),
            "approval_transport",
            REVOCATION_RUNTIME_MS,
        );
        let p = h.run_with_launch(&workspace, &command, &policy);
        qualify(&f, &p);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let limit = if reason == "expiry" {
            Duration::from_millis(250)
        } else {
            Duration::from_secs(4)
        };
        let mut turn = ManagedNativeTurn::submit_with_user_approvals(
            managed,
            &f.session,
            request,
            frame,
            transport,
            UserApprovalOptions::bounded(limit).unwrap(),
        )
        .unwrap();
        let observed = waiting(&mut turn);
        let record = observed.requests.values().next().unwrap();
        if reason == "expiry" {
            std::thread::sleep(Duration::from_millis(270));
        } else {
            decision(&mut turn, &observed, ToolDecision::ApproveOnce);
            // Warm (about 6 s) and revoke inside the 10 s protocol heartbeat. The fixture
            // store's own 11 s re-warm is deferred until the turn has stopped.
            f.disconnect_with(&f.disconnector());
        }
        assert!(turn.tick().is_err());
        if reason == "account" {
            // The revocation went through a second store handle; re-warm this one now
            // that the turn is stopping and its heartbeat no longer matters.
            provider_fixture::warm_store(&f.store);
        }
        let ended = terminal(&mut turn);
        assert!(ended.stop_requested);
        assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
        let after = turn.tool_approvals().unwrap().unwrap();
        assert_eq!(
            after.requests[&record.id].validity,
            RequestValidity::Interrupted
        );
        assert!(after.requests[&record.id].written.is_none());
        assert!(!workspace.root().join("approval-replies.jsonl").exists());
        assert!(!workspace.root().join("approval-tool-effect").exists());
    }
}

#[test]
fn opt_in_does_not_supply_a_missing_qualified_tool_ceiling() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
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
        request,
        frame,
        transport,
        UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
    )
    .unwrap();
    let observed = waiting(&mut turn);
    let record = observed.requests.values().next().unwrap();
    assert!(turn
        .decide_tool(
            &Actor::User,
            &id(),
            observed.revision,
            record.id,
            &record.identity_digest,
            ToolDecision::ApproveOnce
        )
        .is_err());
    assert_eq!(
        turn.tool_approvals().unwrap().unwrap().revision,
        observed.revision
    );
    assert!(!turn.record().stop_requested);
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    decision(&mut turn, &observed, ToolDecision::Deny);
    terminal(&mut turn);
    assert!(!workspace.root().join("approval-tool-effect").exists());
}

#[cfg(feature = "fixture-dispatch")]
#[test]
fn failed_initial_request_commit_retains_inspected_identity_and_records_interrupted_request() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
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
            request,
            frame,
            transport,
            UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
        )
        .unwrap();
        turn.fixture_fail_once("toolRequestObserved", point)
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if turn.tick().is_err() {
                break;
            }
            assert!(Instant::now() < deadline);
        }
        assert_eq!(
            turn.tool_approvals().unwrap().is_none(),
            point == FixtureDispatchFailure::BeforeCommit
        );
        let ended = terminal(&mut turn);
        assert!(ended.stop_requested);
        let saved = turn.tool_approvals().unwrap().unwrap();
        assert_eq!(saved.requests.len(), 1);
        let record = saved.requests.values().next().unwrap();
        assert_eq!(record.validity, RequestValidity::Interrupted);
        assert_eq!(record.response, ResponseState::None);
        assert_eq!(
            ended.approval_request.as_ref().unwrap()["approvalId"],
            serde_json::json!(record.id)
        );
        assert!(!workspace.root().join("approval-replies.jsonl").exists());
    }
}

#[cfg(feature = "fixture-dispatch")]
#[test]
fn lost_written_ack_preserves_exact_late_facts_without_resending_approved_effect() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) = synthetic_command(&f, workspace.root(), "approval_transport");
    let p = h.run_with_launch(&workspace, &command, &policy);
    qualify(&f, &p);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn = ManagedNativeTurn::submit_with_user_approvals(
        managed,
        &f.session,
        request,
        frame,
        transport,
        UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
    )
    .unwrap();
    let observed = waiting(&mut turn);
    let record = observed.requests.values().next().unwrap();
    decision(&mut turn, &observed, ToolDecision::ApproveOnce);
    turn.fixture_fail_once("toolResponseWritten", FixtureDispatchFailure::AfterCommit)
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if turn.tick().is_err() {
            break;
        }
        assert!(Instant::now() < deadline);
    }
    let durable = turn.tool_approvals().unwrap().unwrap();
    assert_eq!(
        durable.requests[&record.id].response,
        ResponseState::Written
    );
    let ended = terminal(&mut turn);
    assert_eq!(ended.effects, "unknown");
    let final_view = turn.tool_approvals().unwrap().unwrap();
    assert_eq!(
        final_view.requests[&record.id].written,
        durable.requests[&record.id].written
    );
    assert_eq!(
        fs::read_to_string(workspace.root().join("approval-replies.jsonl"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    assert!(workspace.root().join("approval-tool-effect").exists());
    assert_eq!(
        super::native_dispatch::delivery(&f, &p)
            .record
            .evidence
            .len(),
        2
    );
}

#[cfg(feature = "fixture-dispatch")]
#[test]
fn decision_poll_persistence_failure_stops_before_any_response_and_retains_resolution() {
    let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new_tool_scoped(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, _) =
        synthetic_command(&f, workspace.root(), "approval_transport_resolved");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn = ManagedNativeTurn::submit_with_user_approvals(
        managed,
        &f.session,
        request,
        frame,
        transport,
        UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
    )
    .unwrap();
    let observed = waiting(&mut turn);
    let record = observed.requests.values().next().unwrap();
    turn.fixture_fail_once("toolRequestResolved", FixtureDispatchFailure::BeforeCommit)
        .unwrap();
    fs::write(
        workspace.root().join("invalidate-approval"),
        b"resolve this exact request",
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        // Wrong optimistic revision prevents any decision before the new output
        // arrives. The decision route must still poll and persist that output.
        let result = turn.decide_tool(
            &Actor::User,
            &id(),
            u64::MAX,
            record.id,
            &record.identity_digest,
            ToolDecision::Deny,
        );
        match result {
            Err(Error::Persistence(_)) => break,
            Err(Error::StaleRevision { .. }) => {}
            other => panic!("unexpected decision result: {other:?}"),
        }
        assert!(Instant::now() < deadline);
    }
    assert!(turn.tool_approvals().unwrap().unwrap().requests[&record.id]
        .decision
        .is_none());
    let ended = terminal(&mut turn);
    assert!(ended.stop_requested);
    let after = turn.tool_approvals().unwrap().unwrap();
    assert!(after.requests[&record.id].native_resolved);
    assert!(after.requests[&record.id].written.is_none());
    assert!(!workspace.root().join("approval-replies.jsonl").exists());
    assert!(!workspace.root().join("approval-tool-effect").exists());
}

#[test]
fn buffered_native_invalidation_after_user_decision_is_polled_before_reply_preparation_or_write() {
    for scenario in [
        "approval_transport_resolved",
        "approval_transport_item",
        "approval_transport_turn",
    ] {
        let f = Fixture::tool_scoped(ChargeExposure::SubscriptionOnly, 2);
        let h = ManagedHarness::new_tool_scoped(&f);
        let volume = h.volume();
        let workspace = h.prepare(&volume);
        let (command, policy, _) = synthetic_command(&f, workspace.root(), scenario);
        let p = h.run_with_launch(&workspace, &command, &policy);
        qualify(&f, &p);
        let managed = h.wrapper(&workspace);
        let request = f.request(&p);
        let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
        let mut turn = ManagedNativeTurn::submit_with_user_approvals(
            managed,
            &f.session,
            request,
            frame,
            transport,
            UserApprovalOptions::bounded(Duration::from_secs(4)).unwrap(),
        )
        .unwrap();
        let observed = waiting(&mut turn);
        let record = observed.requests.values().next().unwrap();
        decision(&mut turn, &observed, ToolDecision::ApproveOnce);
        fs::write(
            workspace.root().join("invalidate-approval"),
            b"invalidate before next tick",
        )
        .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !workspace
            .root()
            .join("approval-invalidation-emitted")
            .exists()
        {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        // No intervening tick/poll consumes the native invalidation. The next
        // tick must read it before it can prepare or write the committed reply.
        let _ = turn.tick();
        let ended = terminal(&mut turn);
        assert!(ended.stop_requested, "{scenario}");
        let after = turn.tool_approvals().unwrap().unwrap();
        assert!(after.requests[&record.id].written.is_none());
        assert_ne!(
            after.requests[&record.id].validity,
            RequestValidity::Pending
        );
        assert!(
            !workspace.root().join("approval-replies.jsonl").exists(),
            "{scenario}"
        );
        assert!(
            !workspace.root().join("approval-tool-effect").exists(),
            "{scenario}"
        );
    }
}
