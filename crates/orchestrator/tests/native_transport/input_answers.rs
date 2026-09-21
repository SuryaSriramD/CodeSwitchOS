//! Actual pipes and synthetic children, with synthetic write guards only.
//! These tests do not qualify a provider, admission policy or downstream effect.
use super::*;
use codeswitch_providers::RequestId;

pub(super) fn helper_source(source: &str) -> String {
    let anchor = "            if scenario == \"accepted_hang\":";
    assert_eq!(source.matches(anchor).count(), 1);
    let mut source = source.replacen(
        anchor,
        &format!(
            "{}\n{anchor}",
            include_str!("../fixtures/native_transport_input_answers.py")
        ),
        1,
    );
    let anchor = "            if defer_turn and scenario.startswith(\"approval_transport\"):";
    assert_eq!(source.matches(anchor).count(), 1);
    source = source.replacen(
        anchor,
        "            if defer_turn and scenario.startswith((\"approval_transport\", \"worker_input_transport\")):",
        1,
    );
    let anchor = "                        elif native_frame.get(\"id\") == \"request-87\" and \"result\" in native_frame:";
    assert_eq!(source.matches(anchor).count(), 1);
    source.replacen(
        anchor,
        "                        elif native_frame.get(\"id\") in (\"request-87\", \"worker-input-87\", 9007199254740993) and \"result\" in native_frame:",
        1,
    )
}

fn worker(scenario: &str, scope: RunnerScope) -> Fixture {
    let (runner, profile, directory) = runner_fixture_with_scope(scenario, scope, PROTOCOL_VERSION);
    let transport =
        NativeTransport::attach(runner, CodexSession::new(profile.clone()).unwrap().into())
            .unwrap();
    Fixture {
        transport,
        profile,
        _directory: directory,
    }
}

fn writer(scenario: &str) -> Fixture {
    worker(scenario, RunnerScope::ProjectWriter { generation: 1 })
}

fn awaiting_input(f: &mut Fixture) -> SessionInputRequest {
    ready(f);
    let turn = f
        .transport
        .prepare_turn(intent(f, "synthetic explicit User input context"))
        .unwrap();
    let expected = turn.bytes().to_vec();
    f.transport.queue_turn(&turn).unwrap();
    let events = until(&mut f.transport, |event| {
        matches!(
            event,
            TransportEvent::Session {
                event: SessionEvent::InputRequested(_),
                ..
            }
        )
    });
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TransportEvent::FrameWritten(_))),
        "original StartTurn receipt must remain held by the fixture"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                TransportEvent::Session {
                    event: SessionEvent::ProviderAccepted { .. },
                    ..
                }
            ))
            .count(),
        1
    );
    assert_eq!(
        fs::read(f.profile.cwd().join("worker-input-turns.jsonl")).unwrap(),
        expected
    );
    events
        .into_iter()
        .find_map(|event| match event {
            TransportEvent::Session {
                event: SessionEvent::InputRequested(request),
                ..
            } => Some(request),
            _ => None,
        })
        .unwrap()
}

fn answers() -> InputAnswers {
    BTreeMap::from([
        ("direction".into(), vec!["Inspect".into()]),
        (
            "notes".into(),
            vec![
                "Keep the exact \"User\" choice 🦀".into(),
                "No inferred action".into(),
            ],
        ),
    ])
}

fn prepare(f: &mut Fixture, request: &SessionInputRequest) -> OutboundFrame {
    let NativeProtocol::Codex(protocol) = f.transport.protocol_mut().unwrap() else {
        panic!()
    };
    protocol.prepare_input_reply(request, &answers()).unwrap()
}

fn assert_original_turn_once(f: &Fixture) {
    let bytes = fs::read(f.profile.cwd().join("worker-input-turns.jsonl")).unwrap();
    let lines: Vec<Value> = bytes
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["method"], "turn/start");
}

fn assert_no_answer(f: &Fixture, events: &[TransportEvent]) {
    assert!(!f.profile.cwd().join("worker-input-replies.jsonl").exists());
    assert!(!events.iter().any(|event| matches!(event,
        TransportEvent::FrameWritten(written) if written.operation == OutboundOperation::InputReply)));
    assert_original_turn_once(f);
}

fn assert_receipt(
    events: &[TransportEvent],
    request: &SessionInputRequest,
    reply: &OutboundFrame,
    profile: &SessionProfile,
) {
    let receipts: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TransportEvent::FrameWritten(written) => Some(written),
            _ => None,
        })
        .collect();
    assert_eq!(receipts.len(), 1);
    let receipt = receipts[0];
    assert_eq!(receipt.operation, OutboundOperation::InputReply);
    assert_eq!(receipt.wire_digest, reply.digest());
    assert_eq!(receipt.byte_count, reply.bytes().len());
    assert_eq!(receipt.binding.as_ref(), Some(request.binding()));
    assert!(receipt.first_control_sequence > 0);
    assert_eq!(
        receipt.first_control_sequence,
        receipt.last_control_sequence
    );
    assert!(receipt.last_result_sequence > 0);
    assert!(receipt.approval_reply.is_none());
    assert!(receipt.input_digest.is_none());
    assert!(receipt.profile_digest.is_none());
    let metadata = receipt.input_reply.as_ref().unwrap();
    assert_eq!(metadata.request(), request);
    assert_eq!(metadata.answers(), &answers());
    assert_eq!(
        metadata.answer_digest(),
        input_answers_digest(request, &answers()).unwrap()
    );
    assert_eq!(metadata.profile(), profile);
    assert_eq!(metadata.profile_digest(), profile.digest());
}

fn exercise_exact_reply(scenario: &str, expected_id: RequestId) {
    let mut f = writer(scenario);
    let request = awaiting_input(&mut f);
    assert_eq!(request.request_id(), &expected_id);
    let reply = prepare(&mut f, &request);
    assert_eq!(
        serde_json::from_slice::<Value>(reply.bytes()).unwrap(),
        json!({"id": expected_id, "result": {"answers": {
            "direction": {"answers": ["Inspect"]},
            "notes": {"answers": ["Keep the exact \"User\" choice 🦀", "No inferred action"]}
        }}})
    );
    assert!(reply.bytes().len() <= MAX_IO_CHUNK_BYTES);
    let remaining = f.transport.remaining_runtime();
    for _ in 0..2 {
        assert_eq!(f.transport.queue_control(&reply), Err(TransportError::Busy));
    }
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    assert_eq!(f.transport.queue_control(&reply), Err(TransportError::Busy));
    assert!(f.transport.remaining_runtime() <= remaining);
    for _ in 0..3 {
        assert!(f.transport.poll().is_empty());
    }
    assert!(!f.profile.cwd().join("worker-input-replies.jsonl").exists());
    let mut guard_calls = 0;
    assert!(matches!(
        f.transport
            .write_next_chunk(|chunk| {
                guard_calls += 1;
                assert_eq!(chunk.operation(), OutboundOperation::InputReply);
                assert_eq!(chunk.offset(), 0);
                assert_eq!(chunk.frame_bytes(), reply.bytes());
                assert_eq!(chunk.bytes(), reply.bytes());
                assert_eq!(chunk.wire_digest(), reply.digest());
                assert_eq!(chunk.binding(), Some(request.binding()));
                assert!(matches!(
                    chunk.source().binding.scope,
                    RunnerScope::ProjectWriter { .. }
                ));
                let metadata = chunk.input_reply().unwrap();
                assert_eq!(metadata.request(), &request);
                assert_eq!(metadata.answers(), &answers());
                assert_eq!(
                    metadata.answer_digest(),
                    input_answers_digest(&request, &answers()).unwrap()
                );
                assert_eq!(metadata.profile(), &f.profile);
                assert_eq!(metadata.profile_digest(), f.profile.digest());
                assert!(chunk.approval_reply().is_none());
                assert!(chunk.supervisor_read_reply().is_none());
                assert!(chunk.input_digest().is_none());
                assert!(chunk.profile_digest().is_none());
                assert!(chunk.profile().is_none());
                Ok(()) // Synthetic write gate; no production admission claim.
            })
            .unwrap(),
        WriteOutcome::ControlSent { offset: 0, .. }
    ));
    assert_eq!(guard_calls, 1);
    let events = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert!(!events
        .iter()
        .any(|event| matches!(event, TransportEvent::Fault(_))));
    let resolved = events.iter().position(|event| matches!(event,
        TransportEvent::Session { event: SessionEvent::InputRequestResolved { request_id, request_digest, binding }, .. }
            if request_id == request.request_id() && request_digest == request.request_digest() && binding == request.binding())).unwrap();
    let written = events
        .iter()
        .position(|event| matches!(event, TransportEvent::FrameWritten(_)))
        .unwrap();
    assert!(
        resolved < written,
        "fixture holds the physical receipt until native output drains"
    );
    assert_receipt(&events, &request, &reply, &f.profile);
    assert!(events.iter().any(|event| matches!(event,
        TransportEvent::Session { event: SessionEvent::Observed { binding, event }, .. }
            if binding == request.binding() && matches!(&event.body, EventBody::TextDelta { text } if text == "Synthetic answer received on original turn"))));
    assert!(events.iter().any(|event| matches!(event,
        TransportEvent::Session { event: SessionEvent::Observed { binding, event }, .. }
            if binding == request.binding() && matches!(&event.body, EventBody::TurnCompleted { .. }))));
    assert!(!events.iter().any(|event| matches!(
        event,
        TransportEvent::Session {
            event: SessionEvent::ProviderAccepted { .. },
            ..
        }
    )));
    assert!(events
        .iter()
        .any(|event| matches!(event, TransportEvent::Terminal(t)
        if !t.descendant_quiescence_verified && !t.workspace_reconciled)));
    assert_eq!(
        fs::read(f.profile.cwd().join("worker-input-replies.jsonl")).unwrap(),
        reply.bytes()
    );
    assert_original_turn_once(&f);
    assert_eq!(
        f.transport.queue_control(&reply),
        Err(TransportError::Fenced)
    );
}

#[test]
fn original_string_request_busy_retry_writes_exact_answers_and_continues_same_turn() {
    exercise_exact_reply(
        "worker_input_transport",
        RequestId::Text("worker-input-87".into()),
    );
}

#[test]
fn original_large_numeric_request_id_and_exact_answer_map_survive_actual_pipe() {
    exercise_exact_reply(
        "worker_input_transport_numeric",
        RequestId::Number(9_007_199_254_740_993),
    );
}

#[test]
fn observed_resolution_before_remaining_answer_chunk_fences_without_authority_callback() {
    let mut f = writer("worker_input_transport_resolved");
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    fs::write(
        f.profile.cwd().join("invalidate-input"),
        b"resolve original",
    )
    .unwrap();
    let observed = poll_only_until(&mut f, |event| {
        matches!(event,
        TransportEvent::Session { event: SessionEvent::InputRequestResolved { request_id, request_digest, binding }, .. }
            if request_id == request.request_id() && request_digest == request.request_digest() && binding == request.binding())
    });
    assert!(!observed.iter().any(|event| matches!(
        event,
        TransportEvent::Fault(_) | TransportEvent::FrameWritten(_)
    )));
    // Accepted response maps fit in one real chunk. This is its entire unsent
    // range; no fabricated oversized reply is used to suggest partial coverage.
    assert_eq!(
        f.transport
            .write_next_chunk::<()>(|_| panic!("resolved callback reached write guard")),
        Err(TransportError::ProviderProtocol)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert!(ended.iter().any(|event| matches!(
        event,
        TransportEvent::Fault(TransportError::ProviderProtocol)
    )));
    assert_no_answer(&f, &ended);
}

#[test]
fn stop_before_remaining_answer_chunk_prevents_new_bytes_and_keeps_original_deadline() {
    let mut f = writer("worker_input_transport");
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    let remaining = f.transport.remaining_runtime();
    f.transport.cancel().unwrap();
    assert_eq!(
        f.transport
            .write_next_chunk::<()>(|_| panic!("stopped reply reached write guard")),
        Err(TransportError::Fenced)
    );
    assert!(f.transport.remaining_runtime() <= remaining);
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert_no_answer(&f, &ended);
    assert_eq!(
        f.transport.queue_control(&reply),
        Err(TransportError::Fenced)
    );
}

#[test]
fn current_authority_refusal_cannot_be_replaced_by_protocol_input_answer_support() {
    let mut f = writer("worker_input_transport");
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    assert_eq!(
        f.transport.write_next_chunk::<()>(|chunk| {
            assert_eq!(chunk.input_reply().unwrap().request(), &request);
            Err(TransportError::AuthorityRevoked)
        }),
        Err(TransportError::AuthorityRevoked)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert!(ended.iter().any(|event| matches!(
        event,
        TransportEvent::Fault(TransportError::AuthorityRevoked)
    )));
    assert_no_answer(&f, &ended);
    assert_eq!(
        f.transport.queue_control(&reply),
        Err(TransportError::Fenced)
    );
}

#[test]
fn supervisor_scope_cannot_queue_a_worker_input_answer() {
    let mut f = worker(
        "worker_input_transport",
        RunnerScope::Supervisor { generation: 1 },
    );
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    release_turn_receipt(&mut f);
    assert_eq!(
        f.transport.queue_control(&reply),
        Err(TransportError::BindingMismatch)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert_no_answer(&f, &ended);
}

#[test]
fn previously_claimed_answer_cannot_gain_another_transport_claim() {
    let mut f = writer("worker_input_transport");
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    let NativeProtocol::Codex(protocol) = f.transport.protocol_mut().unwrap() else {
        panic!()
    };
    drop(protocol.claim_input_reply(&reply).unwrap());
    release_turn_receipt(&mut f);
    assert_eq!(
        f.transport.queue_control(&reply),
        Err(TransportError::ProviderProtocol)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert_no_answer(&f, &ended);
}

#[test]
fn stop_after_complete_write_retains_matching_late_input_receipt_without_resend() {
    let mut f = writer("worker_input_transport_late_stop");
    let request = awaiting_input(&mut f);
    let reply = prepare(&mut f, &request);
    release_turn_receipt(&mut f);
    f.transport.queue_control(&reply).unwrap();
    assert!(matches!(
        f.transport.write_next_chunk(|_| Ok(())).unwrap(),
        WriteOutcome::ControlSent { offset: 0, .. }
    ));
    let resolved = poll_only_until(&mut f, |event| {
        matches!(event,
        TransportEvent::Session { event: SessionEvent::InputRequestResolved { request_id, request_digest, binding }, .. }
            if request_id == request.request_id() && request_digest == request.request_digest() && binding == request.binding())
    });
    assert!(!resolved.iter().any(|event| matches!(
        event,
        TransportEvent::FrameWritten(_) | TransportEvent::Fault(_)
    )));
    f.transport.cancel().unwrap();
    assert_eq!(
        f.transport
            .write_next_chunk::<()>(|_| panic!("late receipt caused a resend")),
        Err(TransportError::Fenced)
    );
    let ended = poll_only_until(&mut f, |event| matches!(event, TransportEvent::Terminal(_)));
    assert!(!ended
        .iter()
        .any(|event| matches!(event, TransportEvent::Fault(_))));
    assert_receipt(&ended, &request, &reply, &f.profile);
    assert_eq!(
        fs::read(f.profile.cwd().join("worker-input-replies.jsonl")).unwrap(),
        reply.bytes()
    );
    assert_original_turn_once(&f);
}
