//! Synthetic protocol plus real encrypted core fixtures. These exercise the
//! actual read owner/router, never a qualified native launch or model call.
use super::*;
use crate::{native_transport::FrameWritten, supervisor_instructions::tests::Fixture};
use codeswitch_providers::{session::*, ChargeExposure, ProviderKind};
use codeswitch_storage::{CommitBoundary, NewEvent, Store};
use uuid::Uuid;

fn protocol(binding: TurnBinding, profile: SessionProfile) -> CodexSession {
    let mut s = CodexSession::new(profile.clone()).unwrap();
    s.initialize("synthetic").unwrap();
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}}));
    s.initialized_notification().unwrap();
    s.open_session(None).unwrap();
    rx(
        &mut s,
        json!({"id":1,"result":{"thread":{"id":"session"},"cwd":profile.cwd(),"model":serde_json::to_value(&profile).unwrap()["model"],"modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}),
    );
    s.start_turn(
        TurnIntent::new(
            binding,
            &profile,
            "synthetic read context".into(),
            Uuid::new_v4().to_string(),
        )
        .unwrap(),
    )
    .unwrap();
    rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":"turn","status":"inProgress"}}}),
    );
    s
}
fn rx(s: &mut CodexSession, v: Value) -> Vec<SessionEvent> {
    s.receive(&serde_json::to_vec(&v).unwrap()).unwrap()
}
fn event(e: SessionEvent) -> TransportEvent {
    TransportEvent::Session {
        source_sequence: 7,
        event: e,
    }
}
fn begin(
    s: &mut CodexSession,
    r: &mut ReadRouter,
    call: &str,
    tool: &str,
    args: Value,
) -> SupervisorReadRequest {
    for e in rx(
        s,
        json!({"method":"item/started","params":{"threadId":"session","turnId":"turn","item":{"type":"dynamicToolCall","id":call,"tool":tool,"arguments":args,"status":"inProgress"}}}),
    ) {
        r.observe(&event(e)).unwrap();
    }
    let events = rx(
        s,
        json!({"id":format!("rpc-{call}"),"method":"item/tool/call","params":{"threadId":"session","turnId":"turn","callId":call,"tool":tool,"arguments":args}}),
    );
    let SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(request)) = &events[0] else {
        panic!()
    };
    let request = request.clone();
    for e in events {
        r.observe(&event(e)).unwrap();
    }
    request
}
fn synthetic() -> (CodexSession, ReadRouter, SupervisorReadRequest) {
    let p = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
    .with_codex_supervisor_reads_v1()
    .unwrap();
    let b = TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: "run".into(),
        action_id: "action".into(),
        dispatch_id: "dispatch".into(),
        authority_digest: "a".repeat(64),
    };
    let mut s = protocol(b, p);
    let mut r = ReadRouter::default();
    let request = begin(
        &mut s,
        &mut r,
        "call",
        "codeswitch_team_snapshot",
        json!({}),
    );
    (s, r, request)
}
fn response() -> String {
    json!({"tool":"team.snapshot","result":{"observation":{"readOnly":true,"executionAvailable":false,"actionId":"synthetic"},"roster":[]}}).to_string()
}
fn written(frame: &OutboundFrame) -> TransportEvent {
    TransportEvent::FrameWritten(FrameWritten {
        frame_id: Uuid::new_v4(),
        operation: frame.operation(),
        binding: frame.binding().cloned(),
        wire_digest: frame.digest(),
        input_digest: None,
        profile_digest: frame.profile_digest().map(str::to_owned),
        approval_reply: None,
        input_reply: None,
        worker_read_reply: None,
        byte_count: frame.bytes().len(),
        first_control_sequence: 8,
        last_control_sequence: 8,
        last_result_sequence: 10,
    })
}
fn completion_value(frame: &OutboundFrame) -> Value {
    let reply: Value = serde_json::from_slice(frame.bytes()).unwrap();
    let call = frame.supervisor_read_reply().unwrap().request().call();
    let args: Value = serde_json::from_str(&call.core_request_json().unwrap()).unwrap();
    let mut args = args.as_object().unwrap().clone();
    args.remove("tool");
    let tool = match call.tool() {
        SupervisorReadTool::TeamSnapshot => "codeswitch_team_snapshot",
        SupervisorReadTool::EvidenceRead => "codeswitch_evidence_read",
    };
    json!({"method":"item/completed","params":{"threadId":"session","turnId":"turn","item":{"type":"dynamicToolCall","id":call.call_id(),"tool":tool,"arguments":args,"status":"completed","contentItems":reply["result"]["contentItems"],"success":true}}})
}
fn complete(s: &mut CodexSession, frame: &OutboundFrame) -> TransportEvent {
    event(rx(s, completion_value(frame)).remove(0))
}

#[test]
fn actual_encrypted_read_owner_routes_only_its_sealed_redacted_evidence_into_original_reply() {
    let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
    f.add_observations(&[("processStarted".into(),codeswitch_storage::redact_value(&json!({"message":"Observed fact","api_key":"sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890"})))]);
    let prepared = f.supervisor_selection(Some(&[1]));
    let admission_request = f.request(&prepared);
    let original = f.frame(&prepared, &admission_request);
    let permit = f
        .admission()
        .admit(&f.session, &admission_request, &original)
        .unwrap()
        .permit
        .unwrap();
    let owner = f
        .admission()
        .submit_supervisor_with_reads(&f.session, permit, &original, |bytes| {
            assert_eq!(bytes, original.bytes());
            Ok(())
        })
        .unwrap();
    // The private legacy fixture creates the read owner; this additional parser
    // profile grants no qualification and launches nothing.
    let p = prepared
        .protocol_profile
        .clone()
        .with_codex_supervisor_reads_v1()
        .unwrap();
    let mut s = protocol(original.binding().unwrap().clone(), p);
    let mut router = ReadRouter::default();
    let snapshot: Value =
        serde_json::from_str(&owner.read_json("{\"tool\":\"team.snapshot\"}").unwrap()).unwrap();
    let handle = &snapshot["result"]["sealedEvidence"][0];
    let request = begin(
        &mut s,
        &mut router,
        "evidence",
        "codeswitch_evidence_read",
        json!({"sequence":handle["sequence"],"updateId":handle["updateId"]}),
    );
    let before = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
    let response = owner
        .read_json(&request.call().core_request_json().unwrap())
        .unwrap();
    assert!(response.contains("Observed fact"));
    assert!(response.contains("[REDACTED]"));
    assert!(!response.contains("sk-proj-"));
    let reply = s
        .prepare_supervisor_read_reply(&request, &response)
        .unwrap();
    let expected = reply.bytes().to_vec();
    router.prepared(reply, &response).unwrap();
    assert!(router.frame_to_queue().is_none());
    let intent = router.intent().unwrap();
    assert_eq!(intent["inputWritten"], false);
    assert_eq!(intent["providerAccepted"], false);
    assert_eq!(intent["source"]["eventId"], handle["eventId"]);
    assert!(!intent.to_string().contains("Observed fact"));
    f.store
        .commit(
            "synthetic.read.journal",
            0,
            "read-intent",
            &intent,
            &[NewEvent::new(
                f.project.to_string(),
                "syntheticReadIntent",
                intent.clone(),
            )],
        )
        .unwrap();
    router.mark_persisted().unwrap();
    {
        let guard = f.store.dispatch_guard().unwrap();
        owner.revalidate_for_delivery(&guard).unwrap();
    }
    let frame = router.frame_to_queue().unwrap();
    assert_eq!(frame.bytes(), expected);
    let claim = s.claim_supervisor_read_reply(frame).unwrap();
    let input = written(frame);
    let completed = complete(&mut s, frame);
    router.mark_queued().unwrap();
    router.observe(&completed).unwrap();
    assert!(!router.settled());
    s.record_supervisor_read_reply_written(claim).unwrap();
    router.observe(&input).unwrap();
    assert!(router.settled());
    assert_eq!(
        before,
        serde_json::to_value(f.admission().snapshot().unwrap()).unwrap()
    );
    assert_eq!(
        f.store
            .load_command_projection("synthetic.read.journal", "read-intent")
            .unwrap(),
        Some(intent)
    );
}
#[test]
fn failed_intent_commit_and_lost_ack_keep_original_reply_unqueued_until_exact_receipt() {
    let (mut s, mut router, request) = synthetic();
    let text = response();
    let reply = s.prepare_supervisor_read_reply(&request, &text).unwrap();
    router.prepared(reply, &text).unwrap();
    let intent = router.intent().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("reads.db"), &[117; 32]).unwrap();
    let fail = |boundary| {
        if boundary == CommitBoundary::BeforeCommit {
            Err(codeswitch_storage::Error::IntegrityFailed)
        } else {
            Ok(())
        }
    };
    assert!(store
        .commit_with_observer("synthetic.read", 0, "intent", &intent, &[], fail)
        .is_err());
    assert!(store
        .load_command_projection("synthetic.read", "intent")
        .unwrap()
        .is_none());
    assert!(router.frame_to_queue().is_none());
    assert_eq!(router.intent(), Some(intent.clone()));
    assert!(store
        .commit_with_observer("synthetic.read", 0, "intent", &intent, &[], |boundary| {
            if boundary == CommitBoundary::Committed {
                Err(codeswitch_storage::Error::IntegrityFailed)
            } else {
                Ok(())
            }
        })
        .is_err());
    assert!(router.frame_to_queue().is_none());
    assert_eq!(
        store
            .load_command_projection("synthetic.read", "intent")
            .unwrap(),
        Some(intent)
    );
    router.mark_persisted().unwrap();
    assert!(router.frame_to_queue().is_some());
    assert!(!router.settled());
}
#[test]
fn completion_and_exact_input_receipt_are_both_required_in_either_order() {
    for completion_first in [true, false] {
        let (mut s, mut r, q) = synthetic();
        let text = response();
        let frame = s.prepare_supervisor_read_reply(&q, &text).unwrap();
        r.prepared(frame, &text).unwrap();
        r.mark_persisted().unwrap();
        let frame = r.frame_to_queue().unwrap();
        let claim = s.claim_supervisor_read_reply(frame).unwrap();
        let input = written(frame);
        let completed = complete(&mut s, frame);
        r.mark_queued().unwrap();
        let (first, second) = if completion_first {
            (completed, input)
        } else {
            (input, completed)
        };
        r.observe(&first).unwrap();
        assert!(!r.settled());
        s.record_supervisor_read_reply_written(claim).unwrap();
        r.observe(&second).unwrap();
        assert!(r.settled());
        assert!(r.frame_to_queue().is_none());
    }
}
#[test]
fn wrong_frame_receipt_or_receipt_before_queue_cannot_settle_read() {
    for bad in 0..4 {
        let (mut s, mut r, q) = synthetic();
        let text = response();
        let frame = s.prepare_supervisor_read_reply(&q, &text).unwrap();
        let mut observed = written(&frame);
        r.prepared(frame, &text).unwrap();
        r.mark_persisted().unwrap();
        if bad != 0 {
            r.mark_queued().unwrap();
        }
        let TransportEvent::FrameWritten(w) = &mut observed else {
            panic!()
        };
        match bad {
            1 => w.wire_digest = "f".repeat(64),
            2 => w.byte_count += 1,
            3 => w.profile_digest = Some("f".repeat(64)),
            _ => {}
        }
        assert!(r.observe(&observed).is_err());
        assert!(!r.settled());
    }
}
#[test]
fn overlapping_requests_keep_original_fifo_while_completion_and_receipts_reorder() {
    for completion_first in [false, true] {
        let (mut s, mut r, first) = synthetic();
        let second = begin(
            &mut s,
            &mut r,
            "second",
            "codeswitch_team_snapshot",
            json!({}),
        );
        assert_eq!(r.request_to_prepare().unwrap().call(), first.call());
        assert_eq!(r.waiting.len(), 1);
        for request in [first, second] {
            assert_eq!(r.request_to_prepare().unwrap().call(), request.call());
            let text = response();
            let frame = s.prepare_supervisor_read_reply(&request, &text).unwrap();
            r.prepared(frame, &text).unwrap();
            r.mark_persisted().unwrap();
            let frame = r.frame_to_queue().unwrap();
            let claim = s.claim_supervisor_read_reply(frame).unwrap();
            let input = written(frame);
            let completed = complete(&mut s, frame);
            r.mark_queued().unwrap();
            let (early, late) = if completion_first {
                (completed, input)
            } else {
                (input, completed)
            };
            r.observe(&early).unwrap();
            assert!(!r.settled());
            if completion_first {
                assert!(r.request_to_prepare().is_none());
            }
            assert!(r.frame_to_queue().is_none());
            s.record_supervisor_read_reply_written(claim).unwrap();
            r.observe(&late).unwrap();
        }
        assert!(r.settled());
        assert!(r.waiting.is_empty());
    }
}

#[test]
fn duplicate_started_or_request_cannot_replace_original_fifo() {
    let (mut s, mut r, first) = synthetic();
    let second = begin(
        &mut s,
        &mut r,
        "second",
        "codeswitch_team_snapshot",
        json!({}),
    );
    assert!(r
        .observe(&event(SessionEvent::SupervisorRead(
            SupervisorReadEvent::Started(first.call().clone())
        )))
        .is_err());
    assert!(r
        .observe(&event(SessionEvent::SupervisorRead(
            SupervisorReadEvent::Requested(second.clone())
        )))
        .is_err());
    assert_eq!(r.request_to_prepare().unwrap().call(), first.call());
    assert_eq!(r.waiting.len(), 1);
    assert_eq!(r.waiting[0].call(), second.call());
}

#[test]
fn parallel_requests_receive_both_replies_before_any_completion_without_replay() {
    let (mut s, mut r, first) = synthetic();
    let second = begin(
        &mut s,
        &mut r,
        "second",
        "codeswitch_team_snapshot",
        json!({}),
    );
    let mut completions = Vec::new();
    for request in [first, second] {
        assert_eq!(r.request_to_prepare().unwrap().call(), request.call());
        let text = response();
        let frame = s.prepare_supervisor_read_reply(&request, &text).unwrap();
        r.prepared(frame, &text).unwrap();
        r.mark_persisted().unwrap();
        let frame = r.frame_to_queue().unwrap();
        let claim = s.claim_supervisor_read_reply(frame).unwrap();
        let input = written(frame);
        completions.push(completion_value(frame));
        r.mark_queued().unwrap();
        s.record_supervisor_read_reply_written(claim).unwrap();
        r.observe(&input).unwrap();
        assert!(!r.settled());
    }
    assert!(r.pending.is_none());
    assert!(r.waiting.is_empty());
    assert!(r.frame_to_queue().is_none());
    for (index, completion) in completions.into_iter().rev().enumerate() {
        r.observe(&event(rx(&mut s, completion).remove(0))).unwrap();
        if index == 0 {
            assert!(!r.settled());
            assert!(!r.calls["call"].completed);
        }
    }
    assert!(r.settled());
    assert!(r.frame_to_queue().is_none());
}

#[test]
fn prepared_intent_cannot_substitute_another_original_request_or_unstructured_read() {
    let (mut s, mut r, _) = synthetic();
    let mut other = ReadRouter::default();
    let q = begin(
        &mut s,
        &mut other,
        "other",
        "codeswitch_team_snapshot",
        json!({}),
    );
    let text = response();
    let frame = s.prepare_supervisor_read_reply(&q, &text).unwrap();
    assert!(r.prepared(frame, &text).is_err());
    assert!(r.intent().is_none());
    let (mut s, mut r, q) = synthetic();
    let frame = s
        .prepare_supervisor_read_reply(&q, "arbitrary output")
        .unwrap();
    assert!(r.prepared(frame, "{}").is_err());
    assert!(r.intent().is_none());
    assert!(r.frame_to_queue().is_none());
    let (mut s, mut r, q) = synthetic();
    let text = response();
    let frame = s.prepare_supervisor_read_reply(&q, &text).unwrap();
    let changed = text.replace("synthetic", "changed");
    assert!(r.prepared(frame, &changed).is_err());
    assert!(r.intent().is_none());
}

#[test]
fn observe_only_receipt_wait_rechecks_stop_revocation_core_and_original_deadline() {
    use crate::{admission::AdmissionSetting, execution::ExecutionAuthority, plans::PlanOperation};
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    for change in 0..5 {
        let f = Fixture::new(ChargeExposure::SubscriptionOnly, 3);
        let prepared = f.supervisor();
        let request = f.request(&prepared);
        let original = f.frame(&prepared, &request);
        let permit = f
            .admission()
            .admit(&f.session, &request, &original)
            .unwrap()
            .permit
            .unwrap();
        let owner = f
            .admission()
            .submit_supervisor_with_reads(&f.session, permit, &original, |_| Ok(()))
            .unwrap();
        let mut s = protocol(
            original.binding().unwrap().clone(),
            prepared
                .protocol_profile
                .clone()
                .with_codex_supervisor_reads_v1()
                .unwrap(),
        );
        let mut router = ReadRouter::default();
        let q = begin(
            &mut s,
            &mut router,
            "wait",
            "codeswitch_team_snapshot",
            json!({}),
        );
        let text = owner
            .read_json(&q.call().core_request_json().unwrap())
            .unwrap();
        let frame = s.prepare_supervisor_read_reply(&q, &text).unwrap();
        router.prepared(frame, &text).unwrap();
        router.mark_persisted().unwrap();
        let frame = router.frame_to_queue().unwrap();
        let claim = s.claim_supervisor_read_reply(frame).unwrap();
        let input = written(frame);
        let completed = complete(&mut s, frame);
        router.mark_queued().unwrap();
        router.observe(&completed).unwrap();
        assert!(!router.settled());
        let stop = AtomicBool::new(change == 0);
        match change {
            1 => {
                f.setting(AdmissionSetting::RevokeProfile {
                    profile_id: f.supervisor_profile,
                });
            }
            2 => {
                ExecutionAuthority::new(&f.store)
                    .begin_core(
                        &Uuid::new_v4().to_string(),
                        ExecutionAuthority::new(&f.store)
                            .snapshot()
                            .unwrap()
                            .revision,
                    )
                    .unwrap();
            }
            3 => {
                f.plan(PlanOperation::Stop);
            }
            _ => {}
        }
        // Actual encrypted read-owner revocation under its original Store gate.
        // Production additionally supplies SupervisorAdmission's qualified gate;
        // this fixture does not manufacture one or launch an eligible runtime.
        let guard = f.store.dispatch_guard().unwrap();
        assert!(
            router
                .observe_only_wait(&owner, &stop, guard, || if change == 4 {
                    Duration::ZERO
                } else {
                    Duration::from_secs(1)
                })
                .is_err(),
            "case {change}"
        );
        // Already observed exact input remains history after this failure; it is
        // not a reason to retry input, regain eligibility or claim quiescence.
        s.fence();
        s.record_supervisor_read_reply_written(claim).unwrap();
        router.observe(&input).unwrap();
        assert!(router.settled());
        assert!(router.frame_to_queue().is_none());
    }
}
