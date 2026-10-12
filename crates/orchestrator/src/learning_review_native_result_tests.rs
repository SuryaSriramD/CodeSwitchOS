//! Pure protocol fixtures. They create no qualification, live claim or process.
use super::*;
use crate::native_transport::FrameWritten;
use codeswitch_providers::{
    protocol::NormalizedEvent,
    session::{CodexSession, SessionAccess, SessionProfile, TurnIntent},
};
use serde_json::json;
fn fixture() -> (ReviewerOutput, OutboundFrame) {
    let profile = SessionProfile::new(
        codeswitch_providers::ProviderKind::Codex,
        "0.153.4".into(),
        "a".repeat(64),
        "/tmp/reviewer-fixture".into(),
        "fixture".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
    .with_codex_learning_review_v1()
    .unwrap();
    let mut session = CodexSession::new(profile.clone()).unwrap();
    session.initialize("fixture").unwrap();
    session
        .receive(br#"{"id":0,"result":{"userAgent":"fixture"}}"#)
        .unwrap();
    session.initialized_notification().unwrap();
    session.open_session(None).unwrap();
    session.receive(br#"{"id":1,"result":{"thread":{"id":"session"},"cwd":"/tmp/reviewer-fixture","model":"fixture","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"never","approvalsReviewer":"user"}}"#).unwrap();
    let frame = session
        .start_turn(
            TurnIntent::new(
                TurnBinding {
                    core_instance: Uuid::new_v4().to_string(),
                    core_generation: 1,
                    run_id: Uuid::nil().to_string(),
                    action_id: Uuid::new_v4().to_string(),
                    dispatch_id: Uuid::new_v4().to_string(),
                    authority_digest: "b".repeat(64),
                },
                &profile,
                "Redacted immutable input".into(),
                Uuid::new_v4().to_string(),
            )
            .unwrap(),
        )
        .unwrap();
    (ReviewerOutput::new(&frame, "session").unwrap(), frame)
}
fn written(frame: &OutboundFrame) -> TransportEvent {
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
        last_control_sequence: 4,
        last_result_sequence: 7,
    })
}
fn accepted(frame: &OutboundFrame) -> TransportEvent {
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
                coverage: "Synthetic reducer fixture; no runtime qualification".into(),
                body,
            },
        },
    }
}
fn start(output: &mut ReviewerOutput, frame: &OutboundFrame) {
    output.observe(&written(frame)).unwrap();
    output.observe(&accepted(frame)).unwrap();
    output
        .observe(&observed(frame, EventBody::MessageStarted))
        .unwrap();
}
fn complete(output: &mut ReviewerOutput, frame: &OutboundFrame) {
    let text = json!({"version":1,"proposal":null,"omission":"No supported proposal"}).to_string();
    output
        .observe(&observed(frame, EventBody::MessageCompleted { text }))
        .unwrap();
    output
        .observe(&observed(
            frame,
            EventBody::TurnCompleted {
                status: TurnStatus::Completed,
                input_tokens: None,
                output_tokens: None,
            },
        ))
        .unwrap();
}
#[test]
fn exact_written_input_and_native_turn_are_required_before_typed_result() {
    let (mut output, frame) = fixture();
    assert!(output.observe(&accepted(&frame)).is_err());
    assert!(output.complete().is_err());
    let (mut output, frame) = fixture();
    start(&mut output, &frame);
    complete(&mut output, &frame);
    assert_eq!(
        output.complete().unwrap().unwrap().omission.as_deref(),
        Some("No supported proposal")
    );
    assert!(output
        .observe(&observed(&frame, EventBody::MessageStarted))
        .is_err());
    assert!(output.complete().is_err());
}
#[test]
fn foreign_item_or_session_and_oversized_or_incomplete_output_remain_unknown() {
    for foreign_session in [false, true] {
        let (mut output, frame) = fixture();
        start(&mut output, &frame);
        let mut event = observed(
            &frame,
            EventBody::MessageCompleted {
                text: json!({"version":1,"proposal":null,"omission":"No proposal"}).to_string(),
            },
        );
        if let TransportEvent::Session {
            event: SessionEvent::Observed { event, .. },
            ..
        } = &mut event
        {
            if foreign_session {
                event.native_session_id = Some("other-session".into());
            } else {
                event.native_item_id = Some("other-item".into());
            }
        }
        assert!(output.observe(&event).is_err());
        assert!(output.complete().is_err());
    }
    let (mut output, frame) = fixture();
    start(&mut output, &frame);
    assert!(output.complete().unwrap().is_none());
    assert!(output
        .observe(&observed(
            &frame,
            EventBody::TextDelta {
                text: "x".repeat(24 * 1024 + 1)
            }
        ))
        .is_err());
}
#[test]
fn requested_external_action_and_fault_after_complete_never_preserve_success() {
    let (mut output, frame) = fixture();
    start(&mut output, &frame);
    complete(&mut output, &frame);
    assert!(output
        .observe(&TransportEvent::Fault(
            crate::native_transport::TransportError::ProviderProtocol
        ))
        .is_err());
    assert!(output.complete().is_err());
    let (mut output, frame) = fixture();
    start(&mut output, &frame);
    let event = TransportEvent::Session {
        source_sequence: 10,
        event: SessionEvent::Unsupported {
            event_type: "item/tool/call".into(),
            request_id: Some(codeswitch_providers::protocol::RequestId::Number(12)),
        },
    };
    assert!(output.observe(&event).is_err());
    assert!(output.complete().is_err());
}
