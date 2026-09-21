//! Parser-backed queue checks and encrypted immutable-proof checks only. These
//! units create no managed reader, native owner, qualified launch or pipe ACK.
//! The connected managed fixture owns actual delivery/activation coverage.
use super::*;
use codeswitch_providers::{
    session::{CodexSession, SessionAccess, SessionProfile, TurnIntent},
    ProviderKind,
};

fn receive(session: &mut CodexSession, value: Value) -> Vec<SessionEvent> {
    session
        .receive(&serde_json::to_vec(&value).unwrap())
        .unwrap()
}
fn protocol() -> CodexSession {
    let profile = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        "/tmp/worker-read-unit".into(),
        "fixture".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
    .with_codex_worker_context_reads_v1()
    .unwrap();
    let mut session = CodexSession::new(profile.clone()).unwrap();
    session.initialize("synthetic").unwrap();
    receive(
        &mut session,
        json!({"id":0,"result":{"userAgent":"synthetic"}}),
    );
    session.initialized_notification().unwrap();
    session.open_session(None).unwrap();
    receive(
        &mut session,
        json!({"id":1,"result":{"thread":{"id":"session"},
        "cwd":profile.cwd(),"model":"fixture","modelProvider":"openai",
        "sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted",
        "approvalsReviewer":"user"}}),
    );
    let binding = TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: "run".into(),
        action_id: "action".into(),
        dispatch_id: "dispatch".into(),
        authority_digest: "a".repeat(64),
    };
    session
        .start_turn(
            TurnIntent::new(
                binding,
                &profile,
                "synthetic context".into(),
                Uuid::new_v4().to_string(),
            )
            .unwrap(),
        )
        .unwrap();
    receive(
        &mut session,
        json!({"id":2,"result":{"turn":{"id":"turn","status":"inProgress"}}}),
    );
    session
}
fn start(session: &mut CodexSession, call: &str, args: Value) -> WorkerReadCall {
    let events = receive(
        session,
        json!({"method":"item/started","params":{
        "threadId":"session","turnId":"turn","item":{"type":"dynamicToolCall",
        "id":call,"tool":"codeswitch_worker_team_snapshot","arguments":args,"status":"inProgress"}}}),
    );
    let SessionEvent::WorkerRead(WorkerReadEvent::Started(call)) = &events[0] else {
        panic!("typed start required")
    };
    call.clone()
}
fn request(session: &mut CodexSession, call: &str, args: Value) -> WorkerReadRequest {
    let events = receive(
        session,
        json!({"id":format!("rpc-{call}"),"method":"item/tool/call",
        "params":{"threadId":"session","turnId":"turn","callId":call,
        "tool":"codeswitch_worker_team_snapshot","arguments":args}}),
    );
    let SessionEvent::WorkerRead(WorkerReadEvent::Requested(request)) = &events[0] else {
        panic!("typed request required")
    };
    request.clone()
}
fn add(session: &mut CodexSession, queue: &mut ReadQueue, id: &str) -> WorkerReadRequest {
    queue
        .started(start(session, id, json!({})), Duration::from_secs(60))
        .unwrap();
    let request = request(session, id, json!({}));
    queue.requested(request.clone()).unwrap();
    request
}
fn claim(
    session: &mut CodexSession,
    queue: &mut ReadQueue,
    request: &WorkerReadRequest,
) -> OutboundFrame {
    let frame = session
        .prepare_worker_read_reply(
            request,
            "{\"tool\":\"team.snapshot\",\"result\":{\"entries\":[]}}",
        )
        .unwrap();
    // A genuine parser claim permits the corresponding typed completion. This
    // private queue flag is a unit input, never a fabricated runner receipt.
    let _claim = session.claim_worker_read_reply(&frame).unwrap();
    queue
        .calls
        .get_mut(request.call().call_id())
        .unwrap()
        .queued = true;
    frame
}
fn complete(session: &mut CodexSession, queue: &mut ReadQueue, frame: &OutboundFrame) {
    let body: Value = serde_json::from_slice(frame.bytes()).unwrap();
    let call = frame.worker_read_reply().unwrap().request().call();
    let args: Value = serde_json::from_str(&call.core_request_json().unwrap()).unwrap();
    let mut args = args.as_object().unwrap().clone();
    args.remove("tool");
    let events = receive(
        session,
        json!({"method":"item/completed","params":{"threadId":"session",
        "turnId":"turn","item":{"type":"dynamicToolCall","id":call.call_id(),
        "tool":"codeswitch_worker_team_snapshot","arguments":args,"status":"completed",
        "contentItems":body["result"]["contentItems"],"success":true}}}),
    );
    let SessionEvent::WorkerRead(WorkerReadEvent::Completed(call)) = &events[0] else {
        panic!("typed completion required")
    };
    queue.completed(call.clone()).unwrap();
}

#[test]
fn two_requests_promote_on_written_independently_of_reversed_completions() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    let b = add(&mut s, &mut q, "b");
    let fa = claim(&mut s, &mut q, &a);
    assert_eq!(q.request().unwrap().call().call_id(), "a");
    assert!(q.written("b").is_err());
    q.written("a").unwrap();
    assert!(!q.calls["a"].completed);
    assert_eq!(q.request().unwrap().call().call_id(), "b");
    let fb = claim(&mut s, &mut q, &b);
    q.written("b").unwrap();
    assert!(q.request().is_none());
    complete(&mut s, &mut q, &fb);
    assert!(!q.calls["a"].completed);
    assert!(q.calls["b"].completed);
    complete(&mut s, &mut q, &fa);
    assert!(q.calls.values().all(|c| c.written && c.completed));
    assert!(q.written("a").is_err());
}
#[test]
fn completed_before_receipt_does_not_promote_or_erase_original_deadline() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    add(&mut s, &mut q, "b");
    let original = q.calls["a"].deadline;
    let frame = claim(&mut s, &mut q, &a);
    complete(&mut s, &mut q, &frame);
    assert_eq!(q.request().unwrap().call().call_id(), "a");
    assert!(!q.calls["a"].written);
    assert_eq!(q.calls["a"].deadline, original);
    q.current().unwrap();
    q.written("a").unwrap();
    assert_eq!(q.request().unwrap().call().call_id(), "b");
}
#[test]
fn resolved_keeps_original_queued_call_for_late_receipt_and_no_new_request() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    add(&mut s, &mut q, "b");
    let _frame = claim(&mut s, &mut q, &a);
    let events = receive(
        &mut s,
        json!({"method":"serverRequest/resolved","params":{
        "threadId":"session","requestId":"rpc-a"}}),
    );
    let SessionEvent::WorkerRead(WorkerReadEvent::Resolved(request)) = &events[0] else {
        panic!("typed resolution required")
    };
    q.resolved(request).unwrap();
    assert!(q.calls["a"].resolved && !q.calls["a"].written);
    assert_eq!(q.request().unwrap().call().call_id(), "a");
    assert!(q.requested(a.clone()).is_err());
    assert!(q.resolved(&a).is_err());
    q.written("a").unwrap();
    assert_eq!(q.request().unwrap().call().call_id(), "b");
}
#[test]
fn later_waiting_call_expiry_is_not_hidden_by_first_queued_reply() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    add(&mut s, &mut q, "b");
    let _frame = claim(&mut s, &mut q, &a);
    q.calls.get_mut("b").unwrap().deadline = Instant::now();
    assert!(
        matches!(q.current(),Err(Error::Permission(message)) if message=="Original worker read deadline expired")
    );
    assert!(!q.calls["a"].written && !q.calls["b"].queued);
}
#[test]
fn written_uncompleted_call_retains_deadline_after_fifo_moves_on() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    let frame = claim(&mut s, &mut q, &a);
    q.written("a").unwrap();
    q.calls.get_mut("a").unwrap().deadline_ms = 0;
    assert!(q.request().is_none());
    assert!(q.current().is_err());
    complete(&mut s, &mut q, &frame);
    q.current().unwrap();
}
#[test]
fn duplicate_changed_and_unstarted_requests_cannot_replace_original_fifo_entry() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    let a = add(&mut s, &mut q, "a");
    let deadline = q.calls["a"].deadline;
    assert!(q.requested(a.clone()).is_err());
    assert!(q
        .started(a.call().clone(), Duration::from_secs(60))
        .is_err());
    let mut other = protocol();
    let args = json!({"cursor":Uuid::new_v4().to_string()});
    start(&mut other, "a", args.clone());
    let changed = request(&mut other, "a", args);
    assert!(q.requested(changed).is_err());
    start(&mut other, "b", json!({}));
    assert!(q.requested(request(&mut other, "b", json!({}))).is_err());
    assert!(q.completed(a.call().clone()).is_err());
    assert_eq!(q.waiting.len(), 1);
    assert_eq!(q.calls["a"].deadline, deadline);
    assert!(same_request(q.request().unwrap(), &a));
}
#[test]
fn started_call_bound_and_zero_budget_cannot_reset_existing_waits() {
    let mut s = protocol();
    let mut q = ReadQueue::default();
    for n in 0..MAX_WORKER_READ_CALLS {
        q.started(
            start(&mut s, &format!("call-{n}"), json!({})),
            Duration::from_secs(60),
        )
        .unwrap();
    }
    let deadline = q.calls["call-0"].deadline;
    let mut other = protocol();
    let extra = start(&mut other, "extra", json!({}));
    assert!(q.started(extra.clone(), Duration::from_secs(60)).is_err());
    assert!(ReadQueue::default().started(extra, Duration::ZERO).is_err());
    assert_eq!(q.calls.len(), MAX_WORKER_READ_CALLS);
    assert_eq!(q.calls["call-0"].deadline, deadline);
}

fn synthetic_record() -> NativeDispatchRecord {
    NativeDispatchRecord {
        revision: 1,
        last_observation_digest: "d".repeat(64),
        project_id: Uuid::new_v4().to_string(),
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: Uuid::new_v4(),
            action_id: Uuid::new_v4(),
            dispatch_id: Uuid::new_v4(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::ProjectWriter { generation: 1 },
            authority_digest: "a".repeat(64),
        },
        wire_digest: "b".repeat(64),
        input_digest: "c".repeat(64),
        launch_digest: "e".repeat(64),
        input_written: true,
        provider_accepted: true,
        input_echoed: false,
        native_session_id: Some("session".into()),
        native_turn_id: Some("turn".into()),
        provider_status: None,
        stop_requested: false,
        fault: None,
        approval_request: None,
        terminal: None,
        effects: "unknown".into(),
    }
}
fn proof() -> ReadProof {
    ReadProof {
        revision: 1,
        kind: "workerReadPrepared",
        payload: json!({"callId":"a",
        "responseDigest":"f".repeat(64),"inputWritten":false,"providerAccepted":false}),
    }
}
fn save(
    store: &Store,
    record: &NativeDispatchRecord,
    expected: &ReadProof,
    command: &str,
    project: &str,
) {
    store.commit(&key(record.binding.run_id,record.binding.action_id),0,command,
        &serde_json::to_value(record).unwrap(),&[NewEvent::new(project,"nativeDispatchObserved",
            json!({"dispatchId":record.binding.dispatch_id,"runId":record.binding.run_id,
                "actionId":record.binding.action_id,"revision":expected.revision,"kind":expected.kind,
                "evidenceKind":"observed","simulation":false,"payload":expected.payload}))]).unwrap();
}
#[test]
fn encrypted_original_proof_survives_later_head_without_becoming_current_authority() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proof.db");
    let store = Store::open(&path, &[81; 32]).unwrap();
    let mut record = synthetic_record();
    let expected = proof();
    save(
        &store,
        &record,
        &expected,
        &format!("native-observation.{}.1", record.binding.dispatch_id),
        &record.project_id,
    );
    authenticate(&store, &record, &expected).unwrap();
    record.revision = 2;
    record.stop_requested = true;
    store
        .commit(
            &key(record.binding.run_id, record.binding.action_id),
            1,
            "later-stop-history",
            &serde_json::to_value(&record).unwrap(),
            &[],
        )
        .unwrap();
    drop(store);
    let reopened = Store::open(path, &[81; 32]).unwrap();
    authenticate(&reopened, &record, &expected).unwrap();
    assert!(record.stop_requested); // Historical authentication never changes Stop.
}
#[test]
fn matching_projection_without_exact_original_command_is_not_prepared_proof() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("proof.db"), &[82; 32]).unwrap();
    let record = synthetic_record();
    let expected = proof();
    save(
        &store,
        &record,
        &expected,
        "different-original-command",
        &record.project_id,
    );
    assert!(authenticate(&store, &record, &expected).is_err());
}
#[test]
fn exact_proof_rejects_substituted_payload_launch_binding_and_event_project() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("proof.db"), &[83; 32]).unwrap();
    let record = synthetic_record();
    let mut expected = proof();
    save(
        &store,
        &record,
        &expected,
        &format!("native-observation.{}.1", record.binding.dispatch_id),
        &record.project_id,
    );
    expected.payload["responseDigest"] = json!("0".repeat(64));
    assert!(authenticate(&store, &record, &expected).is_err());
    expected = proof();
    let mut other = record.clone();
    other.launch_digest = "0".repeat(64);
    assert!(authenticate(&store, &other, &expected).is_err());
    other = record.clone();
    other.binding.authority_digest = "0".repeat(64);
    assert!(authenticate(&store, &other, &expected).is_err());
    let foreign = Store::open(dir.path().join("foreign.db"), &[84; 32]).unwrap();
    save(
        &foreign,
        &record,
        &expected,
        &format!("native-observation.{}.1", record.binding.dispatch_id),
        &Uuid::new_v4().to_string(),
    );
    assert!(authenticate(&foreign, &record, &expected).is_err());
}

#[test]
fn three_tick_occupancy_cannot_phase_lock_free_slots_away_from_user_lanes() {
    let mut order = ControlOrder::default();
    let lanes = [
        OutboundOperation::WorkerReadReply,
        OutboundOperation::ApprovalReply,
        OutboundOperation::InputReply,
    ];
    let mut winners = Vec::new();
    for expected in lanes.into_iter().cycle().take(9) {
        let winner = lanes[usize::from(order.first())];
        assert_eq!(winner, expected);
        winners.push(winner);
        order.selected(None, Some(winner));
        let next = order.first();
        // Selection plus two occupied ticks gives a three-tick queue cycle.
        // Advancing priority on each tick would always select worker reads.
        for _ in 0..2 {
            assert_eq!(order.first(), next);
            order.selected(Some(winner), Some(winner));
            assert_eq!(order.first(), next);
        }
    }
    assert_eq!(
        winners
            .iter()
            .filter(|&&op| op == OutboundOperation::InputReply)
            .count(),
        3
    );
    assert_eq!(
        winners
            .iter()
            .filter(|&&op| op == OutboundOperation::ApprovalReply)
            .count(),
        3
    );
}

#[test]
fn priority_follows_actual_fallback_winner_and_ignores_no_selection_or_startup() {
    let mut order = ControlOrder::default();
    for _ in 0..6 {
        order.selected(None, None);
        order.selected(
            Some(OutboundOperation::StartTurn),
            Some(OutboundOperation::StartTurn),
        );
        assert_eq!(order.first(), 0);
    }
    // No read request is ready, so the next eligible approval wins instead.
    order.selected(None, Some(OutboundOperation::ApprovalReply));
    assert_eq!(order.first(), 2);
    order.selected(None, Some(OutboundOperation::Initialize));
    assert_eq!(order.first(), 2);
    order.selected(None, Some(OutboundOperation::InputReply));
    assert_eq!(order.first(), 0);
}
