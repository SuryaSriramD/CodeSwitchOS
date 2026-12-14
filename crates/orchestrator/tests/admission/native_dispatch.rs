//! Real packaged watchdog and synthetic native child, with real durable managed
//! admission services. Mount/profile qualification is explicitly fabricated.
//! Build codeswitch-runner before this suite, or set CODESWITCH_RUNNER_TEST_HELPER.
use super::managed::ManagedHarness;
use super::*;
use codeswitch_orchestrator::native_dispatch::{self, ManagedNativeTurn, NativeDispatchRecord};
use codeswitch_orchestrator::native_transport::*;
use codeswitch_providers::TurnStatus;
use codeswitch_runner::*;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, Instant},
};

pub(super) fn packaged_helper() -> PathBuf {
    let path = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("codeswitch-runner")
        });
    assert!(path.is_absolute() && path.is_file(),
        "Build codeswitch-runner --bin codeswitch-runner before admission pipe tests, or set CODESWITCH_RUNNER_TEST_HELPER");
    path
}

fn ready_control(
    transport: &mut NativeTransport,
    frame: OutboundFrame,
    mut expected: impl FnMut(&SessionEvent) -> bool,
    needs_response: bool,
) {
    transport.queue_control(&frame).unwrap();
    let (mut written, mut response) = (false, !needs_response);
    let deadline = Instant::now() + Duration::from_secs(4);
    while !(written && response) {
        // Synthetic handshake gate only. Every model-input chunk below is gated
        // by the real ManagedNativeTurn admission guard.
        transport
            .write_next_chunk(|chunk| {
                assert_ne!(chunk.operation(), OutboundOperation::StartTurn);
                Ok(())
            })
            .unwrap();
        for event in transport.poll() {
            match event {
                TransportEvent::FrameWritten(_) => written = true,
                TransportEvent::Session { event, .. } => response |= expected(&event),
                TransportEvent::Fault(error) => panic!("handshake failed: {error}"),
                TransportEvent::Terminal(terminal) => panic!("early terminal: {terminal:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline, "handshake timed out");
    }
}

pub(super) fn synthetic_command(
    f: &Fixture,
    root: &Path,
    scenario: &str,
) -> (RunnerCommand, RunnerPolicy, PathBuf) {
    synthetic_command_runtime(f, root, scenario, 10_000)
}

/// Same synthetic runner with a longer lifetime, for revocation fixtures whose
/// `Fixture::disconnect` census takes about 17 s before the next tick.
pub(super) const REVOCATION_RUNTIME_MS: u64 = 120_000;

pub(super) fn synthetic_command_runtime(
    f: &Fixture,
    root: &Path,
    scenario: &str,
    max_runtime_ms: u64,
) -> (RunnerCommand, RunnerPolicy, PathBuf) {
    let provider = f.directory.path().join("native-child.py");
    fs::write(
        &provider,
        include_bytes!("../fixtures/native_transport_helper.py"),
    )
    .unwrap();
    let marker = f.directory.path().join("native-turns");
    (
        RunnerCommand {
            program: "/usr/bin/python3".into(),
            arguments: vec![
                provider.to_str().unwrap().into(),
                "provider".into(),
                scenario.into(),
                marker.to_str().unwrap().into(),
            ],
            working_directory: root.into(),
            environment: BTreeMap::new(),
        },
        RunnerPolicy {
            // A long-lived fixture is not ticked during its slow disconnect, so the heartbeat window grows to the protocol maximum (10 s).
            heartbeat_timeout_ms: if max_runtime_ms > 10_000 { 10_000 } else { 2_000 },
            max_runtime_ms,
            stop_grace_ms: 50,
            max_output_bytes: MAX_CAPTURE_BYTES,
            io_mode: RunnerIoMode::Duplex,
        },
        marker,
    )
}

fn runner_launch(
    f: &Fixture,
    prepared: &Prepared,
    request: &AdmitRequest,
    binding: &TurnBinding,
    command: RunnerCommand,
    policy: RunnerPolicy,
) -> RunnerLaunch {
    RunnerLaunch {
        protocol_version: PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
            run_id: prepared.subject.run_id(),
            action_id: prepared.subject.action_id(),
            dispatch_id: request.dispatch_id,
            runner_instance: prepared.runner,
            scope: RunnerScope::ProjectWriter {
                generation: prepared.subject.generation(),
            },
            authority_digest: binding.authority_digest.clone(),
        },
        command,
        policy,
    }
}

pub(super) fn native_session(
    f: &Fixture,
    prepared: &Prepared,
    managed: &ManagedWorkerAdmission<'_, '_>,
    request: &AdmitRequest,
    command: RunnerCommand,
    policy: RunnerPolicy,
) -> (NativeTransport, OutboundFrame) {
    let turn = managed.prepare_turn(&f.session, request).unwrap();
    let launch = runner_launch(f, prepared, request, &turn.binding, command, policy);
    managed.verify_launch(&f.session, request, &launch).unwrap();
    let runner = RunnerClient::launch_anchored(
        &packaged_helper(),
        launch,
        managed.workspace().directory_fd(),
    )
    .unwrap();
    let mut transport = NativeTransport::attach(
        runner,
        CodexSession::new(prepared.protocol_profile.clone())
            .unwrap()
            .into(),
    )
    .unwrap();
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let initialize = session.initialize("0.1.0").unwrap();
    ready_control(
        &mut transport,
        initialize,
        |e| matches!(e, SessionEvent::Initialized),
        true,
    );
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let initialized = session.initialized_notification().unwrap();
    ready_control(&mut transport, initialized, |_| false, false);
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let open = session.open_session(None).unwrap();
    ready_control(
        &mut transport,
        open,
        |e| matches!(e, SessionEvent::SessionOpened { .. }),
        true,
    );
    let frame = transport
        .prepare_turn(
            TurnIntent::new(turn.binding, &prepared.protocol_profile, turn.input, id()).unwrap(),
        )
        .unwrap();
    (transport, frame)
}

pub(super) fn delivery(f: &Fixture, p: &Prepared) -> ContextDeliverySnapshot {
    ContextDeliveryService::new(&f.store)
        .snapshot(p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap()
}
pub(super) fn until(
    turn: &mut ManagedNativeTurn<'_, '_, '_>,
    expected: impl Fn(&NativeDispatchRecord) -> bool,
) -> NativeDispatchRecord {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let record = turn.tick().unwrap();
        if expected(&record) {
            return record;
        }
        assert!(
            Instant::now() < deadline,
            "native dispatch did not reach expected boundary: {record:?}"
        );
    }
}
fn marker_count(marker: &Path) -> usize {
    fs::read_to_string(marker)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

#[test]
fn changed_launch_command_or_policy_cannot_enter_managed_dispatch() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let prepared = managed.prepare_turn(&f.session, &request).unwrap();
    let launch = runner_launch(&f, &p, &request, &prepared.binding, command, policy);
    managed
        .verify_launch(&f.session, &request, &launch)
        .unwrap();
    for change in ["program", "arguments", "environment", "policy"] {
        let mut altered = launch.clone();
        match change {
            "program" => altered.command.program = "/usr/bin/false".into(),
            "arguments" => altered.command.arguments.push("unqualified".into()),
            "environment" => {
                altered
                    .command
                    .environment
                    .insert("UNQUALIFIED".into(), "value".into());
            }
            "policy" => altered.policy.max_runtime_ms -= 1_000,
            _ => unreachable!(),
        }
        assert!(
            managed
                .verify_launch(&f.session, &request, &altered)
                .is_err(),
            "accepted changed {change}"
        );
        assert!(f.admission().snapshot().unwrap().attempts.is_empty());
        assert_eq!(f.action(&p).state, ExecutionActionState::Prepared);
        assert_eq!(marker_count(&marker), 0);
    }
}

#[test]
fn managed_native_turn_persists_actual_delivery_without_promoting_success() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "normal");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request.clone(), frame, transport).unwrap();
    assert!(!turn.record().input_written && !turn.record().provider_accepted);
    assert_eq!(delivery(&f, &p).record.state, ContextDeliveryState::Queued);
    let record = until(&mut turn, |record| record.terminal.is_some());
    assert!(record.input_written && record.provider_accepted);
    assert_eq!(record.provider_status, Some(TurnStatus::Completed));
    assert_eq!(record.effects, "unknown");
    assert!(record.fault.is_none(), "{record:?}");
    let delivered = delivery(&f, &p).record;
    assert_eq!(delivered.state, ContextDeliveryState::ProviderAccepted);
    assert!(matches!(
        delivered.evidence[0].kind,
        DeliveryEvidenceKind::Included { .. }
    ));
    assert!(matches!(
        delivered.evidence[1].kind,
        DeliveryEvidenceKind::ProviderAccepted { .. }
    ));
    assert!(!delivered.whole_manifest_acknowledged && delivered.acknowledged_event_ids.is_empty());
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
    assert_eq!(marker_count(&marker), 1);
    let persisted = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(persisted.revision, record.revision);
    assert!(persisted.terminal.unwrap().output.stdout_base64.is_empty());
    assert_eq!(turn.tick().unwrap().revision, record.revision);
    assert_eq!(marker_count(&marker), 1);
}

#[test]
fn revoked_managed_native_turn_stops_before_any_model_input_and_never_requeues() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    f.disconnect();
    let record = until(&mut turn, |record| record.terminal.is_some());
    assert!(record.stop_requested && record.fault.is_some());
    assert!(!record.input_written && !record.provider_accepted);
    assert_eq!(record.effects, "unknown");
    assert_eq!(delivery(&f, &p).record.state, ContextDeliveryState::Queued);
    assert_eq!(marker_count(&marker), 0);
    let revision = record.revision;
    assert_eq!(turn.tick().unwrap().revision, revision);
    assert_eq!(marker_count(&marker), 0);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}

#[test]
fn core_restart_preserves_native_receipts_but_cannot_replay_the_claimed_turn() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "accepted_hang");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request.clone(), frame, transport).unwrap();
    let accepted = until(&mut turn, |record| {
        record.provider_accepted && record.input_written
    });
    assert_eq!(marker_count(&marker), 1);
    let authority = ExecutionAuthority::new(&f.store);
    let restarted = authority
        .begin_core(&id(), authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(turn.tick().is_err());
    // Runtime cancellation happens immediately, but a fenced core cannot
    // publish an uncommitted stop flag as part of the durable record.
    assert_eq!(
        serde_json::to_value(turn.record()).unwrap(),
        serde_json::to_value(&accepted).unwrap()
    );
    drop(turn); // Owned helper/child cleanup; old generation cannot persist new observations.
    let historical = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(historical.revision, accepted.revision);
    assert!(historical.input_written && historical.provider_accepted);
    assert_eq!(historical.effects, "unknown");
    let delivered = delivery(&f, &p);
    assert!(delivered.recovery_required);
    assert_eq!(
        delivered.record.state,
        ContextDeliveryState::ProviderAccepted
    );
    assert!(h
        .wrapper(&workspace)
        .prepare_turn(&restarted, &request)
        .is_err());
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    assert_eq!(marker_count(&marker), 1);
}

#[test]
fn native_approval_is_recorded_redacted_and_stopped_without_acceptance_or_tool_effects() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "approval");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let dispatch_id = request.dispatch_id;
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    let record = until(&mut turn, |record| record.terminal.is_some());
    assert!(
        record.stop_requested && record.fault.is_none(),
        "{record:?}"
    );
    assert!(record.input_written && record.provider_accepted);
    assert_eq!(record.effects, "unknown");
    assert!(record.provider_status.is_none());
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
    assert_eq!(
        f.admission().snapshot().unwrap().attempts[&dispatch_id].state,
        AdmissionState::Claimed
    );
    assert_eq!(marker_count(&marker), 1);
    assert!(!marker.with_extension("approval-reply").exists());
    assert!(!marker.with_extension("tool-effect").exists());

    let persisted = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    let approval = persisted.approval_request.as_ref().unwrap();
    assert_eq!(approval["requestId"], 87);
    assert_eq!(approval["itemId"], "tool-approval");
    assert_eq!(approval["nativeTurnId"], "native-turn");
    assert_eq!(
        approval["nativeSessionId"],
        persisted.native_session_id.as_deref().unwrap()
    );
    assert_eq!(approval["cwd"], workspace.root().to_str().unwrap());
    assert_eq!(approval["command"], "printf awaiting-review; [REDACTED]");
    assert_eq!(approval["reason"], "[REDACTED]");
    assert_eq!(approval["responseAvailable"], false);
    for field in ["requestDigest", "itemDigest"] {
        assert_eq!(approval[field].as_str().unwrap().len(), 64);
    }
    let terminal = persisted.terminal.as_ref().unwrap();
    assert_eq!(terminal.reason, StopReason::StopRequested);
    assert!(terminal.output.stdout_base64.is_empty() && terminal.output.stderr_base64.is_empty());

    let events = f.store.replay(&f.project.to_string(), 0, 1_000).unwrap();
    let native: Vec<_> = events
        .iter()
        .filter(|event| event.kind == "nativeDispatchObserved")
        .collect();
    assert!(native
        .iter()
        .any(|event| event.payload["kind"] == "approvalBlocked"));
    assert!(native
        .iter()
        .any(|event| event.payload["kind"] == "stderrObserved"
            && event.payload["payload"]["contentRetained"] == false));
    assert_eq!(
        native
            .iter()
            .filter(
                |event| event.payload["payload"]["observation"]["kind"] == "textBytesObserved"
                    && event.payload["payload"]["observation"]["contentRetained"] == false
            )
            .count(),
        2
    );
    let stored = format!(
        "{}{}",
        serde_json::to_string(&events).unwrap(),
        serde_json::to_string(&persisted).unwrap()
    );
    for fragment in [
        "private-delta-left-fragment",
        "private-delta-right-fragment",
        "private-stderr-left-fragment",
        "private-stderr-right-fragment",
        "fixturecommand0123456789",
        "fixtureapproval0123456789",
    ] {
        assert!(
            !stored.contains(fragment),
            "raw fixture fragment persisted: {fragment}"
        );
    }
    assert_eq!(
        delivery(&f, &p).record.state,
        ContextDeliveryState::ProviderAccepted
    );
    assert!(!delivery(&f, &p).record.whole_manifest_acknowledged);
}

fn release_completion(marker: &Path) {
    fs::write(
        format!("{}.complete", marker.display()),
        b"explicit fixture completion",
    )
    .unwrap();
}

fn assert_completed_owner(
    f: &Fixture,
    p: &Prepared,
    request: &AdmitRequest,
    marker: &Path,
    record: &NativeDispatchRecord,
    status: TurnStatus,
) {
    assert_eq!(record.provider_status, Some(status.clone()));
    assert!(record.input_written && record.provider_accepted && record.stop_requested);
    assert!(record.fault.is_none(), "{record:?}");
    assert_eq!(record.effects, "unknown");
    let terminal = record.terminal.as_ref().expect("original runner must stop");
    assert_eq!(terminal.reason, StopReason::StopRequested);
    assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
    assert_eq!(marker_count(marker), 1);
    assert!(!PathBuf::from(format!("{}.after-completion-input", marker.display())).exists());
    assert_eq!(
        delivery(f, p).record.state,
        ContextDeliveryState::ProviderAccepted
    );
    assert!(!delivery(f, p).record.whole_manifest_acknowledged);
    assert_eq!(f.action(p).state, ExecutionActionState::Unknown);
    let admission = f.admission().snapshot().unwrap();
    assert_eq!(admission.attempts.len(), 1);
    assert_eq!(
        admission.attempts[&request.dispatch_id].state,
        AdmissionState::Claimed
    );
    assert_ne!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap().runs[&p.subject.run_id()]
            .lease
            .state,
        LeaseState::Released
    );
    let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
    let native = events
        .iter()
        .filter(|event| event.kind == "nativeDispatchObserved")
        .collect::<Vec<_>>();
    let completions = native
        .iter()
        .enumerate()
        .filter(|(_, event)| {
            event.payload["kind"] == "providerObserved"
                && event.payload["payload"]["observation"]["body"]["kind"] == "turnCompleted"
        })
        .collect::<Vec<_>>();
    let stops = native
        .iter()
        .enumerate()
        .filter(|(_, event)| event.payload["kind"] == "providerTurnCompletedStopRequested")
        .collect::<Vec<_>>();
    assert_eq!(
        completions.len(),
        1,
        "one exact provider completion must persist"
    );
    assert_eq!(
        stops.len(),
        1,
        "one original completion Stop notice must persist"
    );
    assert!(
        completions[0].0 < stops[0].0,
        "completion evidence must precede its Stop notice"
    );
    assert_eq!(
        completions[0].1.payload["payload"]["observation"]["body"]["status"],
        serde_json::to_value(status).unwrap()
    );
    assert_eq!(
        native
            .iter()
            .filter(|event| event.payload["kind"] == "childInputWritten")
            .count(),
        1
    );
    assert_eq!(
        native
            .iter()
            .filter(|event| event.payload["kind"] == "providerAccepted")
            .count(),
        1
    );
    assert_eq!(
        native
            .iter()
            .filter(|event| event.payload["kind"] == "observationPersistenceStopRequested")
            .count(),
        0,
        "a persistence retry must preserve the earlier fault-free completion Stop"
    );
    let reopened = Store::open(f.path(), &KEY).unwrap();
    assert_eq!(
        serde_json::to_value(
            native_dispatch::snapshot(&reopened, p.subject.run_id(), p.subject.action_id())
                .unwrap()
                .unwrap()
        )
        .unwrap(),
        serde_json::to_value(record).unwrap()
    );
    assert_eq!(
        serde_json::to_value(reopened.replay(&f.project.to_string(), 0, 1000).unwrap()).unwrap(),
        serde_json::to_value(events).unwrap()
    );
}

fn persistent_completion(status: TurnStatus, user_stop_after_completion: bool) {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let suffix = match status {
        TurnStatus::Completed => "completed",
        TurnStatus::Failed => "failed",
        TurnStatus::Interrupted => "interrupted",
        _ => unreachable!(),
    };
    let (command, policy, marker) = synthetic_command(
        &f,
        workspace.root(),
        &format!("persistent_completion_{suffix}"),
    );
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request.clone(), frame, transport).unwrap();
    let before = until(&mut turn, |r| r.input_written && r.provider_accepted);
    assert!(
        before.provider_status.is_none() && !before.stop_requested && before.terminal.is_none()
    );
    release_completion(&marker);
    let completed = until(&mut turn, |r| r.provider_status.is_some());
    // Baseline-red oracle: the unpatched dispatcher records completion but never
    // requests Stop, leaving this deliberately persistent child/registry alive.
    assert!(
        completed.stop_requested,
        "exact provider completion must stop its one-turn owner"
    );
    assert!(completed.fault.is_none());
    if user_stop_after_completion {
        turn.cancel().unwrap();
    }
    let record = until(&mut turn, |r| r.terminal.is_some());
    assert_completed_owner(&f, &p, &request, &marker, &record, status);
    assert_eq!(turn.tick().unwrap().revision, record.revision);
    if user_stop_after_completion {
        let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
        assert!(!events.iter().any(
            |e| e.kind == "nativeDispatchObserved" && e.payload["kind"] == "userStopRequested"
        ));
    }
}

#[test]
fn persistent_completed_provider_turn_stops_original_owner_without_watchdog_expiry() {
    persistent_completion(TurnStatus::Completed, false);
}
#[test]
fn persistent_failed_provider_turn_remains_unknown_and_stops_original_owner() {
    persistent_completion(TurnStatus::Failed, false);
}
#[test]
fn persistent_interrupted_provider_turn_remains_unknown_and_stops_original_owner() {
    persistent_completion(TurnStatus::Interrupted, false);
}
#[test]
fn user_stop_after_completion_keeps_the_original_completion_stop_and_effect_uncertainty() {
    persistent_completion(TurnStatus::Completed, true);
}

#[cfg(feature = "fixture-dispatch")]
fn completion_persistence_failure(kind: &str, failure: native_dispatch::FixtureDispatchFailure) {
    use native_dispatch::FixtureDispatchFailure;
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) =
        synthetic_command(&f, workspace.root(), "persistent_completion_completed");
    let p = h.run_with_launch(&workspace, &command, &policy);
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request.clone(), frame, transport).unwrap();
    let before = until(&mut turn, |r| r.input_written && r.provider_accepted);
    assert!(before.provider_status.is_none());
    turn.fixture_fail_once(kind, failure).unwrap();
    release_completion(&marker);
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Err(error) = turn.tick() {
            assert!(
                error
                    .to_string()
                    .contains("Synthetic dispatcher commit interruption"),
                "{error}"
            );
            break;
        }
        assert!(
            Instant::now() < deadline,
            "exact completion failure hook must fire"
        );
    }
    let persisted = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    let completion_committed =
        kind != "providerObserved" || failure == FixtureDispatchFailure::AfterCommit;
    assert_eq!(persisted.provider_status.is_some(), completion_committed);
    assert_eq!(
        persisted.stop_requested,
        kind == "providerTurnCompletedStopRequested"
            && failure == FixtureDispatchFailure::AfterCommit
    );
    if failure == FixtureDispatchFailure::AfterCommit {
        assert_eq!(
            persisted.revision,
            turn.record().revision + 1,
            "lost ACK must preserve the original committed observation"
        );
    } else {
        assert_eq!(persisted.revision, turn.record().revision);
    }
    assert_eq!(marker_count(&marker), 1);
    let record = until(&mut turn, |r| r.terminal.is_some());
    assert_completed_owner(&f, &p, &request, &marker, &record, TurnStatus::Completed);
    assert_eq!(turn.tick().unwrap().revision, record.revision);
    drop(turn);
    let authority = ExecutionAuthority::new(&f.store);
    let restarted = authority
        .begin_core(&id(), authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(h
        .wrapper(&workspace)
        .prepare_turn(&restarted, &request)
        .is_err());
    let historical = native_dispatch::snapshot(&f.store, p.subject.run_id(), p.subject.action_id())
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&historical).unwrap(),
        serde_json::to_value(&record).unwrap()
    );
    assert_eq!(marker_count(&marker), 1);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
    assert_eq!(f.action(&p).state, ExecutionActionState::Unknown);
}

#[cfg(feature = "fixture-dispatch")]
#[test]
fn completion_before_commit_recovers_exact_observation_then_original_stop() {
    completion_persistence_failure(
        "providerObserved",
        native_dispatch::FixtureDispatchFailure::BeforeCommit,
    );
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn completion_lost_ack_recovers_exact_observation_then_original_stop() {
    completion_persistence_failure(
        "providerObserved",
        native_dispatch::FixtureDispatchFailure::AfterCommit,
    );
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn completion_stop_before_commit_recovers_without_replaying_the_turn() {
    completion_persistence_failure(
        "providerTurnCompletedStopRequested",
        native_dispatch::FixtureDispatchFailure::BeforeCommit,
    );
}
#[cfg(feature = "fixture-dispatch")]
#[test]
fn completion_stop_lost_ack_recovers_without_replaying_the_turn() {
    completion_persistence_failure(
        "providerTurnCompletedStopRequested",
        native_dispatch::FixtureDispatchFailure::AfterCommit,
    );
}

#[test]
fn completed_persistent_turn_invalidates_pending_approval_without_post_completion_reply() {
    use codeswitch_orchestrator::tool_approvals::{RequestValidity, ResponseState, ToolDecision};
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) =
        synthetic_command(&f, workspace.root(), "persistent_completion_pending");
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
        native_dispatch::UserApprovalOptions::bounded(Duration::from_secs(5)).unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let pending = loop {
        let record = turn.tick().unwrap();
        assert!(!record.stop_requested && record.terminal.is_none());
        if let Some(snapshot) = turn.tool_approvals().unwrap() {
            if snapshot.requests.len() == 1 && record.input_written && record.provider_accepted {
                break snapshot;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original approval must be observed"
        );
    };
    let (approval_id, original) = pending.requests.iter().next().unwrap();
    assert_eq!(original.validity, RequestValidity::Pending);
    assert_eq!(original.response, ResponseState::None);
    release_completion(&marker);
    let record = until(&mut turn, |r| r.terminal.is_some());
    assert_completed_owner(&f, &p, &request, &marker, &record, TurnStatus::Completed);
    let final_view = turn.tool_approvals().unwrap().unwrap();
    let ended = &final_view.requests[approval_id];
    assert_eq!(ended.identity_digest, original.identity_digest);
    assert_eq!(ended.validity, RequestValidity::Interrupted);
    assert_eq!(ended.response, ResponseState::None);
    assert!(ended.written.is_none());
    assert!(!turn.approve_once_available(*approval_id).unwrap());
    assert!(turn
        .decide_tool(
            &Actor::User,
            &id(),
            final_view.revision,
            *approval_id,
            &original.identity_digest,
            ToolDecision::Deny
        )
        .is_err());
    assert!(!PathBuf::from(format!("{}.after-completion-input", marker.display())).exists());
    assert_eq!(turn.tick().unwrap().revision, record.revision);
}

#[cfg(feature = "fixture-dispatch")]
#[path = "native_questions.rs"]
mod questions;

#[cfg(feature = "fixture-dispatch")]
#[path = "native_input_answers.rs"]
mod input_answers;

#[cfg(feature = "fixture-dispatch")]
#[path = "native_context_reads.rs"]
mod context_reads;
