//! Actual pipe/child fixtures only. Synthetic transport write guards do not
//! create native reviewer qualification, shared admission or dispatch authority.
use super::*;
pub(super) fn helper_source(original: &str) -> String {
    let mut source = original.replace(
        "\"approvalPolicy\": \"untrusted\", \"approvalsReviewer\": \"user\",",
        "\"approvalPolicy\": params[\"approvalPolicy\"], \"approvalsReviewer\": \"user\",",
    );
    let anchor = "            if scenario == \"accepted_hang\":";
    assert_eq!(source.matches(anchor).count(), 1);
    let body = r#"            if scenario.startswith("learning_reviewer"):
                proposal = json.dumps({"version": 1, "proposal": None, "omission": "No supported proposal"})
                item = {"id": "review-item", "type": "agentMessage", "text": proposal}
                values = [
                    {"method": "item/started", "params": {"threadId": session, "turnId": "native-turn", "item": item}},
                    {"method": "item/completed", "params": {"threadId": session, "turnId": "native-turn", "item": item}},
                    {"method": "turn/completed", "params": {"threadId": session, "turn": {"id": "native-turn", "status": "completed"}}},
                ]
                data = b"".join((json.dumps(v) + "\n").encode() for v in values)
                if scenario.endswith("partial"):
                    data += b'{"method":"unfinished'
                elif scenario.endswith("tool"):
                    data += (json.dumps({"id": "late-tool", "method": "item/tool/call", "params": {"threadId": session, "turnId": "native-turn", "callId": "late", "tool": "shell", "arguments": {}}}) + "\n").encode()
                os.write(1, data)
                while True:
                    time.sleep(0.01)
"#;
    source = source.replacen(anchor, &format!("{body}{anchor}"), 1);
    source
}
fn fixture(scenario: &str) -> Fixture {
    let scope = RunnerScope::LearningReview {
        project_id: Uuid::new_v4(),
        job_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
    };
    let (runner, profile, directory) =
        runner_fixture_with_scope(scenario, scope, LEARNING_REVIEW_PROTOCOL_VERSION);
    assert!(
        runner.binding().run_id.is_nil()
            && runner.binding().action_id.is_nil()
            && runner.binding().dispatch_id.is_nil()
    );
    let transport =
        NativeTransport::attach(runner, CodexSession::new(profile.clone()).unwrap().into())
            .unwrap();
    Fixture {
        transport,
        profile,
        _directory: directory,
    }
}
fn turn(f: &mut Fixture) {
    let runner = f.transport.binding();
    let RunnerScope::LearningReview {
        job_id, attempt_id, ..
    } = runner.scope
    else {
        panic!()
    };
    let intent = TurnIntent::new(
        TurnBinding {
            core_instance: runner.core_instance.to_string(),
            core_generation: runner.core_generation,
            run_id: Uuid::nil().to_string(),
            action_id: job_id.to_string(),
            dispatch_id: attempt_id.to_string(),
            authority_digest: runner.authority_digest.clone(),
        },
        &f.profile,
        "Synthetic redacted evidence".into(),
        attempt_id.to_string(),
    )
    .unwrap();
    let frame = f.transport.prepare_turn(intent).unwrap();
    f.transport.queue_turn(&frame).unwrap();
}
#[test]
fn restricted_transport_retains_actual_terminal_after_typed_result_without_writer_scope() {
    let mut f = fixture("learning_reviewer_complete");
    ready(&mut f);
    turn(&mut f);
    let (mut written, mut complete) = (false, false);
    until(&mut f.transport, |event| {
        written |= matches!(event, TransportEvent::FrameWritten(r) if r.operation == OutboundOperation::StartTurn);
        complete |= matches!(event, TransportEvent::Session { event: SessionEvent::Observed { event, .. }, .. } if matches!(event.body, EventBody::TurnCompleted { .. }));
        written && complete
    });
    f.transport.finish_reviewer_output().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let events = f.transport.poll();
        for event in events {
            assert!(
                !matches!(event, TransportEvent::Fault(_)),
                "unexpected {event:?}"
            );
            if let TransportEvent::Terminal(observed) = event {
                assert_eq!(observed.binding.as_ref(), Some(f.transport.binding()));
                assert!(observed.stream.as_ref().unwrap().complete);
                assert!(!observed.descendant_quiescence_verified);
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original terminal was not observed"
        );
    }
}
#[test]
fn restricted_completion_stop_does_not_discard_partial_or_tool_tail() {
    for scenario in ["learning_reviewer_partial", "learning_reviewer_tool"] {
        let mut f = fixture(scenario);
        ready(&mut f);
        turn(&mut f);
        let original = f.transport.binding().clone();
        let mut complete = false;
        let mut written = false;
        let mut bad_tail = false;
        let mut terminal = false;
        let deadline = Instant::now() + Duration::from_secs(5);
        while !complete || (!written && !bad_tail) {
            // The provider completion may arrive before the original input
            // acknowledgment. Completion Stop requires both unless a late
            // protocol fault has already fenced that same original.
            let events = if bad_tail {
                f.transport.poll()
            } else {
                tick(&mut f.transport)
            };
            for event in events {
                written |= matches!(&event, TransportEvent::FrameWritten(receipt) if receipt.operation == OutboundOperation::StartTurn);
                complete |= matches!(&event, TransportEvent::Session { event: SessionEvent::Observed { event, .. }, .. } if matches!(event.body, EventBody::TurnCompleted { .. }));
                bad_tail |= matches!(
                    &event,
                    TransportEvent::Session {
                        event: SessionEvent::Unsupported { .. },
                        ..
                    } | TransportEvent::Fault(_)
                );
                if let TransportEvent::Terminal(observed) = event {
                    assert_eq!(observed.binding.as_ref(), Some(&original));
                    terminal = true;
                }
            }
            assert!(Instant::now() < deadline);
        }
        if bad_tail {
            // A co-batched late tool may already have fenced the live protocol.
            // Do not demand another positive transition from that known failure.
            let _ = f.transport.cancel();
        } else {
            assert!(written, "original StartTurn acknowledgment is required");
            f.transport.finish_reviewer_output().unwrap();
        }
        while !bad_tail || !terminal {
            for event in f.transport.poll() {
                bad_tail |= matches!(
                    &event,
                    TransportEvent::Session {
                        event: SessionEvent::Unsupported { .. },
                        ..
                    } | TransportEvent::Fault(_)
                );
                if let TransportEvent::Terminal(observed) = event {
                    assert_eq!(observed.binding.as_ref(), Some(&original));
                    terminal = true;
                }
            }
            assert!(
                Instant::now() < deadline,
                "original tail or native terminal was not observed"
            );
        }
        assert_eq!(f.transport.binding(), &original);
    }
}
