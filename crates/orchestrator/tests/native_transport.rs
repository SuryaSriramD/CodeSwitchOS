//! Actual OS-pipe tests with synthetic helper and provider children. No live
//! provider, authentication, inference, native qualification or user data.
use codeswitch_orchestrator::native_transport::*;
use codeswitch_providers::session::*;
use codeswitch_providers::{EventBody, ProviderKind};
use codeswitch_runner::*;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};
use uuid::Uuid;

struct Fixture {
    transport: NativeTransport,
    profile: SessionProfile,
    _directory: tempfile::TempDir,
}

const DYNAMIC_READ_PROVIDER: &str = r#"            if scenario.startswith("supervisor_reads"):
                count = 2 if scenario.endswith("_two") else 1
                tools = []
                for index in range(count):
                    tool = {"id": "read-" + str(index + 1), "type": "dynamicToolCall", "tool": "codeswitch_team_snapshot", "arguments": {}, "status": "inProgress"}
                    tools.append(tool)
                    send({"method": "item/started", "params": {"threadId": session, "turnId": "native-turn", "item": tool}})
                    send({"id": "request-" + str(87 + index), "method": "item/tool/call", "params": {"threadId": session, "turnId": "native-turn", "callId": tool["id"], "tool": "codeswitch_team_snapshot", "arguments": {}}})
                received = 0
                for raw_reply in sys.stdin.buffer:
                    reply = json.loads(raw_reply)
                    with open("dynamic-read-reply.jsonl", "ab") as marker:
                        marker.write(raw_reply)
                    assert reply["id"] == "request-" + str(87 + received)
                    tools[received].update({"status": "completed", "contentItems": reply["result"]["contentItems"], "success": reply["result"]["success"]})
                    received += 1
                    if received == count:
                        for tool in reversed(tools):
                            send({"method": "item/completed", "params": {"threadId": session, "turnId": "native-turn", "item": tool}})
                        send({"method": "turn/completed", "params": {"threadId": session, "turn": {"id": "native-turn", "status": "completed"}}})
                        return
                return"#;

fn fixture(scenario: &str) -> Fixture {
    let (runner, profile, directory) = runner_fixture(scenario);
    let transport = NativeTransport::attach(
        runner,
        NativeProtocol::from(CodexSession::new(profile.clone()).unwrap()),
    )
    .unwrap();
    Fixture {
        transport,
        profile,
        _directory: directory,
    }
}

fn runner_fixture(scenario: &str) -> (RunnerClient, SessionProfile, tempfile::TempDir) {
    runner_fixture_with_scope(
        scenario,
        RunnerScope::Supervisor { generation: 1 },
        PROTOCOL_VERSION,
    )
}

fn runner_fixture_with_scope(
    scenario: &str,
    scope: RunnerScope,
    protocol_version: u32,
) -> (RunnerClient, SessionProfile, tempfile::TempDir) {
    let model = matches!(
        scope,
        RunnerScope::ProjectWriter { .. } | RunnerScope::Supervisor { .. }
    );
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let helper = root.join("fixture-helper");
    let helper_source = include_str!("fixtures/native_transport_helper.py");
    let helper_source = if scenario.starts_with("supervisor_reads") {
        // Extend only this fixture's synthetic provider; the actual helper's
        // pipe/receipt implementation remains the existing test implementation.
        let anchor = "            if scenario == \"accepted_hang\":";
        assert_eq!(helper_source.matches(anchor).count(), 1);
        helper_source.replacen(anchor, &format!("{DYNAMIC_READ_PROVIDER}\n{anchor}"), 1)
    } else if scenario.starts_with("learning_reviewer") {
        reviewer::helper_source(helper_source)
    } else if scenario.starts_with("worker_input_transport") {
        input_answers::helper_source(helper_source)
    } else {
        helper_source.into()
    };
    fs::write(&helper, helper_source).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let profile = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        root.clone(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap();
    let profile = if scenario.starts_with("learning_reviewer") {
        profile.with_codex_learning_review_v1().unwrap()
    } else if scenario.starts_with("supervisor_reads") {
        profile.with_codex_supervisor_reads_v1().unwrap()
    } else if scenario.starts_with("worker_input_transport") {
        profile.with_codex_worker_input_answers_v1().unwrap()
    } else {
        profile
    };
    let launch = RunnerLaunch {
        protocol_version,
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: if model { Uuid::new_v4() } else { Uuid::nil() },
            action_id: if model { Uuid::new_v4() } else { Uuid::nil() },
            dispatch_id: if model { Uuid::new_v4() } else { Uuid::nil() },
            runner_instance: Uuid::new_v4(),
            scope,
            authority_digest: "a".repeat(64),
        },
        command: RunnerCommand {
            program: "/usr/bin/python3".into(),
            arguments: vec![
                helper.to_str().unwrap().into(),
                "provider".into(),
                scenario.into(),
            ],
            working_directory: root,
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 2_000,
            max_runtime_ms: 8_000,
            stop_grace_ms: 50,
            max_output_bytes: MAX_CAPTURE_BYTES,
            io_mode: RunnerIoMode::Duplex,
        },
    };
    let runner = RunnerClient::launch(&helper, launch).unwrap();
    (runner, profile, directory)
}

#[test]
fn model_transport_rejects_all_non_model_runner_purposes_before_protocol_input() {
    let mut scopes = vec![(
        RunnerScope::RuntimeProbe {
            probe_id: Uuid::new_v4(),
            purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
        },
        RUNTIME_PROBE_PROTOCOL_VERSION,
    )];
    for stage in [
        QualificationExperimentStage::PositiveControl,
        QualificationExperimentStage::Restricted,
    ] {
        scopes.push((
            RunnerScope::QualificationExperiment {
                experiment_id: Uuid::new_v4(),
                attempt_id: Uuid::new_v4(),
                stage,
            },
            QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        ));
    }
    for (scope, version) in scopes {
        let (runner, profile, _directory) =
            runner_fixture_with_scope("withhold_started", scope, version);
        assert!(runner.is_fresh_transport());
        assert!(runner.binding().run_id.is_nil());
        assert!(runner.binding().action_id.is_nil());
        assert!(runner.binding().dispatch_id.is_nil());
        assert_eq!(
            NativeTransport::attach(runner, CodexSession::new(profile).unwrap().into()).err(),
            Some(TransportError::InvalidState)
        );
    }
}

#[test]
fn model_transport_still_accepts_both_legacy_model_scopes() {
    for scope in [
        RunnerScope::ProjectWriter { generation: 1 },
        RunnerScope::Supervisor { generation: 1 },
    ] {
        let (runner, profile, _directory) =
            runner_fixture_with_scope("withhold_started", scope, PROTOCOL_VERSION);
        assert!(
            NativeTransport::attach(runner, CodexSession::new(profile).unwrap().into()).is_ok()
        );
    }
}

fn tick(transport: &mut NativeTransport) -> Vec<TransportEvent> {
    // Explicitly synthetic authority only. Production must return its actual
    // current dispatch guard after validating every ChunkWrite source.
    transport.write_next_chunk(|_| Ok(())).unwrap();
    transport.poll()
}
fn until(
    transport: &mut NativeTransport,
    mut stop: impl FnMut(&TransportEvent) -> bool,
) -> Vec<TransportEvent> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut result = Vec::new();
    loop {
        let events = tick(transport);
        let done = events.iter().any(&mut stop);
        for e in &events {
            assert!(!matches!(e, TransportEvent::Fault(_)), "unexpected {e:?}");
        }
        result.extend(events);
        if done {
            return result;
        }
        assert!(Instant::now() < deadline, "fixture did not reach boundary");
    }
}
fn ready(fixture: &mut Fixture) {
    let transport = &mut fixture.transport;
    until(transport, |e| matches!(e, TransportEvent::Started { .. }));
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let frame = session.initialize("0.1.0").unwrap();
    transport.queue_control(&frame).unwrap();
    // Wait for both physical receipt and native response, regardless of order.
    let (mut written, mut initialized) = (false, false);
    until(transport, |e| {
        written |= matches!(e, TransportEvent::FrameWritten(_));
        initialized |= matches!(
            e,
            TransportEvent::Session {
                event: SessionEvent::Initialized,
                ..
            }
        );
        written && initialized
    });
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let frame = session.initialized_notification().unwrap();
    transport.queue_control(&frame).unwrap();
    until(transport, |e| matches!(e, TransportEvent::FrameWritten(_)));
    let NativeProtocol::Codex(session) = transport.protocol_mut().unwrap() else {
        panic!()
    };
    let frame = session.open_session(None).unwrap();
    transport.queue_control(&frame).unwrap();
    let (mut written, mut opened) = (false, false);
    until(transport, |e| {
        written |= matches!(e, TransportEvent::FrameWritten(_));
        opened |= matches!(
            e,
            TransportEvent::Session {
                event: SessionEvent::SessionOpened { .. },
                ..
            }
        );
        written && opened
    });
}
fn intent(fixture: &Fixture, text: &str) -> TurnIntent {
    let r = fixture.transport.binding();
    TurnIntent::new(
        TurnBinding {
            core_instance: r.core_instance.to_string(),
            core_generation: r.core_generation,
            run_id: r.run_id.to_string(),
            action_id: r.action_id.to_string(),
            dispatch_id: r.dispatch_id.to_string(),
            authority_digest: r.authority_digest.clone(),
        },
        &fixture.profile,
        text.into(),
        Uuid::new_v4().to_string(),
    )
    .unwrap()
}

fn awaiting_read(f: &mut Fixture) -> SupervisorReadRequest {
    ready(f);
    let turn = f
        .transport
        .prepare_turn(intent(f, "synthetic bounded read context"))
        .unwrap();
    f.transport.queue_turn(&turn).unwrap();
    let (mut written, mut requested) = (false, false);
    let events = until(&mut f.transport, |e| {
        written |= matches!(e, TransportEvent::FrameWritten(w) if w.operation == OutboundOperation::StartTurn);
        requested |= matches!(
            e,
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(_)),
                ..
            }
        );
        written && requested
    });
    events
        .into_iter()
        .find_map(|e| match e {
            TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)),
                ..
            } => Some(r),
            _ => None,
        })
        .unwrap()
}
#[test]
fn dynamic_read_reply_uses_original_chunks_and_ack_without_new_turn_or_acceptance() {
    let mut f = fixture("supervisor_reads");
    let request = awaiting_read(&mut f);
    let reply = f
        .transport
        .prepare_supervisor_read_reply(&request, &"bounded-read ".repeat(3000))
        .unwrap();
    let bytes = reply.bytes().to_vec();
    let digest = reply.digest();
    f.transport.queue_control(&reply).unwrap();
    assert!(f.transport.queue_control(&reply).is_err());
    let marker = f.profile.cwd().join("dynamic-read-reply.jsonl");
    for _ in 0..3 {
        let _ = f.transport.poll();
        assert!(!marker.exists());
    }
    let mut chunks = 0;
    let mut frames = 0;
    let mut completed = false;
    let mut terminal = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while !terminal {
        f.transport
            .write_next_chunk(|chunk| {
                assert_eq!(chunk.operation(), OutboundOperation::SupervisorReadReply);
                assert_eq!(chunk.frame_bytes(), bytes);
                assert_eq!(chunk.wire_digest(), digest);
                assert_eq!(
                    chunk
                        .supervisor_read_reply()
                        .unwrap()
                        .request()
                        .request_id(),
                    request.request_id()
                );
                chunks += 1;
                Ok(())
            })
            .unwrap();
        for event in f.transport.poll() {
            match event {
                TransportEvent::FrameWritten(w)
                    if w.operation == OutboundOperation::SupervisorReadReply =>
                {
                    frames += 1;
                    assert_eq!(w.wire_digest, digest);
                    assert_eq!(w.byte_count, bytes.len());
                    assert!(w.input_digest.is_none());
                    assert!(w.approval_reply.is_none());
                }
                TransportEvent::Session {
                    event: SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(_)),
                    ..
                } => completed = true,
                TransportEvent::Session {
                    event: SessionEvent::ProviderAccepted { .. },
                    ..
                } => panic!("a read reply is not a new model turn"),
                TransportEvent::Terminal(t) => {
                    assert!(!t.descendant_quiescence_verified);
                    terminal = true;
                }
                TransportEvent::Fault(e) => panic!("unexpected {e:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline);
    }
    assert!(chunks > 1);
    assert_eq!(frames, 1);
    assert!(completed);
    assert_eq!(fs::read(marker).unwrap(), bytes);
}
#[test]
fn dynamic_read_authority_refusal_delivers_no_reply_and_cannot_be_retried() {
    let mut f = fixture("supervisor_reads");
    let r = awaiting_read(&mut f);
    let reply = f
        .transport
        .prepare_supervisor_read_reply(&r, "bounded")
        .unwrap();
    f.transport.queue_control(&reply).unwrap();
    assert_eq!(
        f.transport
            .write_next_chunk(|_| Err::<(), _>(TransportError::AuthorityRevoked)),
        Err(TransportError::AuthorityRevoked)
    );
    assert!(!f.profile.cwd().join("dynamic-read-reply.jsonl").exists());
    assert!(f.transport.queue_control(&reply).is_err());
    let deadline = Instant::now() + Duration::from_secs(3);
    while !f
        .transport
        .poll()
        .iter()
        .any(|e| matches!(e, TransportEvent::Terminal(_)))
    {
        assert!(Instant::now() < deadline);
    }
}
#[test]
fn project_writer_cannot_queue_a_supervisor_read_profile_turn() {
    let (runner, profile, directory) = runner_fixture_with_scope(
        "supervisor_reads",
        RunnerScope::ProjectWriter { generation: 1 },
        PROTOCOL_VERSION,
    );
    let transport =
        NativeTransport::attach(runner, CodexSession::new(profile.clone()).unwrap().into())
            .unwrap();
    let mut f = Fixture {
        transport,
        profile,
        _directory: directory,
    };
    ready(&mut f);
    assert_eq!(
        f.transport
            .prepare_turn(intent(&f, "unauthorized role"))
            .err(),
        Some(TransportError::BindingMismatch)
    );
}

#[test]
fn two_outstanding_reads_deliver_serial_frames_before_provider_emits_completions() {
    let mut f = fixture("supervisor_reads_two");
    ready(&mut f);
    let turn = f
        .transport
        .prepare_turn(intent(&f, "synthetic parallel reads"))
        .unwrap();
    f.transport.queue_turn(&turn).unwrap();
    let (mut turn_written, mut requests) = (false, Vec::new());
    until(&mut f.transport, |e| {
        turn_written |= matches!(e,TransportEvent::FrameWritten(w) if w.operation==OutboundOperation::StartTurn);
        if let TransportEvent::Session {
            event: SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)),
            ..
        } = e
        {
            requests.push(r.clone());
        }
        turn_written && requests.len() == 2
    });
    let mut expected = Vec::new();
    let mut completions = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        let reply = f
            .transport
            .prepare_supervisor_read_reply(request, &format!("reply {index}"))
            .unwrap();
        expected.extend_from_slice(reply.bytes());
        f.transport.queue_control(&reply).unwrap();
        let events = until(
            &mut f.transport,
            |e| matches!(e,TransportEvent::FrameWritten(w) if w.operation==OutboundOperation::SupervisorReadReply),
        );
        for e in events {
            if let TransportEvent::Session {
                event: SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(call)),
                ..
            } = e
            {
                completions.push(call.call_id().to_string());
            }
        }
        if index == 0 {
            assert!(
                completions.is_empty(),
                "provider deliberately waits for both replies"
            );
        }
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while completions.len() < 2 {
        for e in f.transport.poll() {
            match e {
                TransportEvent::Session {
                    event: SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(call)),
                    ..
                } => completions.push(call.call_id().to_string()),
                TransportEvent::Fault(error) => panic!("{error:?}"),
                _ => {}
            }
        }
        assert!(Instant::now() < deadline);
    }
    assert_eq!(completions, ["read-2", "read-1"]);
    assert_eq!(
        fs::read(f.profile.cwd().join("dynamic-read-reply.jsonl")).unwrap(),
        expected
    );
}

#[test]
fn attach_rejects_a_runner_after_polling_even_before_any_output() {
    let (mut runner, profile, _directory) = runner_fixture("withhold_started");
    assert!(runner.is_fresh_transport());
    // Freshness ends at the first poll, even if no observation is available.
    // The helper deliberately never emits Started: this proves the actual
    // attachment contract without depending on Python/native-child startup time.
    assert!(matches!(
        runner.poll(Duration::ZERO).unwrap(),
        ClientPoll::Pending
    ));
    assert!(!runner.is_fresh_transport());
    let result = NativeTransport::attach(runner, CodexSession::new(profile).unwrap().into());
    assert_eq!(result.err(), Some(TransportError::InvalidState));
}

#[test]
fn polling_never_sends_queued_input_and_every_chunk_needs_its_own_guard() {
    let mut f = fixture("normal");
    ready(&mut f);
    let prepared = intent(&f, &"chunk context ".repeat(3_000));
    let frame = f.transport.prepare_turn(prepared).unwrap();
    let digest = frame.digest();
    let input = frame.bytes().to_vec();
    f.transport.queue_turn(&frame).unwrap();
    for _ in 0..3 {
        assert!(f.transport.poll().is_empty());
    }
    let mut cursor = 0;
    let mut writes = 0;
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut ended = false;
    while !ended {
        let outcome = f
            .transport
            .write_next_chunk(|chunk| {
                assert_eq!(chunk.offset(), cursor);
                assert_eq!(chunk.wire_digest(), digest);
                assert_eq!(chunk.frame_bytes(), input);
                assert_eq!(chunk.bytes(), &input[cursor..cursor + chunk.byte_count()]);
                assert_eq!(chunk.profile(), Some(&f.profile));
                assert_eq!(chunk.source().command.working_directory, f.profile.cwd());
                assert_eq!(chunk.operation(), OutboundOperation::StartTurn);
                writes += 1;
                Ok(())
            })
            .unwrap();
        if let WriteOutcome::ControlSent {
            offset, byte_count, ..
        } = outcome
        {
            assert_eq!(offset, cursor);
            cursor += byte_count;
        }
        for event in f.transport.poll() {
            assert!(!matches!(event, TransportEvent::Fault(_)), "{event:?}");
            if let TransportEvent::Terminal(_) = event {
                ended = true;
            }
        }
        assert!(Instant::now() < deadline);
    }
    assert!(writes > 1);
    assert_eq!(cursor, input.len());
}

#[test]
fn split_json_utf8_and_delayed_receipts_preserve_early_acceptance_and_exact_input() {
    let mut f = fixture("normal");
    ready(&mut f);
    let text = "context 🦀 ".repeat(4_000);
    let prepared = intent(&f, &text);
    let frame = f.transport.prepare_turn(prepared).unwrap();
    let expected_digest = frame.digest();
    let expected_bytes = frame.bytes().len();
    f.transport.queue_turn(&frame).unwrap();
    let events = until(&mut f.transport, |e| {
        matches!(e, TransportEvent::Terminal(_))
    });
    let accepted = events
        .iter()
        .position(|e| {
            matches!(
                e,
                TransportEvent::Session {
                    event: SessionEvent::ProviderAccepted { .. },
                    ..
                }
            )
        })
        .unwrap();
    let written = events
        .iter()
        .position(|e| matches!(e, TransportEvent::FrameWritten(_)))
        .unwrap();
    assert!(
        accepted < written,
        "native acceptance must precede fixture's delayed pipe receipts"
    );
    let receipt = match &events[written] {
        TransportEvent::FrameWritten(r) => r,
        _ => panic!(),
    };
    assert_eq!(receipt.wire_digest, expected_digest);
    assert_eq!(receipt.byte_count, expected_bytes);
    assert!(receipt.last_control_sequence > receipt.first_control_sequence);
    let expected = format!("🦀 {:x}", Sha256::digest(text.as_bytes()));
    assert!(events.iter().any(|e|matches!(e,TransportEvent::Session {event:SessionEvent::Observed {event,..},..} if matches!(&event.body,EventBody::TextDelta {text} if text==&expected))));
    assert!(events
        .iter()
        .any(|e| matches!(e, TransportEvent::Stderr { .. })));
    assert!(events.iter().any(|e|matches!(e,TransportEvent::Terminal(t) if !t.descendant_quiescence_verified && !t.workspace_reconciled)));
}

#[test]
fn helper_backpressure_retries_only_the_refused_range() {
    let mut f = fixture("backpressure");
    ready(&mut f);
    // JSON escaping produces a wire frame larger than the helper's 128 KiB
    // pending input allowance while remaining inside the 128 KiB prompt limit.
    let prepared = intent(&f, &"\\".repeat(120_000));
    let frame = f.transport.prepare_turn(prepared).unwrap();
    let expected = frame.bytes().len();
    f.transport.queue_turn(&frame).unwrap();
    let (mut cursor, mut refused, mut ended) = (0, false, false);
    let deadline = Instant::now() + Duration::from_secs(6);
    while !ended {
        let outcome = f
            .transport
            .write_next_chunk(|chunk| {
                assert_eq!(chunk.offset(), cursor);
                Ok(())
            })
            .unwrap();
        match outcome {
            WriteOutcome::ControlSent {
                offset, byte_count, ..
            } => {
                assert_eq!(offset, cursor);
                cursor += byte_count;
            }
            WriteOutcome::Backpressure => refused = true,
            _ => {}
        }
        for event in f.transport.poll() {
            assert!(!matches!(event, TransportEvent::Fault(_)), "{event:?}");
            ended |= matches!(event, TransportEvent::Terminal(_));
        }
        assert!(Instant::now() < deadline);
    }
    assert!(refused);
    assert_eq!(cursor, expected);
}

#[test]
fn authority_revocation_between_chunks_sends_no_remaining_bytes() {
    let mut f = fixture("hang");
    ready(&mut f);
    let prepared = intent(&f, &"x".repeat(60_000));
    let frame = f.transport.prepare_turn(prepared).unwrap();
    f.transport.queue_turn(&frame).unwrap();
    assert!(matches!(
        f.transport.write_next_chunk(|_| Ok(())).unwrap(),
        WriteOutcome::ControlSent { offset: 0, .. }
    ));
    let denied = f
        .transport
        .write_next_chunk::<()>(|chunk| {
            assert_eq!(chunk.offset(), MAX_IO_CHUNK_BYTES);
            Err(TransportError::AuthorityRevoked)
        })
        .unwrap_err();
    assert_eq!(denied, TransportError::AuthorityRevoked);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut saw_fault = false;
    let mut ended = false;
    while !ended {
        for event in f.transport.poll() {
            saw_fault |= matches!(
                event,
                TransportEvent::Fault(TransportError::AuthorityRevoked)
            );
            assert!(!matches!(event, TransportEvent::FrameWritten(_)));
            ended |= matches!(event, TransportEvent::Terminal(_));
        }
        assert!(Instant::now() < deadline);
    }
    assert!(saw_fault);
    assert_eq!(
        f.transport.write_next_chunk(|_| Ok(())).unwrap_err(),
        TransportError::Fenced
    );
}

#[test]
fn malformed_or_truncated_provider_output_fences_and_retains_terminal_evidence() {
    for scenario in ["malformed", "truncated"] {
        let mut f = fixture(scenario);
        ready(&mut f);
        let prepared = intent(&f, "context");
        let frame = f.transport.prepare_turn(prepared).unwrap();
        f.transport.queue_turn(&frame).unwrap();
        let deadline = Instant::now() + Duration::from_secs(4);
        let (mut fault, mut terminal) = (false, false);
        while !terminal {
            if !fault {
                let _ = f.transport.write_next_chunk(|_| Ok(()));
            }
            for event in f.transport.poll() {
                fault |= matches!(
                    event,
                    TransportEvent::Fault(TransportError::ProviderProtocol)
                );
                terminal |= matches!(event, TransportEvent::Terminal(_));
            }
            assert!(Instant::now() < deadline);
        }
        assert!(fault);
    }
}

#[test]
fn second_action_and_start_turn_control_bypass_are_rejected_before_writes() {
    for bypass in [false, true] {
        let mut f = fixture("hang");
        ready(&mut f);
        let prepared = intent(&f, "context");
        let frame = f.transport.prepare_turn(prepared).unwrap();
        let error = if bypass {
            f.transport.queue_control(&frame).unwrap_err()
        } else {
            let next = intent(&f, "another action");
            f.transport.prepare_turn(next).unwrap_err()
        };
        assert_eq!(error, TransportError::BindingMismatch);
        assert_eq!(
            f.transport.queue_turn(&frame).unwrap_err(),
            TransportError::Fenced
        );
    }
}

#[test]
fn explicit_cancel_stops_an_active_synthetic_child_without_claiming_success() {
    let mut f = fixture("hang");
    ready(&mut f);
    let prepared = intent(&f, "context");
    let frame = f.transport.prepare_turn(prepared).unwrap();
    f.transport.queue_turn(&frame).unwrap();
    until(&mut f.transport, |e| {
        matches!(e, TransportEvent::FrameWritten(_))
    });
    f.transport.cancel().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let events = f.transport.poll();
        if let Some(TransportEvent::Terminal(t)) = events
            .iter()
            .find(|e| matches!(e, TransportEvent::Terminal(_)))
        {
            assert_eq!(t.reason, StopReason::StopRequested);
            assert_eq!(t.effect_outcome, EffectOutcome::Unknown);
            break;
        }
        assert!(Instant::now() < deadline);
    }
}

#[test]
fn runner_failure_after_cancel_is_observable_once_and_never_restores_input() {
    let mut f = fixture("cancel_helper_failure");
    ready(&mut f);
    let prepared = intent(&f, "context");
    let frame = f.transport.prepare_turn(prepared).unwrap();
    f.transport.queue_turn(&frame).unwrap();
    until(&mut f.transport, |event| {
        matches!(event, TransportEvent::FrameWritten(_))
    });
    f.transport.cancel().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut faults = Vec::new();
    while faults.is_empty() {
        for event in f.transport.poll() {
            match event {
                TransportEvent::Fault(error) => faults.push(error),
                TransportEvent::Terminal(_) => panic!("helper supplied no terminal evidence"),
                TransportEvent::FrameWritten(_) => panic!("input cannot resume after cancel"),
                _ => {}
            }
        }
        assert!(
            Instant::now() < deadline,
            "cancelled runner failure was suppressed"
        );
    }
    assert_eq!(
        faults,
        vec![TransportError::Runner(ClientError::ProtocolViolation)]
    );
    for _ in 0..3 {
        assert!(f.transport.poll().is_empty());
    }
    let mut attempted_write = false;
    assert_eq!(
        f.transport
            .write_next_chunk(|_| {
                attempted_write = true;
                Ok(())
            })
            .unwrap_err(),
        TransportError::Fenced
    );
    assert!(!attempted_write);
    assert!(f.transport.protocol_mut().is_err());
}

fn pending_approval(f: &mut Fixture) -> SessionApproval {
    ready(f);
    let input = intent(f, "synthetic approval context");
    let frame = f.transport.prepare_turn(input).unwrap();
    f.transport.queue_turn(&frame).unwrap();
    let events = until(&mut f.transport, |event| {
        matches!(
            event,
            TransportEvent::Session {
                event: SessionEvent::ApprovalRequested(_),
                ..
            }
        )
    });
    // The helper holds this receipt until the test explicitly releases it.
    assert!(!events
        .iter()
        .any(|event| matches!(event, TransportEvent::FrameWritten(_))));
    events
        .into_iter()
        .find_map(|event| match event {
            TransportEvent::Session {
                event: SessionEvent::ApprovalRequested(request),
                ..
            } => Some(request),
            _ => None,
        })
        .unwrap()
}

fn prepare_reply(
    f: &mut Fixture,
    request: &SessionApproval,
    choice: ApprovalChoice,
) -> OutboundFrame {
    let NativeProtocol::Codex(session) = f.transport.protocol_mut().unwrap() else {
        panic!()
    };
    session.prepare_approval_reply(request, choice).unwrap()
}

fn release_turn_receipt(f: &mut Fixture) {
    fs::write(f.profile.cwd().join("allow-turn-receipt"), b"release").unwrap();
    let events = until(&mut f.transport, |event| {
        matches!(event, TransportEvent::FrameWritten(_))
    });
    for event in events {
        if let TransportEvent::FrameWritten(written) = event {
            assert_eq!(written.operation, OutboundOperation::StartTurn);
            assert!(written.approval_reply.is_none());
        }
    }
}

fn poll_only_until(
    f: &mut Fixture,
    mut done: impl FnMut(&TransportEvent) -> bool,
) -> Vec<TransportEvent> {
    let deadline = Instant::now() + Duration::from_secs(4);
    let mut result = Vec::new();
    loop {
        let events = f.transport.poll();
        let reached = events.iter().any(&mut done);
        result.extend(events);
        if reached {
            return result;
        }
        assert!(
            Instant::now() < deadline,
            "read-only poll did not reach boundary"
        );
    }
}

#[test]
fn approval_busy_retry_is_unclaimed_and_exact_reply_requires_guard_then_retains_late_receipt() {
    for choice in [ApprovalChoice::AcceptOnce, ApprovalChoice::Decline] {
        let mut f = fixture("approval_transport");
        let request = pending_approval(&mut f);
        let reply = prepare_reply(&mut f, &request, choice);
        let digest = reply.digest();
        for _ in 0..2 {
            assert_eq!(f.transport.queue_control(&reply), Err(TransportError::Busy));
        }
        release_turn_receipt(&mut f);
        f.transport.queue_control(&reply).unwrap();
        assert_eq!(f.transport.queue_control(&reply), Err(TransportError::Busy));
        for _ in 0..3 {
            assert!(f.transport.poll().is_empty());
        }
        let replies = f.profile.cwd().join("approval-replies.jsonl");
        assert!(!replies.exists());
        assert!(!f.profile.cwd().join("approval-tool-effect").exists());
        let mut guards = 0;
        let outcome = f
            .transport
            .write_next_chunk(|chunk| {
                guards += 1;
                assert_eq!(chunk.operation(), OutboundOperation::ApprovalReply);
                assert_eq!(chunk.wire_digest(), digest);
                assert_eq!(chunk.frame_bytes(), reply.bytes());
                assert_eq!(chunk.binding(), Some(&request.binding));
                assert_eq!(chunk.approval_reply().unwrap().request(), &request);
                assert_eq!(chunk.approval_reply().unwrap().choice(), choice);
                assert_eq!(chunk.approval_reply().unwrap().profile(), &f.profile);
                assert!(chunk.input_digest().is_none());
                assert!(chunk.profile_digest().is_none());
                assert!(chunk.profile().is_none());
                Ok(()) // Explicit synthetic gate; never production authority.
            })
            .unwrap();
        assert!(matches!(
            outcome,
            WriteOutcome::ControlSent { offset: 0, .. }
        ));
        assert_eq!(guards, 1);
        let events = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
        assert!(!events
            .iter()
            .any(|event| matches!(event, TransportEvent::Fault(_))));
        let resolved = events
            .iter()
            .position(|event| {
                matches!(
                    event,
                    TransportEvent::Session {
                        event: SessionEvent::ApprovalResolved { .. },
                        ..
                    }
                )
            })
            .unwrap();
        let written = events
            .iter()
            .position(|event| matches!(event, TransportEvent::FrameWritten(_)))
            .unwrap();
        assert!(
            resolved < written,
            "native resolution must precede the deliberately held receipt"
        );
        let receipts: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                TransportEvent::FrameWritten(written) => Some(written),
                _ => None,
            })
            .collect();
        assert_eq!(receipts.len(), 1);
        let receipt = receipts[0];
        assert_eq!(receipt.operation, OutboundOperation::ApprovalReply);
        assert_eq!(receipt.wire_digest, digest);
        assert_eq!(receipt.byte_count, reply.bytes().len());
        assert_eq!(receipt.binding.as_ref(), Some(&request.binding));
        assert_eq!(receipt.approval_reply.as_ref().unwrap().request(), &request);
        assert_eq!(receipt.approval_reply.as_ref().unwrap().choice(), choice);
        assert!(receipt.input_digest.is_none());
        assert!(receipt.profile_digest.is_none());
        assert_eq!(fs::read(&replies).unwrap(), reply.bytes());
        assert_eq!(
            f.profile.cwd().join("approval-tool-effect").exists(),
            choice == ApprovalChoice::AcceptOnce
        );
        assert_eq!(
            f.transport.queue_control(&reply),
            Err(TransportError::Fenced)
        );
    }
}

#[test]
fn approval_native_resolution_or_completion_before_remaining_write_fences_without_calling_guard() {
    for scenario in [
        "approval_transport_resolved",
        "approval_transport_item",
        "approval_transport_turn",
    ] {
        let mut f = fixture(scenario);
        let request = pending_approval(&mut f);
        let reply = prepare_reply(&mut f, &request, ApprovalChoice::AcceptOnce);
        release_turn_receipt(&mut f);
        f.transport.queue_control(&reply).unwrap();
        fs::write(f.profile.cwd().join("invalidate-approval"), b"invalidate").unwrap();
        let events = poll_only_until(&mut f, |event| match event {
            TransportEvent::Session {
                event: SessionEvent::ApprovalResolved { .. },
                ..
            } => true,
            TransportEvent::Session {
                event: SessionEvent::Observed { event, .. },
                ..
            } => matches!(
                event.body,
                EventBody::TurnCompleted { .. }
                    | EventBody::ToolObserved {
                        phase: codeswitch_providers::ItemPhase::Completed,
                        ..
                    }
            ),
            _ => false,
        });
        assert!(!events.iter().any(|event| matches!(
            event,
            TransportEvent::Fault(_) | TransportEvent::FrameWritten(_)
        )));
        // Supported replies fit in one chunk; this is the entire remaining
        // unsent chunk, not a fabricated oversized native response.
        assert_eq!(
            f.transport
                .write_next_chunk::<()>(|_| panic!("stale reply reached authority guard")),
            Err(TransportError::ProviderProtocol)
        );
        let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
        assert!(ended.iter().any(|event| matches!(
            event,
            TransportEvent::Fault(TransportError::ProviderProtocol)
        )));
        assert!(!ended
            .iter()
            .any(|event| matches!(event, TransportEvent::FrameWritten(_))));
        assert!(!f.profile.cwd().join("approval-replies.jsonl").exists());
        assert!(!f.profile.cwd().join("approval-tool-effect").exists());
    }
}

#[test]
fn approval_protocol_support_cannot_bypass_independent_current_authority() {
    let mut f = fixture("approval_transport");
    let request = pending_approval(&mut f);
    let reply = prepare_reply(&mut f, &request, ApprovalChoice::AcceptOnce);
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    assert_eq!(
        f.transport.write_next_chunk::<()>(|chunk| {
            assert_eq!(chunk.approval_reply().unwrap().request(), &request);
            Err(TransportError::AuthorityRevoked)
        }),
        Err(TransportError::AuthorityRevoked)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert!(ended.iter().any(|event| matches!(
        event,
        TransportEvent::Fault(TransportError::AuthorityRevoked)
    )));
    assert!(!ended
        .iter()
        .any(|event| matches!(event, TransportEvent::FrameWritten(_))));
    assert!(!f.profile.cwd().join("approval-replies.jsonl").exists());
}

fn foreign_reply(f: &Fixture, request: &SessionApproval) -> OutboundFrame {
    fn receive(session: &mut CodexSession, value: Value) {
        session
            .receive(&serde_json::to_vec(&value).unwrap())
            .unwrap();
    }
    let mut session = CodexSession::new(f.profile.clone()).unwrap();
    session.initialize("0.1.0").unwrap();
    receive(
        &mut session,
        json!({"id":0,"result":{"userAgent":"synthetic codex"}}),
    );
    session.initialized_notification().unwrap();
    session.open_session(None).unwrap();
    receive(
        &mut session,
        json!({"id":1,"result":{"thread":{"id":request.native_session_id},"cwd":f.profile.cwd(),"model":"fixture-model","modelProvider":"openai","approvalPolicy":"untrusted","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false}}}),
    );
    session
        .start_turn(intent(f, "synthetic approval context"))
        .unwrap();
    receive(
        &mut session,
        json!({"id":2,"result":{"turn":{"id":request.native_turn_id,"status":"inProgress"}}}),
    );
    receive(
        &mut session,
        json!({"method":"item/started","params":{"threadId":request.native_session_id,"turnId":request.native_turn_id,"item":{"id":request.item_id,"type":"commandExecution","command":request.command,"cwd":request.cwd}}}),
    );
    receive(
        &mut session,
        json!({"id":request.request_id,"method":"item/commandExecution/requestApproval","params":{"threadId":request.native_session_id,"turnId":request.native_turn_id,"itemId":request.item_id,"startedAtMs":100,"command":request.command,"cwd":request.cwd,"approvalId":request.callback_id}}),
    );
    session
        .prepare_approval_reply(request, ApprovalChoice::AcceptOnce)
        .unwrap()
}

#[test]
fn approval_frame_from_identical_foreign_session_or_already_claimed_request_cannot_queue() {
    for foreign in [false, true] {
        let mut f = fixture("approval_transport");
        let request = pending_approval(&mut f);
        let reply = if foreign {
            foreign_reply(&f, &request)
        } else {
            let frame = prepare_reply(&mut f, &request, ApprovalChoice::AcceptOnce);
            let NativeProtocol::Codex(session) = f.transport.protocol_mut().unwrap() else {
                panic!()
            };
            drop(session.claim_approval_reply(&frame).unwrap());
            frame
        };
        release_turn_receipt(&mut f);
        assert_eq!(
            f.transport.queue_control(&reply),
            Err(TransportError::ProviderProtocol)
        );
        poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
        assert!(!f.profile.cwd().join("approval-replies.jsonl").exists());
        assert!(!f.profile.cwd().join("approval-tool-effect").exists());
    }
}

#[test]
fn retained_attach_rejection_keeps_original_polled_runner_and_deadline() {
    let (mut runner, profile, _directory) = runner_fixture("withhold_started");
    let binding = runner.binding().clone();
    let launch = serde_json::to_value(runner.launch_spec()).unwrap();
    let remaining = runner.remaining_runtime();
    assert!(matches!(
        runner.poll(Duration::ZERO).unwrap(),
        ClientPoll::Pending
    ));
    let (error, original) = match NativeTransport::attach_retained(
        runner,
        CodexSession::new(profile).unwrap().into(),
    ) {
        Err(pair) => pair,
        Ok(_) => panic!("already polled runner attached"),
    };
    assert_eq!(error, TransportError::InvalidState);
    assert_eq!(original.binding(), &binding);
    assert_eq!(
        serde_json::to_value(original.launch_spec()).unwrap(),
        launch
    );
    assert!(!original.is_fresh_transport());
    assert!(original.remaining_runtime() <= remaining);
    // This helper never launches a native child. Dropping this returned original
    // closes its actual pipe; no replacement helper or reconstructed owner exists.
    drop(original);
}
#[test]
fn retained_attach_rejection_preserves_excluded_scope_without_protocol_input() {
    let scope = RunnerScope::RuntimeProbe {
        probe_id: Uuid::new_v4(),
        purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
    };
    let (runner, profile, _directory) = runner_fixture_with_scope(
        "withhold_started",
        scope.clone(),
        RUNTIME_PROBE_PROTOCOL_VERSION,
    );
    let binding = runner.binding().clone();
    let launch = serde_json::to_value(runner.launch_spec()).unwrap();
    let (error, original) = match NativeTransport::attach_retained(
        runner,
        CodexSession::new(profile).unwrap().into(),
    ) {
        Err(pair) => pair,
        Ok(_) => panic!("non-model scope attached"),
    };
    assert_eq!(error, TransportError::InvalidState);
    assert_eq!(original.binding(), &binding);
    assert_eq!(original.binding().scope, scope);
    assert_eq!(
        serde_json::to_value(original.launch_spec()).unwrap(),
        launch
    );
    assert!(original.is_fresh_transport());
    drop(original);
}

#[path = "native_transport/input_answers.rs"]
mod input_answers;

#[path = "native_transport/reviewer.rs"]
mod reviewer;
