//! Real encrypted admission and original managed owners, using the packaged
//! runner with synthetic child/mount/profile facts. No production qualification.
use super::*;
use codeswitch_orchestrator::{
    approval_desktop::ApprovalRegistry,
    native_dispatch::FixtureDispatchFailure,
    worker_input::{
        self, WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputAnswerState,
        WorkerInputPhase, WorkerInputTurnView,
    },
};
use serde_json::{json, Value};
use std::{
    io::Write,
    sync::atomic::{AtomicBool, Ordering},
    thread,
};

fn opted_run(
    f: &Fixture,
    root: &Path,
    workspace: Uuid,
    command: &RunnerCommand,
    policy: &RunnerPolicy,
) -> Prepared {
    // Explicitly synthetic enrollment, using the same existing fixture-only
    // admission route as ManagedHarness. No runtime qualification is produced.
    let profile = f
        .protocol_profile(root.to_str().unwrap())
        .with_codex_worker_input_answers_v1()
        .unwrap();
    let profile_id = Uuid::new_v4();
    f.admission()
        .record_profile(
            &f.session,
            &id(),
            f.revision(),
            NativeProfileObservation::observed_launch(
                NativeExecutionProfile {
                    id: profile_id,
                    connection: f.connection.clone(),
                    role: AdmissionRole::Worker,
                    profile_hash: profile.digest(),
                    charge_exposure: ChargeExposure::SubscriptionOnly,
                    expires_at_ms: now() + 600_000,
                    credential_precedence_evidence: Uuid::new_v4(),
                    containment_evidence: Uuid::new_v4(),
                    runtime_profile_evidence: Uuid::new_v4(),
                    revoked: false,
                },
                &profile,
                command,
                policy,
            )
            .unwrap(),
        )
        .unwrap();
    let mut setting = f.admission().snapshot().unwrap().policies[&f.project].clone();
    setting.revision += 1;
    setting.allowed_profiles.insert(profile_id);
    f.setting(AdmissionSetting::SetProjectPolicy(setting));
    let mut p = f.worker_in_workspace(
        0,
        root.to_str().unwrap(),
        profile_id,
        Some(workspace),
        AcknowledgmentCapability::ExactManifest,
    );
    p.protocol_profile = profile;
    p
}

fn owner<T>(
    scenario: &str,
    enabled: bool,
    body: impl FnOnce(&Fixture, &Prepared, &Path, &Path, &mut ManagedNativeTurn<'_, '_, '_>) -> T,
) -> T {
    owner_runtime(scenario, enabled, 10_000, body)
}

fn owner_runtime<T>(
    scenario: &str,
    enabled: bool,
    max_runtime_ms: u64,
    body: impl FnOnce(&Fixture, &Prepared, &Path, &Path, &mut ManagedNativeTurn<'_, '_, '_>) -> T,
) -> T {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) =
        synthetic_command_runtime(&f, workspace.root(), scenario, max_runtime_ms);
    let p = if enabled {
        opted_run(
            &f,
            workspace.root(),
            h.binding.workspace_id,
            &command,
            &policy,
        )
    } else {
        h.run_with_launch(&workspace, &command, &policy)
    };
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let mut turn =
        ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    body(&f, &p, workspace.root(), &marker, &mut turn)
}

fn waiting(turn: &mut ManagedNativeTurn<'_, '_, '_>, count: usize) -> WorkerInputTurnView {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        let native = turn.tick().unwrap();
        assert!(
            !native.stop_requested && native.terminal.is_none(),
            "{native:?}"
        );
        let view = turn.worker_inputs().unwrap();
        if view.requests.len() == count && view.requests.iter().all(|r| r.answer_available) {
            assert!(view.live);
            return view;
        }
        assert!(
            Instant::now() < limit,
            "input request did not become available: {view:?}"
        );
    }
}

fn ended(turn: &mut ManagedNativeTurn<'_, '_, '_>) -> NativeDispatchRecord {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        let record = turn.tick().unwrap();
        if record.terminal.is_some() && !turn.fixture_input_persistence_pending() {
            return record;
        }
        assert!(
            Instant::now() < limit,
            "original owner did not settle observations: {record:?}"
        );
    }
}

fn input(view: &WorkerInputTurnView, index: usize) -> WorkerInputAnswerInput {
    let r = &view.requests[index];
    WorkerInputAnswerInput {
        command_id: id(),
        dispatch_id: view.dispatch_id,
        input_id: r.input_id,
        expected_revision: view.revision,
        request_digest: r.request_digest.clone(),
        answers: BTreeMap::from([
            ("direction".into(), vec!["Inspect".into()]),
            ("notes".into(), vec!["Exact \"User\" answer 🦀".into()]),
        ]),
    }
}

fn service(f: &Fixture) -> CoordinatorService {
    CoordinatorService::new(Store::open(f.path(), &KEY).unwrap())
}
fn wire(marker: &Path) -> Vec<Value> {
    let bytes = match fs::read_to_string(marker.with_extension("input-reply")) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(error) => panic!("cannot read actual provider reply witness: {error}"),
    };
    bytes
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
fn no_reply(marker: &Path) {
    assert_eq!(marker_count(marker), 1);
    assert!(!marker.with_extension("input-reply").exists());
}
fn unreleased(f: &Fixture, p: &Prepared) {
    let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    assert_ne!(
        execution.runs[&p.subject.run_id()].lease.state,
        LeaseState::Released
    );
    assert_eq!(f.action(p).state, ExecutionActionState::Unknown);
    assert_eq!(f.admission().snapshot().unwrap().attempts.len(), 1);
}
fn case(
    name: &str,
    turn: Option<&WorkerInputTurnView>,
    input: Option<&WorkerInputAnswerInput>,
    receipt: Option<&WorkerInputAnswerReceipt>,
) -> Value {
    json!({"name":name,"turn":turn,"input":input,"receipt":receipt})
}
fn expect_fault(turn: &mut ManagedNativeTurn<'_, '_, '_>) {
    let limit = Instant::now() + Duration::from_secs(5);
    loop {
        match turn.tick() {
            Err(Error::Persistence(message)) => {
                assert_eq!(message, "Synthetic exact input-ledger commit interruption");
                return;
            }
            Err(error) => panic!("wrong failure boundary: {error:?}"),
            Ok(record) => assert!(record.terminal.is_none(), "fault hook was not hit"),
        }
        assert!(Instant::now() < limit, "input commit fault was not reached");
    }
}

#[test]
fn original_managed_answer_wire_and_restart_history_are_actual_typed_data_only() {
    let mut cases = owner("worker_input_owner", true, |f, p, _, marker, turn| {
        let observed = waiting(turn, 1);
        let row = &observed.requests[0];
        assert_eq!(
            row.native_identity.as_ref().unwrap().request_id.kind,
            "number"
        );
        assert_eq!(
            row.native_identity.as_ref().unwrap().request_id.value,
            "9007199254740993"
        );
        assert_eq!(
            row.questions
                .as_ref()
                .unwrap()
                .iter()
                .map(|q| q.id.as_str())
                .collect::<Vec<_>>(),
            ["direction", "notes"]
        );
        assert_eq!(row.profile_digest, p.protocol_profile.digest());
        assert_ne!(
            row.profile_digest,
            f.protocol_profile(p.protocol_profile.cwd().to_str().unwrap())
                .digest()
        );
        let answer = input(&observed, 0);
        assert!(turn
            .answer_worker_input(
                &Actor::Supervisor {
                    team_id: f.team.to_string(),
                    generation: 1
                },
                &answer
            )
            .is_err());
        no_reply(marker);
        let persisted = turn.answer_worker_input(&Actor::User, &answer).unwrap();
        assert_eq!(persisted.state, WorkerInputAnswerState::Persisted);
        assert_eq!(persisted.request, answer);
        assert!(persisted.revision > observed.revision);
        let saved = turn.worker_inputs().unwrap();
        assert_eq!(saved.requests[0].phase, WorkerInputPhase::IntentRecorded);
        assert_eq!(saved.requests[0].deadline_ms, row.deadline_ms);
        assert!(!saved.requests[0].answer_available);
        no_reply(marker);
        assert_eq!(
            serde_json::to_value(turn.answer_worker_input(&Actor::User, &answer).unwrap()).unwrap(),
            serde_json::to_value(&persisted).unwrap()
        );
        let native = ended(turn);
        assert_eq!(native.provider_status, Some(TurnStatus::Completed));
        assert_eq!(native.effects, "unknown");
        assert!(native.input_written && native.provider_accepted);
        let final_view = turn.worker_inputs().unwrap();
        let written = turn.answer_worker_input(&Actor::User, &answer).unwrap();
        assert_eq!(written.state, WorkerInputAnswerState::Written);
        assert_eq!(written.request, answer);
        assert_eq!(final_view.requests[0].phase, WorkerInputPhase::Written);
        assert!(final_view.requests[0].native_resolved && !final_view.requests[0].answer_available);
        assert!(!final_view.live);
        assert_eq!(final_view.requests[0].deadline_ms, row.deadline_ms);
        assert_eq!(
            wire(marker),
            [json!({"id":9007199254740993_i64,"result":{"answers":{
            "direction":{"answers":["Inspect"]},"notes":{"answers":["Exact \"User\" answer 🦀"]}}}})]
        );
        assert_eq!(marker_count(marker), 1);
        assert_eq!(
            delivery(f, p).record.evidence.len(),
            2,
            "answer is not another context admission"
        );
        unreleased(f, p);
        let original = f
            .store
            .load_command_evidence(
                &format!("native.worker-input.v1:{}", observed.dispatch_id),
                &format!("worker-input-answer:{}", answer.command_id),
            )
            .unwrap()
            .unwrap();
        assert_eq!(original.result.revision, persisted.revision);
        assert_eq!(original.events.len(), 1);
        assert_eq!(original.events[0].project_id, f.project.to_string());
        assert_eq!(original.events[0].kind, "workerInputChanged");
        let execution = ExecutionAuthority::new(&f.store);
        let fresh = execution
            .begin_core(&id(), execution.snapshot().unwrap().revision)
            .unwrap()
            .session;
        let restarted = ApprovalRegistry::default();
        let history = restarted
            .answer_worker_input(&service(f), &fresh, answer.clone())
            .unwrap();
        assert_eq!(
            serde_json::to_value(&history).unwrap(),
            serde_json::to_value(&written).unwrap()
        );
        assert!(restarted.worker_inputs().unwrap().is_empty());
        let mut new_command = answer.clone();
        new_command.command_id = id();
        assert!(restarted
            .answer_worker_input(&service(f), &fresh, new_command)
            .is_err());
        unreleased(f, p);
        let mut conflict = answer.clone();
        conflict.answers.get_mut("notes").unwrap()[0] = "Changed answer".into();
        assert!(restarted
            .answer_worker_input(&service(f), &fresh, conflict)
            .is_err());
        assert_eq!(wire(marker).len(), 1);
        assert_eq!(marker_count(marker), 1);
        vec![
            case("waiting", Some(&observed), None, None),
            case("persisted", Some(&saved), Some(&answer), Some(&persisted)),
            case(
                "writtenContinued",
                Some(&final_view),
                Some(&answer),
                Some(&written),
            ),
            case(
                "restartHistoricalReceipt",
                None,
                Some(&answer),
                Some(&history),
            ),
        ]
    });
    let stopped = owner("worker_input_owner", true, |f, p, _, marker, turn| {
        let original = waiting(turn, 1);
        turn.cancel().unwrap();
        ended(turn);
        let view = turn.worker_inputs().unwrap();
        assert!(!view.live && !view.requests[0].answer_available);
        assert_eq!(view.requests[0].phase, WorkerInputPhase::Invalidated);
        assert_eq!(
            view.requests[0].deadline_ms,
            original.requests[0].deadline_ms
        );
        no_reply(marker);
        unreleased(f, p);
        case("stopped", Some(&view), None, None)
    });
    cases.push(stopped);
    let envelope = json!({"schemaVersion":1,"sourceTest":"native_dispatch::input_answers::original_managed_answer_wire_and_restart_history_are_actual_typed_data_only",
        "provenance":{"kind":"synthetic-managed-worker-encrypted-ledger","productionQualified":false,"restoresOwner":false},"cases":cases});
    // Opt-in exact serde output only after every producer scenario/assertion.
    if let Some(path) = std::env::var_os("CODESWITCH_WORKER_INPUT_WIRE_OUTPUT") {
        let path = PathBuf::from(path);
        assert!(path.is_absolute());
        let source_root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap();
        assert!(!path.starts_with(source_root));
        let bytes = serde_json::to_vec_pretty(&envelope).unwrap();
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&bytes).unwrap();
        file.sync_all().unwrap();
    }
}

#[test]
fn legacy_profile_question_still_stops_without_registering_an_answer_owner() {
    owner("worker_input_owner", false, |f, p, _, marker, turn| {
        let record = ended(turn);
        assert!(record.stop_requested);
        let view = turn.worker_inputs().unwrap();
        assert!(view.requests.is_empty() && view.commands.is_empty());
        assert!(!view.live);
        no_reply(marker);
        unreleased(f, p);
        assert!(f
            .store
            .load_projection(&format!(
                "native.worker-input.v1:{}",
                record.binding.dispatch_id
            ))
            .unwrap()
            .is_none());
        let events = f.store.replay(&f.project.to_string(), 0, 1000).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "nativeDispatchObserved"
                    && e.payload["kind"] == "workerInputRequested")
                .count(),
            1
        );
    });
}

#[test]
fn opted_profile_secret_oversized_or_ambiguous_request_remains_stop_only() {
    for suffix in ["secret", "large", "ambiguous"] {
        owner(
            &format!("worker_input_owner_{suffix}"),
            true,
            |f, p, _, marker, turn| {
                assert!(ended(turn).stop_requested);
                assert!(turn.worker_inputs().unwrap().requests.is_empty());
                no_reply(marker);
                unreleased(f, p);
            },
        );
    }
}

#[test]
fn original_account_or_profile_revocation_after_user_intent_prevents_reply() {
    for reason in ["account", "profile"] {
        owner_runtime("worker_input_owner", true, REVOCATION_RUNTIME_MS, |f, p, _, marker, turn| {
            let view = waiting(turn, 1);
            let answer = input(&view, 0);
            turn.answer_worker_input(&Actor::User, &answer).unwrap();
            if reason == "account" {
                f.disconnect()
            } else {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: p.profile_id,
                });
            }
            assert!(turn.tick().is_err());
            assert!(ended(turn).stop_requested);
            no_reply(marker);
            unreleased(f, p);
            let receipt = worker_input::answer_receipt(&service(f), &f.session, &answer)
                .unwrap()
                .unwrap();
            assert_eq!(
                receipt.state,
                WorkerInputAnswerState::ReconciliationRequired
            );
        });
    }
}

#[test]
fn original_request_deadline_expires_without_renewal_or_default_answer() {
    owner(
        "worker_input_owner_timeout",
        true,
        |f, p, _, marker, turn| {
            let view = waiting(turn, 1);
            let answer = input(&view, 0);
            let deadline = view.requests[0].deadline_ms;
            let bound = Instant::now() + Duration::from_secs(4);
            // Keep servicing the original helper heartbeat while waiting for
            // the request's own deadline. The policy also has a 2s heartbeat
            // limit, so an idle sleep could instead observe watchdog Stop.
            loop {
                match turn.tick() {
                    Err(Error::Permission(message)) => {
                        assert_eq!(message, "Original input answer deadline expired");
                        break;
                    }
                    Err(error) => panic!("wrong original deadline boundary: {error:?}"),
                    Ok(record) => assert!(
                        !record.stop_requested && record.terminal.is_none(),
                        "another Stop boundary preceded the request deadline: {record:?}"
                    ),
                }
                assert!(
                    Instant::now() < bound,
                    "original request deadline did not expire"
                );
                thread::sleep(Duration::from_millis(5));
            }
            assert!(turn.answer_worker_input(&Actor::User, &answer).is_err());
            ended(turn);
            no_reply(marker);
            unreleased(f, p);
            assert_eq!(
                turn.worker_inputs().unwrap().requests[0].deadline_ms,
                deadline
            );
            assert!(
                worker_input::answer_receipt(&service(f), &f.session, &answer)
                    .unwrap()
                    .is_none()
            );
        },
    );
}

#[test]
fn actual_native_resolution_invalidates_original_answer_before_any_write() {
    owner(
        "worker_input_owner_resolved",
        true,
        |f, p, _, marker, turn| {
            let view = waiting(turn, 1);
            let answer = input(&view, 0);
            fs::write(
                marker.with_extension("resolve-input"),
                b"resolve exact request",
            )
            .unwrap();
            let bound = Instant::now() + Duration::from_secs(5);
            loop {
                turn.tick().unwrap();
                if turn.worker_inputs().unwrap().requests[0].native_resolved {
                    break;
                }
                assert!(Instant::now() < bound);
            }
            assert!(turn.answer_worker_input(&Actor::User, &answer).is_err());
            assert!(
                worker_input::answer_receipt(&service(f), &f.session, &answer)
                    .unwrap()
                    .is_none()
            );
            no_reply(marker);
            turn.cancel().unwrap();
            ended(turn);
            unreleased(f, p);
        },
    );
}

#[test]
fn answer_intent_failure_or_lost_ack_stops_before_response_and_preserves_exact_lookup() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        owner("worker_input_owner", true, |f, p, _, marker, turn| {
            let view = waiting(turn, 1);
            let answer = input(&view, 0);
            turn.fixture_fail_input_once("answer", point).unwrap();
            assert!(
                matches!(turn.answer_worker_input(&Actor::User,&answer),Err(Error::Persistence(message)) if message=="Synthetic exact input-ledger commit interruption")
            );
            assert!(turn.fixture_input_persistence_pending());
            no_reply(marker);
            let original = f
                .store
                .load_command_evidence(
                    &format!("native.worker-input.v1:{}", view.dispatch_id),
                    &format!("worker-input-answer:{}", answer.command_id),
                )
                .unwrap();
            assert_eq!(
                original.is_some(),
                point == FixtureDispatchFailure::AfterCommit
            );
            assert!(ended(turn).stop_requested);
            no_reply(marker);
            unreleased(f, p);
            let receipt = worker_input::answer_receipt(&service(f), &f.session, &answer).unwrap();
            if point == FixtureDispatchFailure::AfterCommit {
                let receipt = receipt.unwrap();
                assert_eq!(receipt.request, answer);
                assert_eq!(
                    receipt.state,
                    WorkerInputAnswerState::ReconciliationRequired
                );
                assert_eq!(
                    turn.answer_worker_input(&Actor::User, &answer)
                        .unwrap()
                        .state,
                    WorkerInputAnswerState::ReconciliationRequired
                );
            } else {
                assert!(receipt.is_none());
                assert!(turn.answer_worker_input(&Actor::User, &answer).is_err());
            }
            no_reply(marker);
        });
    }
}

#[test]
fn claimed_or_queued_persistence_failure_never_replays_or_delivers_answer() {
    for kind in ["claim", "queued"] {
        for point in [
            FixtureDispatchFailure::BeforeCommit,
            FixtureDispatchFailure::AfterCommit,
        ] {
            owner("worker_input_owner", true, |f, p, _, marker, turn| {
                let answer = input(&waiting(turn, 1), 0);
                turn.answer_worker_input(&Actor::User, &answer).unwrap();
                turn.fixture_fail_input_once(kind, point).unwrap();
                expect_fault(turn);
                assert!(ended(turn).stop_requested);
                no_reply(marker);
                unreleased(f, p);
                let receipt = worker_input::answer_receipt(&service(f), &f.session, &answer)
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    receipt.state,
                    WorkerInputAnswerState::ReconciliationRequired
                );
                assert_eq!(
                    turn.answer_worker_input(&Actor::User, &answer)
                        .unwrap()
                        .request,
                    answer
                );
                no_reply(marker);
            });
        }
    }
}

#[test]
fn written_fact_failure_retries_original_full_write_observation_without_replay() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        owner("worker_input_owner", true, |f, p, _, marker, turn| {
            let answer = input(&waiting(turn, 1), 0);
            turn.answer_worker_input(&Actor::User, &answer).unwrap();
            turn.fixture_fail_input_once("written", point).unwrap();
            expect_fault(turn);
            assert!(turn.fixture_input_persistence_pending());
            let key = format!("native.worker-input.v1:{}", answer.dispatch_id);
            let command = format!(
                "worker-input-written:{}:{}",
                answer.dispatch_id, answer.input_id
            );
            let first = f.store.load_command_evidence(&key, &command).unwrap();
            assert_eq!(
                first.is_some(),
                point == FixtureDispatchFailure::AfterCommit
            );
            ended(turn);
            unreleased(f, p);
            let original = f
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            let fact: codeswitch_orchestrator::tool_approvals::ResponseWritten =
                serde_json::from_value(
                    original.projection["requests"][answer.input_id.to_string()]["answer"]
                        ["written"]
                        .clone(),
                )
                .unwrap();
            assert!(!fact.frame_id.is_nil());
            assert!(
                fact.byte_count > 0
                    && fact.first_control_sequence > 0
                    && fact.last_result_sequence > 0
            );
            assert_eq!(
                fact.first_control_sequence, fact.last_control_sequence,
                "the accepted answer fits one actual helper chunk"
            );
            assert_eq!(original.events.len(), 1);
            if let Some(first) = first {
                assert_eq!(first.projection, original.projection);
                assert_eq!(first.events[0].id, original.events[0].id);
            }
            let receipt = worker_input::answer_receipt(&service(f), &f.session, &answer)
                .unwrap()
                .unwrap();
            assert_eq!(receipt.state, WorkerInputAnswerState::Written);
            assert_eq!(
                turn.answer_worker_input(&Actor::User, &answer)
                    .unwrap()
                    .request,
                answer
            );
            ended(turn);
            let unchanged = f
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            assert_eq!(unchanged.projection, original.projection);
            assert_eq!(unchanged.events[0].id, original.events[0].id);
            // InputWritten proves an OS-pipe write, not provider consumption.
            // Stop may reach the child before it parses that already-written line.
            let replies = wire(marker);
            assert!(replies.len() <= 1);
            for reply in replies {
                assert_eq!(
                    reply,
                    json!({"id":9007199254740993_i64,"result":{"answers":{
                    "direction":{"answers":["Inspect"]},"notes":{"answers":["Exact \"User\" answer 🦀"]}}}})
                );
            }
            assert_eq!(marker_count(marker), 1);
        });
    }
}

#[test]
fn stopped_ledger_commit_retains_pending_obligation_until_original_ack() {
    for point in [
        FixtureDispatchFailure::BeforeCommit,
        FixtureDispatchFailure::AfterCommit,
    ] {
        owner("worker_input_owner", true, |f, p, _, marker, turn| {
            let original = waiting(turn, 1);
            turn.fixture_fail_input_once("stopped", point).unwrap();
            assert!(turn.cancel().unwrap().stop_requested);
            assert!(turn.fixture_input_persistence_pending());
            expect_fault(turn);
            assert!(
                turn.fixture_input_persistence_pending(),
                "native Stop request must not erase input Stop obligation"
            );
            let key = format!("native.worker-input.v1:{}", original.dispatch_id);
            let command = format!("worker-input-stopped:{}", original.dispatch_id);
            let first = f.store.load_command_evidence(&key, &command).unwrap();
            assert_eq!(
                first.is_some(),
                point == FixtureDispatchFailure::AfterCommit
            );
            ended(turn);
            assert!(!turn.fixture_input_persistence_pending());
            let final_receipt = f
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            if let Some(first) = first {
                assert_eq!(first.projection, final_receipt.projection);
                assert_eq!(first.events[0].id, final_receipt.events[0].id);
            }
            assert_eq!(
                turn.worker_inputs().unwrap().requests[0].phase,
                WorkerInputPhase::Invalidated
            );
            no_reply(marker);
            unreleased(f, p);
        });
    }
}

#[test]
fn authentic_child_exit_invalidates_pending_input_and_retains_stop_commit_until_ack() {
    for point in [
        None,
        Some(FixtureDispatchFailure::BeforeCommit),
        Some(FixtureDispatchFailure::AfterCommit),
    ] {
        owner("worker_input_owner_exit", true, |f, p, _, marker, turn| {
            let observed = waiting(turn, 1);
            let answer = input(&observed, 0);
            assert!(!turn.record().stop_requested && turn.record().terminal.is_none());
            if let Some(point) = point {
                turn.fixture_fail_input_once("stopped", point).unwrap();
            }
            // The actual original child exits without a reply, native resolution,
            // turn-completed event, User Stop or invented terminal observation.
            fs::write(
                marker.with_extension("exit-input"),
                b"exit original synthetic child",
            )
            .unwrap();
            let key = format!("native.worker-input.v1:{}", observed.dispatch_id);
            let command = format!("worker-input-stopped:{}", observed.dispatch_id);
            let at_failure = if let Some(point) = point {
                expect_fault(turn);
                assert!(turn.fixture_input_persistence_pending());
                let terminal = turn
                    .record()
                    .terminal
                    .as_ref()
                    .expect("actual terminal precedes input Stop commit");
                assert_eq!(terminal.reason, StopReason::ProcessExited);
                assert!(
                    !turn.record().stop_requested,
                    "no prior Stop produced this terminal"
                );
                let original = f.store.load_command_evidence(&key, &command).unwrap();
                assert_eq!(
                    original.is_some(),
                    point == FixtureDispatchFailure::AfterCommit
                );
                original
            } else {
                None
            };
            let native = ended(turn);
            let terminal = native.terminal.as_ref().unwrap();
            assert_eq!(terminal.reason, StopReason::ProcessExited);
            assert_eq!(terminal.exit_code, Some(0));
            assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
            assert!(native.provider_status.is_none());
            if point.is_none() {
                assert!(
                    !native.stop_requested && native.fault.is_none(),
                    "{native:?}"
                );
            }
            assert_eq!(
                fs::read(marker.with_extension("input-exit-emitted")).unwrap(),
                b"original synthetic child exited without reply"
            );
            assert!(!turn.fixture_input_persistence_pending());
            let view = turn.worker_inputs().unwrap();
            assert!(!view.live && !view.requests[0].answer_available);
            assert_eq!(view.requests[0].phase, WorkerInputPhase::Invalidated);
            assert!(!view.requests[0].native_resolved);
            assert_eq!(
                view.requests[0].deadline_ms,
                observed.requests[0].deadline_ms
            );
            assert!(view.commands.is_empty());
            let committed = f
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            assert_eq!(committed.events.len(), 1);
            assert_eq!(
                committed.projection["requests"][answer.input_id.to_string()]["invalidated"],
                true
            );
            assert_eq!(
                committed.projection["requests"][answer.input_id.to_string()]["answer"],
                Value::Null
            );
            if let Some(old) = at_failure {
                assert_eq!(old.projection, committed.projection);
                assert_eq!(old.events[0].id, committed.events[0].id);
            }
            let reopened = Store::open(f.path(), &KEY).unwrap();
            let historical = reopened
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            assert_eq!(historical.projection, committed.projection);
            assert_eq!(historical.events[0].id, committed.events[0].id);
            assert!(
                worker_input::answer_receipt(&service(f), &f.session, &answer)
                    .unwrap()
                    .is_none()
            );
            assert!(turn.answer_worker_input(&Actor::User, &answer).is_err());
            assert!(ApprovalRegistry::default()
                .answer_worker_input(&service(f), &f.session, answer)
                .is_err());
            no_reply(marker);
            unreleased(f, p);
        });
    }
}

#[test]
fn missing_or_mismatched_original_user_intent_blocks_real_owner_before_send() {
    for fault in ["missing", "mismatch"] {
        owner("worker_input_owner", true, |f, p, _, marker, turn| {
            let answer = input(&waiting(turn, 1), 0);
            turn.answer_worker_input(&Actor::User, &answer).unwrap();
            // Negative corruption view only, after a genuine encrypted intent.
            // It hides/changes the actual loaded proof; no SQL deletion claimed.
            turn.fixture_original_input_intent_fault(Some(fault))
                .unwrap();
            let refused = turn.tick();
            turn.fixture_original_input_intent_fault(None).unwrap();
            assert!(refused.is_err());
            ended(turn);
            no_reply(marker);
            unreleased(f, p);
            assert_eq!(
                worker_input::answer_receipt(&service(f), &f.session, &answer)
                    .unwrap()
                    .unwrap()
                    .state,
                WorkerInputAnswerState::ReconciliationRequired
            );
        });
    }
}

#[test]
fn two_original_requests_require_fresh_ledger_revision_and_deliver_once_each() {
    owner("worker_input_owner_two", true, |f, p, _, marker, turn| {
        let observed = waiting(turn, 2);
        let first = input(&observed, 0);
        let mut second = input(&observed, 1);
        turn.answer_worker_input(&Actor::User, &first).unwrap();
        assert!(turn.answer_worker_input(&Actor::User, &second).is_err());
        let fresh = turn.worker_inputs().unwrap();
        second.expected_revision = fresh.revision;
        turn.answer_worker_input(&Actor::User, &second).unwrap();
        assert!(fresh.requests.iter().any(|r| r.revision < fresh.revision));
        assert_eq!(ended(turn).provider_status, Some(TurnStatus::Completed));
        let replies = wire(marker);
        assert_eq!(replies.len(), 2);
        let mut ids: Vec<_> = replies.iter().map(|r| r["id"].as_i64().unwrap()).collect();
        ids.sort();
        assert_eq!(ids, [9007199254740993_i64, 9007199254740994_i64]);
        assert_eq!(marker_count(marker), 1);
        unreleased(f, p);
        assert!(turn
            .worker_inputs()
            .unwrap()
            .requests
            .iter()
            .all(|r| r.phase == WorkerInputPhase::Written));
    });
}

#[test]
fn queued_first_reply_does_not_hide_a_later_original_request_expiry() {
    owner("worker_input_owner_two", true, |f, p, _, marker, turn| {
        let observed = waiting(turn, 2);
        assert!(observed.requests[0].input_id < observed.requests[1].input_id);
        let answer = input(&observed, 0);
        let later = observed.requests[1].input_id;
        let original_deadlines: Vec<_> = observed.requests.iter().map(|r| r.deadline_ms).collect();
        turn.answer_worker_input(&Actor::User, &answer).unwrap();
        // Negative-only fixture: the actual owner still validates, prepares,
        // claims and queues normally, but no new write syscall is entered.
        turn.fixture_withhold_input_writes(true);
        turn.tick().unwrap();
        let queued = turn.worker_inputs().unwrap();
        assert_eq!(queued.requests[0].phase, WorkerInputPhase::Queued);
        assert_eq!(queued.requests[1].phase, WorkerInputPhase::AwaitingUser);
        assert!(queued.requests[1].answer_available);
        no_reply(marker);
        let key = format!("native.worker-input.v1:{}", answer.dispatch_id);
        assert!(f
            .store
            .load_command_evidence(
                &key,
                &format!(
                    "worker-input-claim:{}:{}",
                    answer.dispatch_id, answer.input_id
                )
            )
            .unwrap()
            .is_some());
        assert!(f
            .store
            .load_command_evidence(
                &key,
                &format!(
                    "worker-input-written:{}:{}",
                    answer.dispatch_id, answer.input_id
                )
            )
            .unwrap()
            .is_none());
        // Shorten only the second genuinely observed token's monotonic bound.
        // The separate timeout test exercises the original provider deadline.
        turn.fixture_expire_input_request(later).unwrap();
        assert!(matches!(turn.tick(), Err(Error::Permission(message))
            if message == "Original input answer deadline expired"));
        assert!(ended(turn).stop_requested);
        let stopped = turn.worker_inputs().unwrap();
        assert_eq!(
            stopped
                .requests
                .iter()
                .map(|r| r.deadline_ms)
                .collect::<Vec<_>>(),
            original_deadlines
        );
        assert!(stopped.requests.iter().all(|r| !r.answer_available));
        assert!(f
            .store
            .load_command_evidence(
                &key,
                &format!("worker-input-claim:{}:{later}", answer.dispatch_id)
            )
            .unwrap()
            .is_none());
        assert!(f
            .store
            .load_command_evidence(
                &key,
                &format!(
                    "worker-input-written:{}:{}",
                    answer.dispatch_id, answer.input_id
                )
            )
            .unwrap()
            .is_none());
        assert_eq!(
            worker_input::answer_receipt(&service(f), &f.session, &answer)
                .unwrap()
                .unwrap()
                .state,
            WorkerInputAnswerState::ReconciliationRequired
        );
        no_reply(marker);
        unreleased(f, p);
    });
}

#[test]
fn retained_registry_routes_explicit_user_answer_and_recovers_exact_command_without_requeue() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 2);
    let h = ManagedHarness::new(&f);
    let volume = h.volume();
    let workspace = h.prepare(&volume);
    let (command, policy, marker) = synthetic_command(&f, workspace.root(), "worker_input_owner");
    let p = opted_run(
        &f,
        workspace.root(),
        h.binding.workspace_id,
        &command,
        &policy,
    );
    let managed = h.wrapper(&workspace);
    let request = f.request(&p);
    let (transport, frame) = native_session(&f, &p, &managed, &request, command, policy);
    let turn = ManagedNativeTurn::submit(managed, &f.session, request, frame, transport).unwrap();
    let registry = Arc::new(ApprovalRegistry::default());
    let cancellation = Arc::new(AtomicBool::new(false));
    let answer = thread::scope(|scope| {
        let reader = registry.clone();
        let cancelled = cancellation.clone();
        let db = f.path();
        let session = f.session.clone();
        let control = scope.spawn(move || {
            struct StopOnDrop(Option<Arc<AtomicBool>>);
            impl Drop for StopOnDrop {
                fn drop(&mut self) {
                    if let Some(stop) = &self.0 {
                        stop.store(true, Ordering::Release);
                    }
                }
            }
            let mut cleanup = StopOnDrop(Some(cancelled));
            let service = CoordinatorService::new(Store::open(db, &KEY).unwrap());
            let bound = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(view) = reader
                    .worker_inputs()
                    .unwrap()
                    .iter()
                    .find(|v| v.requests.iter().any(|r| r.answer_available))
                {
                    let answer = input(view, 0);
                    let queued = reader
                        .answer_worker_input(&service, &session, answer.clone())
                        .unwrap();
                    assert_eq!(queued.request, answer);
                    assert_eq!(queued.state, WorkerInputAnswerState::Queued);
                    assert_eq!(queued.revision, 0);
                    let retry = reader
                        .answer_worker_input(&service, &session, answer.clone())
                        .unwrap();
                    assert_eq!(retry.request, answer);
                    // Success hands ownership back to the real owner loop;
                    // only an assertion panic requests fixture cleanup Stop.
                    cleanup.0 = None;
                    return answer;
                }
                assert!(
                    Instant::now() < bound,
                    "registry did not expose original input"
                );
                thread::sleep(Duration::from_millis(5));
            }
        });
        registry
            .drive_with_cancellation(turn, cancellation)
            .unwrap();
        control.join().unwrap()
    });
    let view = registry.worker_inputs().unwrap().remove(0);
    assert!(!view.live);
    assert_eq!(view.requests[0].phase, WorkerInputPhase::Written);
    let receipt = registry
        .answer_worker_input(&service(&f), &f.session, answer.clone())
        .unwrap();
    assert_eq!(receipt.state, WorkerInputAnswerState::Written);
    assert_eq!(receipt.request, answer);
    assert_eq!(view.commands.len(), 1);
    assert_eq!(wire(&marker).len(), 1);
    assert_eq!(marker_count(&marker), 1);
    unreleased(&f, &p);
}
