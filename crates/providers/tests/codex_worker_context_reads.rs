//! Pinned 0.153.4 synthetic JSONL only; no runtime or qualification evidence.
use codeswitch_providers::{session::*, ProviderKind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
fn legacy() -> SessionProfile {
    SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
}
fn profile() -> SessionProfile {
    legacy().with_codex_worker_context_reads_v1().unwrap()
}
fn binding() -> TurnBinding {
    TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: "run".into(),
        action_id: "action".into(),
        dispatch_id: "dispatch".into(),
        authority_digest: "a".repeat(64),
    }
}
fn wire(frame: &OutboundFrame) -> Value {
    serde_json::from_slice(frame.bytes()).unwrap()
}
fn rx(s: &mut CodexSession, value: Value) -> Result<Vec<SessionEvent>, SessionError> {
    s.receive(&serde_json::to_vec(&value).unwrap())
}
fn opened(p: SessionProfile) -> CodexSession {
    let mut s = CodexSession::new(p).unwrap();
    s.initialize("fixture").unwrap();
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}})).unwrap();
    s.initialized_notification().unwrap();
    s.open_session(None).unwrap();
    rx(&mut s,json!({"id":1,"result":{"thread":{"id":SESSION},"cwd":"/tmp/managed","model":"fixture-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}})).unwrap();
    s
}
fn running() -> CodexSession {
    let mut s = opened(profile());
    s.start_turn(
        TurnIntent::new(
            binding(),
            &profile(),
            "synthetic context".into(),
            "22222222-2222-4222-8222-222222222222".into(),
        )
        .unwrap(),
    )
    .unwrap();
    rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":"turn","status":"inProgress"}}}),
    )
    .unwrap();
    s
}
fn started(call: &str, tool: &str, arguments: Value) -> Value {
    json!({"method":"item/started","params":{"threadId":SESSION,"turnId":"turn","item":{"id":call,"type":"dynamicToolCall","tool":tool,"arguments":arguments,"status":"inProgress","namespace":null,"contentItems":null,"success":null,"durationMs":null}}})
}
fn request_value(call: &str, rpc: Value, tool: &str, arguments: Value) -> Value {
    json!({"id":rpc,"method":"item/tool/call","params":{"threadId":SESSION,"turnId":"turn","callId":call,"namespace":null,"tool":tool,"arguments":arguments}})
}
fn request(s: &mut CodexSession, call: &str, rpc: Value) -> WorkerReadRequest {
    rx(
        s,
        started(call, "codeswitch_worker_team_snapshot", json!({})),
    )
    .unwrap();
    let events = rx(
        s,
        request_value(call, rpc, "codeswitch_worker_team_snapshot", json!({})),
    )
    .unwrap();
    let SessionEvent::WorkerRead(WorkerReadEvent::Requested(r)) =
        events.into_iter().next().unwrap()
    else {
        panic!("typed request")
    };
    r
}
fn completed(call: &str, response: &Value) -> Value {
    let mut v = started(call, "codeswitch_worker_team_snapshot", json!({}));
    v["method"] = json!("item/completed");
    v["params"]["item"]["status"] = json!("completed");
    v["params"]["item"]["contentItems"] = response["contentItems"].clone();
    v["params"]["item"]["success"] = json!(true);
    v
}

#[test]
fn legacy_bytes_stay_exact_and_profiles_compose_only_for_workers() {
    let bytes = format!(
        r#"{{"provider":"codex","runtime_version":"0.153.4","configuration_digest":"{}","cwd":"/tmp/managed","model":"fixture-model","access":"ReadOnly"}}"#,
        "c".repeat(64)
    );
    assert_eq!(serde_json::to_vec(&legacy()).unwrap(), bytes.as_bytes());
    assert_eq!(
        legacy().digest(),
        format!("{:x}", Sha256::digest(bytes.as_bytes()))
    );
    let a = profile().with_codex_worker_input_answers_v1().unwrap();
    let b = legacy()
        .with_codex_worker_input_answers_v1()
        .unwrap()
        .with_codex_worker_context_reads_v1()
        .unwrap();
    assert_eq!(a, b);
    assert_ne!(a.digest(), profile().digest());
    assert_ne!(profile().digest(), legacy().digest());
    assert!(profile().with_codex_supervisor_reads_v1().is_err());
    assert!(legacy()
        .with_codex_supervisor_reads_v1()
        .unwrap()
        .with_codex_worker_context_reads_v1()
        .is_err());
    for (provider, version) in [
        (ProviderKind::Claude, "2.1.232"),
        (ProviderKind::Codex, "0.153.3"),
    ] {
        let p = SessionProfile::new(
            provider,
            version.into(),
            "c".repeat(64),
            "/tmp/managed".into(),
            "fixture-model".into(),
            SessionAccess::ReadOnly,
        );
        assert!(p
            .and_then(SessionProfile::with_codex_worker_context_reads_v1)
            .is_err());
    }
}

#[test]
fn fixed_tools_are_bound_to_fresh_experimental_session() {
    let p = profile();
    let serialized = serde_json::to_value(&p).unwrap();
    let mut s = CodexSession::new(p).unwrap();
    assert_eq!(
        wire(&s.initialize("fixture").unwrap())["params"]["capabilities"]["experimentalApi"],
        true
    );
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}})).unwrap();
    s.initialized_notification().unwrap();
    assert!(s.open_session(Some(SESSION)).is_err());
    let frame = s.open_session(None).unwrap();
    let v = wire(&frame);
    let tools = &v["params"]["dynamicTools"];
    assert_eq!(tools, &serialized["worker_context_reads"]["tools"]);
    assert_eq!(tools.as_array().unwrap().len(), 2);
    assert_eq!(tools[0]["name"], "codeswitch_worker_team_snapshot");
    assert_eq!(tools[1]["name"], "codeswitch_worker_evidence_read");
    assert_eq!(tools[0]["inputSchema"]["additionalProperties"], false);
    assert_eq!(
        tools[1]["inputSchema"]["required"],
        json!(["snapshotId", "sequence", "updateId"])
    );
}

#[test]
fn exact_original_request_reply_and_completion_have_separate_facts() {
    let mut s = running();
    let r = request(&mut s, "call", json!("rpc-7"));
    assert_eq!(r.call().binding(), &binding());
    assert_eq!(
        r.call().core_request_json().unwrap(),
        r#"{"tool":"team.snapshot"}"#
    );
    s.validate_worker_read_request_current(&r).unwrap();
    let f = s
        .prepare_worker_read_reply(&r, r#"{"bounded":true}"#)
        .unwrap();
    assert_eq!(f.operation(), OutboundOperation::WorkerReadReply);
    assert!(f.input_digest().is_none());
    assert!(f.supervisor_read_reply().is_none());
    assert_eq!(f.profile_digest(), Some(profile().digest().as_str()));
    s.validate_worker_read_reply_current(&f).unwrap();
    let v = wire(&f);
    assert_eq!(v["id"], "rpc-7");
    assert_eq!(
        v["result"],
        json!({"contentItems":[{"type":"inputText","text":r#"{"bounded":true}"#}],"success":true})
    );
    let c = s.claim_worker_read_reply(&f).unwrap();
    s.validate_worker_read_reply_write(&c).unwrap();
    s.record_worker_read_reply_written(c).unwrap();
    assert!(matches!(
        &rx(&mut s, completed("call", &v["result"])).unwrap()[0],
        SessionEvent::WorkerRead(WorkerReadEvent::Completed(_))
    ));
    assert!(s.claim_worker_read_reply(&f).is_err());
    assert!(s.prepare_worker_read_reply(&r, "{}").is_err());
}

#[test]
fn snapshot_and_detail_keep_exact_opaque_ids_and_large_sequences() {
    for (tool, args) in [
        ("codeswitch_worker_team_snapshot", json!({"cursor":SESSION})),
        (
            "codeswitch_worker_evidence_read",
            json!({"snapshotId":SESSION,"sequence":u64::MAX,"updateId":"a".repeat(64)}),
        ),
    ] {
        let mut s = running();
        rx(&mut s, started("call", tool, args.clone())).unwrap();
        let events = rx(
            &mut s,
            request_value("call", json!(i64::MAX), tool, args.clone()),
        )
        .unwrap();
        let SessionEvent::WorkerRead(WorkerReadEvent::Requested(r)) = &events[0] else {
            panic!("typed request")
        };
        let mut expected = args;
        expected["tool"] = json!(r.call().tool().core_name());
        assert_eq!(
            serde_json::from_str::<Value>(&r.call().core_request_json().unwrap()).unwrap(),
            expected
        );
    }
}

#[test]
fn cross_scope_unknown_args_and_noncanonical_handles_are_rejected() {
    for args in [
        json!({"recipient":"other"}),
        json!({"cursor":null}),
        json!({"cursor":"anything"}),
        json!({"cursor":SESSION.to_uppercase()+"A"}),
        json!({"cursor":SESSION,"path":"/tmp"}),
    ] {
        assert!(rx(
            &mut running(),
            started("call", "codeswitch_worker_team_snapshot", args)
        )
        .is_err());
    }
    for args in [
        json!({"sequence":1,"updateId":"a".repeat(64)}),
        json!({"snapshotId":SESSION,"sequence":0,"updateId":"a".repeat(64)}),
        json!({"snapshotId":SESSION,"sequence":1.5,"updateId":"a".repeat(64)}),
        json!({"snapshotId":SESSION,"sequence":1,"updateId":"A".repeat(64)}),
        json!({"snapshotId":SESSION,"sequence":1,"updateId":"a".repeat(64),"actor":"user"}),
    ] {
        assert!(rx(
            &mut running(),
            started("call", "codeswitch_worker_evidence_read", args)
        )
        .is_err());
    }
    assert!(rx(
        &mut running(),
        started("call", "codeswitch_team_snapshot", json!({}))
    )
    .is_err());
}

#[test]
fn ambiguous_wire_and_result_json_are_rejected_before_reply_claim() {
    let v = started("call", "codeswitch_worker_team_snapshot", json!({}))
        .to_string()
        .replace("\"arguments\":{}", "\"arguments\":{},\"arguments\":{}");
    assert!(running().receive(v.as_bytes()).is_err());
    let mut s = running();
    let r = request(&mut s, "call", json!(9));
    for invalid in ["", "plain text", "[]", r#"{"x":1,"x":2}"#, "{} {}"] {
        assert!(s.prepare_worker_read_reply(&r, invalid).is_err());
    }
    assert!(s.prepare_worker_read_reply(&r, "{}").is_ok());
}

#[test]
fn typed_rpc_ids_and_started_call_correlation_cannot_be_reused() {
    let mut s = running();
    let one = request(&mut s, "one", json!(7));
    let two = request(&mut s, "two", json!("7"));
    assert_ne!(one.request_id(), two.request_id());
    assert!(rx(
        &mut s,
        request_value(
            "one",
            json!(8),
            "codeswitch_worker_team_snapshot",
            json!({})
        )
    )
    .is_err());
    assert!(s.prepare_worker_read_reply(&two, "{}").is_err());
    for case in 0..4 {
        let mut s = running();
        if case != 0 {
            rx(
                &mut s,
                started("call", "codeswitch_worker_team_snapshot", json!({})),
            )
            .unwrap();
        }
        let mut v = request_value(
            "call",
            json!(9),
            "codeswitch_worker_team_snapshot",
            json!({}),
        );
        match case {
            1 => v["params"]["turnId"] = json!("other"),
            2 => v["params"]["threadId"] = json!("other"),
            3 => v["params"]["namespace"] = json!("external"),
            _ => {}
        }
        assert!(rx(&mut s, v).is_err());
    }
}

#[test]
fn another_identical_parser_cannot_claim_original_worker_reply() {
    let (mut a, mut b) = (running(), running());
    let ar = request(&mut a, "call", json!(8));
    let br = request(&mut b, "call", json!(8));
    assert!(b.prepare_worker_read_reply(&ar, "{}").is_err());
    let af = a.prepare_worker_read_reply(&ar, "{}").unwrap();
    let bf = b.prepare_worker_read_reply(&br, "{}").unwrap();
    assert_eq!(af.bytes(), bf.bytes());
    assert!(b.validate_worker_read_reply_current(&af).is_err());
    assert!(b.claim_worker_read_reply(&af).is_err());
    let c = a.claim_worker_read_reply(&af).unwrap();
    assert!(b.validate_worker_read_reply_write(&c).is_err());
    a.record_worker_read_reply_written(c).unwrap();
}

#[test]
fn resolved_stopped_and_interrupted_calls_preserve_only_late_write_history() {
    for case in 0..3 {
        let mut s = running();
        let r = request(&mut s, "call", json!(8));
        let f = s.prepare_worker_read_reply(&r, "{}").unwrap();
        let c = s.claim_worker_read_reply(&f).unwrap();
        match case {
            0 => {
                assert!(matches!(&rx(&mut s,json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":8}})).unwrap()[0],SessionEvent::WorkerRead(WorkerReadEvent::Resolved(_))));
            }
            1 => s.fence(),
            _ => {
                s.interrupt(&binding()).unwrap();
            }
        }
        assert!(s.validate_worker_read_request_current(&r).is_err());
        assert!(s.validate_worker_read_reply_write(&c).is_err());
        s.record_worker_read_reply_written(c).unwrap();
        assert!(s.claim_worker_read_reply(&f).is_err());
    }
}

#[test]
fn early_native_completion_requires_exact_original_claim_not_write_inference() {
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    let f = s.prepare_worker_read_reply(&r, "{}").unwrap();
    let c = s.claim_worker_read_reply(&f).unwrap();
    rx(&mut s, completed("call", &wire(&f)["result"])).unwrap();
    assert!(s.validate_worker_read_reply_write(&c).is_err());
    s.record_worker_read_reply_written(c).unwrap();
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    let f = s.prepare_worker_read_reply(&r, "{}").unwrap();
    assert!(rx(&mut s, completed("call", &wire(&f)["result"])).is_err());
}

#[test]
fn independent_call_result_and_total_wire_budgets_are_enforced() {
    let mut s = running();
    for n in 0..MAX_WORKER_READ_CALLS {
        rx(
            &mut s,
            started(
                &format!("call-{n}"),
                "codeswitch_worker_team_snapshot",
                json!({}),
            ),
        )
        .unwrap();
    }
    assert!(rx(
        &mut s,
        started("overflow", "codeswitch_worker_team_snapshot", json!({}))
    )
    .is_err());
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    assert!(s
        .prepare_worker_read_reply(
            &r,
            &json!({"data":"x".repeat(MAX_WORKER_READ_RESULT)}).to_string()
        )
        .is_err());
    let escaped = json!({"data":"\\".repeat(32_757)}).to_string();
    assert!(escaped.len() <= MAX_WORKER_READ_RESULT);
    assert!(s.prepare_worker_read_reply(&r, &escaped).is_err());
    assert!(s.prepare_worker_read_reply(&r, "{}").is_ok());
    let mut s = running();
    let payload = json!({"data":"x".repeat(MAX_WORKER_READ_RESULT-11)}).to_string();
    let mut total = 0;
    for n in 0..MAX_WORKER_READ_CALLS {
        let r = request(&mut s, &format!("call-{n}"), json!(100 + n));
        match s.prepare_worker_read_reply(&r, &payload) {
            Ok(f) => {
                total += f.bytes().len();
                assert!(total <= MAX_WORKER_READ_TOTAL);
            }
            Err(SessionError::LimitExceeded) => {
                assert!(total + payload.len() > MAX_WORKER_READ_TOTAL);
                return;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("aggregate cap not enforced");
}
