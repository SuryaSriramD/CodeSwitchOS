// Uses the original local Claude protocol fixture and real gated pipe writer.
use super::*;

#[test]
fn claude_stop_after_reply_retrieval_sends_only_original_interrupt() {
    let fixture = Fixture::new("stop");
    let stop = AtomicBool::new(false);
    let queued = RefCell::new(Vec::new());
    let mut retrieved = 0;
    let mut written = 0;
    let outcome = run_claude(
        &fixture.tools,
        &fixture.root,
        "Original approval Stop race",
        None,
        &stop,
        |effect| {
            match effect {
                Effect::Request(request) => queued.borrow_mut().push((
                    request.id,
                    RequestReply::Approval {
                        decision: ApprovalDecision::ApproveOnce,
                    },
                )),
                Effect::RequestWritten(_) => written += 1,
                _ => {}
            }
            Ok(())
        },
        || {
            let replies = std::mem::take(&mut *queued.borrow_mut());
            if !replies.is_empty() {
                assert!(!stop.load(Ordering::Acquire));
                retrieved += 1;
                stop.store(true, Ordering::Release);
            }
            Ok(replies)
        },
        |_, _| panic!("Stop race does not authorize a project tool"),
    )
    .unwrap();
    assert_eq!(retrieved, 1);
    assert_eq!(written, 0);
    assert!(!fixture.root.join("approved.txt").exists());
    // The actual child requires the next complete frame to be the original
    // interrupt, acknowledges that exact control ID, then exits successfully.
    // Any positive reply at this boundary fails that protocol assertion.
    assert!(outcome.stopped && outcome.settled, "{:?}", outcome.error);
    assert!(!outcome.completed);
}

#[test]
fn claude_stop_during_raw_mcp_observation_does_not_dispatch_project_tool() {
    let fixture = Fixture::new("mcp");
    let stop = AtomicBool::new(false);
    let mut observed_call = 0;
    let mut dispatched = 0;
    let outcome = run_claude(
        &fixture.tools,
        &fixture.root,
        "Original project tool Stop race",
        None,
        &stop,
        |effect| {
            if matches!(&effect, Effect::ProtocolObservation { source_event_id, value }
                if value["type"] == "control_request"
                    && value["request"]["subtype"] == "mcp_message"
                    && value["request"]["message"]["method"] == "tools/call"
                    && source_event_id.as_deref() == value["request_id"].as_str())
            {
                observed_call += 1;
                stop.store(true, Ordering::Release);
            }
            Ok(())
        },
        || Ok(vec![]),
        |_, _| {
            dispatched += 1;
            Ok(json!({"accepted":true}))
        },
    )
    .unwrap();
    assert_eq!(observed_call, 1);
    assert_eq!(dispatched, 0);
    assert!(outcome.stopped && outcome.submitted);
    // The original fixture expects an MCP response; an interrupt cannot be
    // substituted for that positive response or used as settlement evidence.
    assert!(!outcome.settled && !outcome.completed);
    assert_eq!(
        outcome.error.as_deref(),
        Some("Claude did not acknowledge the original interruption. Its outcome requires review.")
    );
}

#[test]
fn claude_raw_mcp_retention_failure_prevents_project_dispatch() {
    let fixture = Fixture::new("mcp");
    let stop = AtomicBool::new(false);
    let mut observed_call = 0;
    let mut dispatched = 0;
    let outcome = run_claude(
        &fixture.tools,
        &fixture.root,
        "Original project request retention failure",
        None,
        &stop,
        |effect| {
            if let Effect::ProtocolObservation {
                source_event_id,
                value,
            } = effect
            {
                if value["type"] == "control_request"
                    && value["request"]["subtype"] == "mcp_message"
                    && value["request"]["message"]["method"] == "tools/call"
                {
                    assert_eq!(source_event_id.as_deref(), value["request_id"].as_str());
                    observed_call += 1;
                    return Err("Original MCP evidence could not be retained".into());
                }
            }
            Ok(())
        },
        || Ok(vec![]),
        |_, _| {
            dispatched += 1;
            Ok(json!({"accepted":true}))
        },
    )
    .unwrap();
    assert_eq!(observed_call, 1);
    assert_eq!(dispatched, 0);
    assert!(outcome.submitted);
    assert!(!outcome.stopped && !outcome.settled && !outcome.completed);
    assert_eq!(
        outcome.error.as_deref(),
        Some("Original MCP evidence could not be retained")
    );
}
