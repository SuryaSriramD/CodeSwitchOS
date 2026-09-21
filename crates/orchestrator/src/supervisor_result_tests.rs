use super::*;
use crate::native_transport::FrameWritten;
use crate::supervisor_instructions::tests::Fixture;
use codeswitch_providers::{
    protocol::{NormalizedEvent, TurnStatus},
    session::CodexSession,
    ChargeExposure,
};
use serde_json::json;
fn purpose() -> SupervisorPurpose {
    SupervisorPurpose::Planning {
        expected_objective_revision: 1,
        expected_draft_revision: 0,
    }
}
fn output() -> String {
    json!({"type":"planning","version":1,"workers":[{"provider":"codex","title":"A","scope":["src"],"deliverables":["A"],"acceptanceChecks":["check"],"dependsOn":[]},{"provider":"codex","title":"B","scope":["tests"],"deliverables":["B"],"acceptanceChecks":["check"],"dependsOn":[0]}]}).to_string()
}
fn reducer() -> (Fixture, ResultReducer, OutboundFrame) {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 4);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let frame = f.frame(&prepared, &request);
    let reducer = ResultReducer::new(&frame, "session").unwrap();
    (f, reducer, frame)
}
fn included(frame: &OutboundFrame) -> TransportEvent {
    TransportEvent::FrameWritten(FrameWritten {
        frame_id: Uuid::new_v4(),
        operation: OutboundOperation::StartTurn,
        binding: frame.binding().cloned(),
        wire_digest: frame.digest(),
        input_digest: frame.input_digest().map(str::to_owned),
        profile_digest: frame.profile_digest().map(str::to_owned),
        approval_reply: None,
        input_reply: None,
        worker_read_reply: None,
        byte_count: frame.bytes().len(),
        first_control_sequence: 4,
        last_control_sequence: 5,
        last_result_sequence: 7,
    })
}
fn accept(frame: &OutboundFrame) -> TransportEvent {
    TransportEvent::Session {
        source_sequence: 8,
        event: SessionEvent::ProviderAccepted {
            binding: frame.binding().unwrap().clone(),
            native_turn_id: "turn".into(),
            input_digest: frame.input_digest().unwrap().into(),
        },
    }
}
fn observed(frame: &OutboundFrame, body: EventBody) -> TransportEvent {
    TransportEvent::Session {
        source_sequence: 9,
        event: SessionEvent::Observed {
            binding: frame.binding().unwrap().clone(),
            event: NormalizedEvent {
                provider: codeswitch_providers::ProviderKind::Codex,
                native_session_id: Some("session".into()),
                native_turn_id: Some("turn".into()),
                native_item_id: Some("item".into()),
                native_event_id: None,
                parent_tool_use_id: None,
                coverage: "Synthetic transcript; not qualification".into(),
                body,
            },
        },
    }
}
fn accepted(reducer: &mut ResultReducer, frame: &OutboundFrame) {
    reducer.observe(&included(frame)).unwrap();
    reducer.observe(&accept(frame)).unwrap();
}

fn typed_read(frame: &OutboundFrame, turn: &str) -> TransportEvent {
    use codeswitch_providers::session::{SessionAccess, SessionProfile, TurnIntent};
    let p = SessionProfile::new(
        codeswitch_providers::ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
    .with_codex_supervisor_reads_v1()
    .unwrap();
    let mut s = CodexSession::new(p.clone()).unwrap();
    s.initialize("fixture").unwrap();
    let rx = |s: &mut CodexSession, v: serde_json::Value| {
        s.receive(&serde_json::to_vec(&v).unwrap()).unwrap()
    };
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}}));
    s.initialized_notification().unwrap();
    s.open_session(None).unwrap();
    rx(
        &mut s,
        json!({"id":1,"result":{"thread":{"id":"session"},"cwd":"/tmp/managed","model":"fixture","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}),
    );
    s.start_turn(
        TurnIntent::new(
            frame.binding().unwrap().clone(),
            &p,
            "synthetic".into(),
            Uuid::new_v4().to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":turn,"status":"inProgress"}}}),
    );
    let mut events = rx(
        &mut s,
        json!({"method":"item/started","params":{"threadId":"session","turnId":turn,"item":{"type":"dynamicToolCall","id":"read","tool":"codeswitch_team_snapshot","arguments":{},"status":"inProgress"}}}),
    );
    TransportEvent::Session {
        source_sequence: 9,
        event: events.remove(0),
    }
}

#[test]
fn accounted_read_facts_do_not_supply_input_acceptance_output_or_completion() {
    let (_f, mut r, frame) = reducer();
    accepted(&mut r, &frame);
    let fact = typed_read(&frame, "turn");
    r.observe_accounted_read(&fact).unwrap();
    assert!(r.included);
    assert_eq!(r.accepted.as_deref(), Some("turn"));
    assert!(r.output(&purpose()).unwrap().is_none());
    r.observe(&observed(
        &frame,
        EventBody::MessageCompleted { text: output() },
    ))
    .unwrap();
    assert!(r.output(&purpose()).unwrap().is_none());
    r.observe(&observed(
        &frame,
        EventBody::TurnCompleted {
            status: TurnStatus::Completed,
            input_tokens: None,
            output_tokens: None,
        },
    ))
    .unwrap();
    assert!(r.output(&purpose()).unwrap().is_some());
}
#[test]
fn reads_before_acceptance_or_from_foreign_turn_fail_stickily() {
    for before_acceptance in [true, false] {
        let (_f, mut r, frame) = reducer();
        if !before_acceptance {
            accepted(&mut r, &frame);
        }
        let fact = typed_read(&frame, if before_acceptance { "turn" } else { "other" });
        assert!(r.observe_accounted_read(&fact).is_err());
        assert!(r.output(&purpose()).is_err());
    }
}
#[test]
fn generic_result_path_still_rejects_reads_and_read_events_share_total_budget() {
    let (_f, mut r, frame) = reducer();
    accepted(&mut r, &frame);
    assert!(r.observe(&typed_read(&frame, "turn")).is_err());
    let (_f, mut r, frame) = reducer();
    accepted(&mut r, &frame);
    let fact = typed_read(&frame, "turn");
    for _ in 0..510 {
        r.observe_accounted_read(&fact).unwrap();
    }
    assert!(r.observe_accounted_read(&fact).is_err());
    assert!(r.output(&purpose()).is_err());
    // Repeated facts are budget-only reducer coverage; the actual ReadRouter
    // rejects their duplicate identity on the first repetition.
}
#[test]
fn actual_typed_frame_requires_write_acceptance_message_and_success() {
    let (_f, mut r, frame) = reducer();
    accepted(&mut r, &frame);
    assert!(r.output(&purpose()).unwrap().is_none());
    r.observe(&observed(
        &frame,
        EventBody::MessageCompleted { text: output() },
    ))
    .unwrap();
    assert!(r.output(&purpose()).unwrap().is_none());
    r.observe(&observed(
        &frame,
        EventBody::TurnCompleted {
            status: TurnStatus::Completed,
            input_tokens: None,
            output_tokens: None,
        },
    ))
    .unwrap();
    assert!(matches!(
        r.output(&purpose()).unwrap(),
        Some((SupervisorOutput::Planning { .. }, _))
    ));
}
#[test]
fn provider_acceptance_without_full_written_input_is_rejected_stickily() {
    let (_f, mut r, frame) = reducer();
    assert!(r.observe(&accept(&frame)).is_err());
    assert!(r.observe(&included(&frame)).is_err());
    assert!(r.output(&purpose()).is_err());
}
#[test]
fn multiple_result_documents_and_failed_completion_are_rejected() {
    for failed in [false, true] {
        let (_f, mut r, frame) = reducer();
        accepted(&mut r, &frame);
        r.observe(&observed(
            &frame,
            EventBody::MessageCompleted { text: output() },
        ))
        .unwrap();
        let bad = if failed {
            EventBody::TurnCompleted {
                status: TurnStatus::Failed,
                input_tokens: None,
                output_tokens: None,
            }
        } else {
            EventBody::MessageCompleted { text: output() }
        };
        assert!(r.observe(&observed(&frame, bad)).is_err());
        assert!(r.output(&purpose()).is_err());
    }
}
#[test]
fn tools_wrong_native_turn_and_unknown_requests_cannot_produce_proposals() {
    for case in 0..3 {
        let (_f, mut r, frame) = reducer();
        accepted(&mut r, &frame);
        let mut event = observed(&frame, EventBody::MessageCompleted { text: output() });
        match case {
            0 => {
                event = observed(
                    &frame,
                    EventBody::ToolObserved {
                        tool: "command".into(),
                        phase: codeswitch_providers::protocol::ItemPhase::Completed,
                        status: None,
                    },
                )
            }
            1 => {
                if let TransportEvent::Session {
                    event: SessionEvent::Observed { event, .. },
                    ..
                } = &mut event
                {
                    event.native_turn_id = Some("other".into())
                }
            }
            _ => {
                event = TransportEvent::Session {
                    source_sequence: 9,
                    event: SessionEvent::Unsupported {
                        event_type: "readTool".into(),
                        request_id: None,
                    },
                }
            }
        };
        assert!(r.observe(&event).is_err());
    }
}
#[test]
fn result_shape_rejects_authority_duplicate_fields_depth_and_oversize() {
    assert!(parse_output(&output(), &purpose()).is_ok());
    let mut v: serde_json::Value = serde_json::from_str(&output()).unwrap();
    v["actor"] = json!("User");
    assert!(parse_output(&v.to_string(), &purpose()).is_err());
    assert!(parse_output(
        &output().replace("\"version\":1", "\"version\":1,\"version\":1"),
        &purpose()
    )
    .is_err());
    assert!(parse_output(&"x".repeat(MAX_RESULT + 1), &purpose()).is_err());
    assert!(parse_output(&"[".repeat(130), &purpose()).is_err());
}
#[test]
fn review_guidance_has_no_receipt_actor_or_new_target_authority() {
    let p = SupervisorPurpose::Review {
        trigger_id: "trigger".into(),
        expected_decision_revision: 1,
    };
    assert!(parse_output(
        r#"{"type":"review","version":1,"note":"No changes","instructions":[]}"#,
        &p
    )
    .is_ok());
    for instructions in [
        json!([{"targetSlot":2,"guidance":"new worker"}]),
        json!([{"targetSlot":0,"guidance":"first"},{"targetSlot":0,"guidance":"second"}]),
        json!([{"targetSlot":0,"guidance":"first","actor":"User"}]),
    ] {
        assert!(parse_output(
            &json!({"type":"review","version":1,"note":"note","instructions":instructions})
                .to_string(),
            &p
        )
        .is_err());
    }
}
fn parser_reducer() -> (Fixture, CodexSession, ResultReducer) {
    use codeswitch_providers::session::TurnIntent;
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 4);
    let prepared = f.supervisor();
    let request = f.request(&prepared);
    let turn = f.admission().prepare_turn(&f.session, &request).unwrap();
    let mut protocol = CodexSession::new(prepared.protocol_profile.clone()).unwrap();
    let initialize = protocol.initialize("test").unwrap();
    let wire: serde_json::Value = serde_json::from_slice(initialize.bytes()).unwrap();
    protocol
        .receive(
            &serde_json::to_vec(&json!({"id":wire["id"],"result":{"userAgent":"synthetic codex"}}))
                .unwrap(),
        )
        .unwrap();
    protocol.initialized_notification().unwrap();
    let open = protocol.open_session(None).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(open.bytes()).unwrap();
    protocol.receive(&serde_json::to_vec(&json!({"id":wire["id"],"result":{"thread":{"id":"11111111-1111-4111-8111-111111111111"},"cwd":wire["params"]["cwd"],"model":wire["params"]["model"],"modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}})).unwrap()).unwrap();
    let frame = protocol
        .start_turn(
            TurnIntent::new(
                turn.binding,
                &prepared.protocol_profile,
                turn.input,
                Uuid::new_v4().to_string(),
            )
            .unwrap(),
        )
        .unwrap();
    let mut reducer = ResultReducer::new(&frame, "11111111-1111-4111-8111-111111111111").unwrap();
    reducer.observe(&included(&frame)).unwrap();
    let wire: serde_json::Value = serde_json::from_slice(frame.bytes()).unwrap();
    for event in protocol.receive(&serde_json::to_vec(&json!({"id":wire["id"],"result":{"turn":{"id":"turn","status":"inProgress","items":[]}}})).unwrap()).unwrap() {
        reducer.observe(&TransportEvent::Session { source_sequence: 10, event }).unwrap();
    }
    (f, protocol, reducer)
}
fn started_message() -> serde_json::Value {
    json!({"method":"item/started","params":{"threadId":"11111111-1111-4111-8111-111111111111","turnId":"turn","item":{"id":"item","type":"agentMessage","text":""}}})
}
#[test]
fn pinned_codex_parser_events_feed_the_actual_result_reducer_without_native_calls() {
    let (f, mut protocol, mut reducer) = parser_reducer();
    let frames = [
        started_message(),
        json!({"method":"item/completed","params":{"threadId":"11111111-1111-4111-8111-111111111111","turnId":"turn","item":{"id":"item","type":"agentMessage","text":output()}}}),
        json!({"method":"turn/completed","params":{"threadId":"11111111-1111-4111-8111-111111111111","turn":{"id":"turn","status":"completed","items":[]}}}),
    ];
    for (index, frame) in frames.iter().enumerate() {
        for event in protocol
            .receive(&serde_json::to_vec(frame).unwrap())
            .unwrap()
        {
            reducer
                .observe(&TransportEvent::Session {
                    source_sequence: index as u64 + 11,
                    event,
                })
                .unwrap();
        }
    }
    assert!(matches!(
        reducer.output(&purpose()).unwrap(),
        Some((SupervisorOutput::Planning { .. }, _))
    ));
    assert!(f.admission().snapshot().unwrap().attempts.is_empty());
}
#[test]
fn real_session_rejects_spoofed_message_start_method_at_reducer_boundary() {
    let (_f, mut protocol, mut reducer) = parser_reducer();
    let spoof = json!({"method":"item/started/agentMessage","params":{"threadId":"11111111-1111-4111-8111-111111111111","turnId":"turn","itemId":"item"}});
    let events = protocol
        .receive(&serde_json::to_vec(&spoof).unwrap())
        .unwrap();
    assert_eq!(events.len(), 1);
    assert!(
        matches!(&events[0], SessionEvent::Observed { event, .. } if matches!(&event.body, EventBody::Unsupported { event_type } if event_type == "item/started/agentMessage"))
    );
    assert!(reducer
        .observe(&TransportEvent::Session {
            source_sequence: 11,
            event: events.into_iter().next().unwrap()
        })
        .is_err());
    assert!(reducer.output(&purpose()).is_err());
}
#[test]
fn real_session_message_start_requires_correlation_and_never_completes_output() {
    for changed in ["thread", "turn", "item"] {
        let (_f, mut protocol, _reducer) = parser_reducer();
        let mut frame = started_message();
        match changed {
            "thread" => frame["params"]["threadId"] = json!("foreign"),
            "turn" => frame["params"]["turnId"] = json!("foreign"),
            _ => {
                frame["params"]["item"]
                    .as_object_mut()
                    .unwrap()
                    .remove("id");
            }
        }
        assert!(protocol
            .receive(&serde_json::to_vec(&frame).unwrap())
            .is_err());
    }
    let (_f, mut protocol, mut reducer) = parser_reducer();
    for event in protocol
        .receive(&serde_json::to_vec(&started_message()).unwrap())
        .unwrap()
    {
        assert!(
            matches!(&event, SessionEvent::Observed { event, .. } if matches!(event.body, EventBody::MessageStarted))
        );
        reducer
            .observe(&TransportEvent::Session {
                source_sequence: 11,
                event,
            })
            .unwrap();
    }
    assert!(reducer.output(&purpose()).unwrap().is_none());
    let premature = json!({"method":"turn/completed","params":{"threadId":"11111111-1111-4111-8111-111111111111","turn":{"id":"turn","status":"completed","items":[]}}});
    let events = protocol
        .receive(&serde_json::to_vec(&premature).unwrap())
        .unwrap();
    assert!(reducer
        .observe(&TransportEvent::Session {
            source_sequence: 12,
            event: events.into_iter().next().unwrap()
        })
        .is_err());
    assert!(reducer.output(&purpose()).is_err());
}
