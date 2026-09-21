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
    legacy().with_codex_supervisor_reads_v1().unwrap()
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
fn request(s: &mut CodexSession, call: &str, rpc: Value) -> SupervisorReadRequest {
    rx(s, started(call, "codeswitch_team_snapshot", json!({}))).unwrap();
    let events = rx(
        s,
        request_value(call, rpc, "codeswitch_team_snapshot", json!({})),
    )
    .unwrap();
    let SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)) =
        events.into_iter().next().unwrap()
    else {
        panic!("typed request")
    };
    r
}
fn completed(call: &str, response: &Value) -> Value {
    let mut v = started(call, "codeswitch_team_snapshot", json!({}));
    v["method"] = json!("item/completed");
    v["params"]["item"]["status"] = json!("completed");
    v["params"]["item"]["contentItems"] = response["contentItems"].clone();
    v["params"]["item"]["success"] = json!(true);
    v
}

#[test]
fn legacy_profile_bytes_and_initialize_remain_exact_without_opt_in() {
    let bytes=format!("{{\"provider\":\"codex\",\"runtime_version\":\"0.153.4\",\"configuration_digest\":\"{}\",\"cwd\":\"/tmp/managed\",\"model\":\"fixture-model\",\"access\":\"ReadOnly\"}}","c".repeat(64));
    assert_eq!(serde_json::to_vec(&legacy()).unwrap(), bytes.as_bytes());
    assert_eq!(
        legacy().digest(),
        format!("{:x}", Sha256::digest(bytes.as_bytes()))
    );
    let mut s = CodexSession::new(legacy()).unwrap();
    let init = wire(&s.initialize("fixture").unwrap());
    assert_eq!(init["params"]["capabilities"]["experimentalApi"], false);
    assert_ne!(legacy().digest(), profile().digest());
}
#[test]
fn fixed_manifest_is_digest_bound_and_exact_pinned_function_dialect() {
    let p = profile();
    let serialized = serde_json::to_value(&p).unwrap();
    let mut s = CodexSession::new(p).unwrap();
    assert_eq!(
        wire(&s.initialize("fixture").unwrap())["params"]["capabilities"]["experimentalApi"],
        true
    );
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}})).unwrap();
    s.initialized_notification().unwrap();
    let frame = s.open_session(None).unwrap();
    let tools = &wire(&frame)["params"]["dynamicTools"];
    assert_eq!(tools, &serialized["supervisor_reads"]["tools"]);
    assert_eq!(tools.as_array().unwrap().len(), 2);
    assert_eq!(tools[0]["type"], "function");
    assert_eq!(tools[0]["name"], "codeswitch_team_snapshot");
    assert_eq!(tools[1]["inputSchema"]["additionalProperties"], false);
    let provenance: Value = serde_json::from_str(include_str!(
        "fixtures/codex-supervisor-reads-v1/provenance.json"
    ))
    .unwrap();
    assert!(provenance
        .to_string()
        .contains("3d2ee51ca2d5db578f328aa75e20aa22c0197c9a"));
}
#[test]
fn read_profile_rejects_claude_writable_and_resume() {
    for (provider, version, access) in [
        (ProviderKind::Claude, "2.1.232", SessionAccess::ReadOnly),
        (
            ProviderKind::Codex,
            "0.153.4",
            SessionAccess::WorkspaceWrite,
        ),
    ] {
        assert!(SessionProfile::new(
            provider,
            version.into(),
            "c".repeat(64),
            "/tmp/managed".into(),
            "fixture-model".into(),
            access
        )
        .unwrap()
        .with_codex_supervisor_reads_v1()
        .is_err());
    }
    let mut s = CodexSession::new(profile()).unwrap();
    s.initialize("fixture").unwrap();
    rx(&mut s, json!({"id":0,"result":{"userAgent":"synthetic"}})).unwrap();
    s.initialized_notification().unwrap();
    assert!(s.open_session(Some(SESSION)).is_err());
}
#[test]
fn genuine_started_request_reply_and_completed_preserve_exact_correlation() {
    let mut s = running();
    let r = request(&mut s, "call", json!("rpc-7"));
    assert_eq!(
        r.call().core_request_json().unwrap(),
        "{\"tool\":\"team.snapshot\"}"
    );
    assert_eq!(r.call().binding(), &binding());
    assert_eq!(r.call().call_id(), "call");
    let reply = s
        .prepare_supervisor_read_reply(&r, "{\"bounded\":true}")
        .unwrap();
    let value = wire(&reply);
    assert_eq!(value["id"], "rpc-7");
    assert_eq!(
        value["result"],
        json!({"contentItems":[{"type":"inputText","text":"{\"bounded\":true}"}],"success":true})
    );
    assert_eq!(reply.profile_digest(), Some(profile().digest().as_str()));
    assert!(reply.input_digest().is_none());
    let claim = s.claim_supervisor_read_reply(&reply).unwrap();
    s.validate_supervisor_read_reply_write(&claim).unwrap();
    s.record_supervisor_read_reply_written(claim).unwrap();
    assert!(matches!(
        &rx(&mut s, completed("call", &value["result"])).unwrap()[0],
        SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(_))
    ));
    assert!(s.prepare_supervisor_read_reply(&r, "again").is_err());
}
#[test]
fn numeric_and_string_rpc_ids_are_distinct_and_duplicate_call_is_fenced() {
    let mut s = running();
    let first = request(&mut s, "one", json!(7));
    let second = request(&mut s, "two", json!("7"));
    assert_ne!(first.request_id(), second.request_id());
    assert!(rx(
        &mut s,
        request_value("one", json!(8), "codeswitch_team_snapshot", json!({}))
    )
    .is_err());
    assert!(s.prepare_supervisor_read_reply(&first, "data").is_err());
}
#[test]
fn unsupported_wire_method_cannot_spoof_typed_started_or_request() {
    let mut s = running();
    let mut fake = started("call", "codeswitch_team_snapshot", json!({}));
    fake["method"] = json!("item/started/dynamicToolCall");
    let events = rx(&mut s, fake).unwrap();
    assert!(!events
        .iter()
        .any(|e| matches!(e, SessionEvent::SupervisorRead(_))));
    assert!(rx(
        &mut s,
        request_value("call", json!(9), "codeswitch_team_snapshot", json!({}))
    )
    .is_err());
}
#[test]
fn unstarted_mismatched_or_foreign_calls_never_create_a_reply() {
    for case in 0..5 {
        let mut s = running();
        if case != 0 {
            rx(
                &mut s,
                started("call", "codeswitch_team_snapshot", json!({})),
            )
            .unwrap();
        }
        let mut v = request_value("call", json!(9), "codeswitch_team_snapshot", json!({}));
        match case {
            1 => v["params"]["turnId"] = json!("other"),
            2 => v["params"]["threadId"] = json!("other"),
            3 => v["params"]["namespace"] = json!("external"),
            4 => v["params"]["tool"] = json!("shell"),
            _ => {}
        }
        assert!(rx(&mut s, v).is_err(), "case {case}");
    }
}
#[test]
fn argument_schema_bounds_and_duplicate_fields_are_strict() {
    for args in [
        json!({"path":"/etc/passwd"}),
        json!({"actor":"user"}),
        json!({"padding":"x".repeat(MAX_SUPERVISOR_READ_ARGUMENTS+1)}),
    ] {
        assert!(rx(
            &mut running(),
            started("call", "codeswitch_team_snapshot", args)
        )
        .is_err());
    }
    for args in [
        json!({"sequence":0,"updateId":"a".repeat(64)}),
        json!({"sequence":1,"updateId":"A".repeat(64)}),
        json!({"sequence":1,"updateId":"a".repeat(64),"projectId":"other"}),
    ] {
        assert!(rx(
            &mut running(),
            started("call", "codeswitch_evidence_read", args)
        )
        .is_err());
    }
    let v = started("call", "codeswitch_team_snapshot", json!({}))
        .to_string()
        .replace("\"arguments\":{}", "\"arguments\":{},\"arguments\":{}");
    assert!(running().receive(v.as_bytes()).is_err());
    let source = started("call", "codeswitch_team_snapshot", json!({})).to_string();
    for duplicate in [
        source.replace(
            "\"method\":\"item/started\"",
            "\"method\":\"item/started\",\"method\":\"item/started\"",
        ),
        source.replace(
            "\"turnId\":\"turn\"",
            "\"turnId\":\"turn\",\"turnId\":\"turn\"",
        ),
        source.replace("\"arguments\":{}", r#""arguments":{},"argu\u006dents":{}"#),
    ] {
        assert!(running().receive(duplicate.as_bytes()).is_err());
    }
    let nested = br#"{"id":0,"result":{"userAgent":"synthetic","extra":{"name":1,"na\u006de":2}}}"#;
    let mut strict = CodexSession::new(profile()).unwrap();
    strict.initialize("fixture").unwrap();
    assert!(strict.receive(nested).is_err());
    let mut unchanged = CodexSession::new(legacy()).unwrap();
    unchanged.initialize("fixture").unwrap();
    assert!(
        unchanged.receive(nested).is_ok(),
        "legacy parser behavior stays unchanged"
    );
    let args = json!({"sequence":u64::MAX,"updateId":"d".repeat(64)});
    let mut s = running();
    rx(
        &mut s,
        started("numeric", "codeswitch_evidence_read", args.clone()),
    )
    .unwrap();
    let events = rx(
        &mut s,
        request_value("numeric", json!(i64::MAX), "codeswitch_evidence_read", args),
    )
    .unwrap();
    let SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)) = &events[0] else {
        panic!()
    };
    assert_eq!(
        serde_json::from_str::<Value>(&r.call().core_request_json().unwrap()).unwrap()["sequence"]
            .as_u64(),
        Some(u64::MAX)
    );
    assert!(running()
        .receive(format!("{source} {{}}").as_bytes())
        .is_err());
    assert!(running()
        .receive(&vec![b' '; codeswitch_providers::MAX_FRAME_BYTES + 1])
        .is_err());
    let deep = format!("{{\"nested\":{}0{}}}", "[".repeat(130), "]".repeat(130));
    assert!(running().receive(deep.as_bytes()).is_err());
}
#[test]
fn evidence_alias_preserves_exact_sealed_handle_fields() {
    let mut s = running();
    let args = json!({"sequence":7,"updateId":"d".repeat(64)});
    rx(
        &mut s,
        started("evidence", "codeswitch_evidence_read", args.clone()),
    )
    .unwrap();
    let events = rx(
        &mut s,
        request_value("evidence", json!(11), "codeswitch_evidence_read", args),
    )
    .unwrap();
    let SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)) = &events[0] else {
        panic!()
    };
    assert_eq!(
        serde_json::from_str::<Value>(&r.call().core_request_json().unwrap()).unwrap(),
        json!({"tool":"evidence.read","sequence":7,"updateId":"d".repeat(64)})
    );
}
#[test]
fn request_and_frame_from_an_identical_other_session_are_not_capabilities() {
    let mut a = running();
    let mut b = running();
    let ar = request(&mut a, "call", json!(8));
    let br = request(&mut b, "call", json!(8));
    assert!(b.prepare_supervisor_read_reply(&ar, "data").is_err());
    let af = a.prepare_supervisor_read_reply(&ar, "data").unwrap();
    let bf = b.prepare_supervisor_read_reply(&br, "data").unwrap();
    assert_eq!(af.bytes(), bf.bytes());
    assert!(b.claim_supervisor_read_reply(&af).is_err());
    let c = a.claim_supervisor_read_reply(&af).unwrap();
    assert!(b.validate_supervisor_read_reply_write(&c).is_err());
    assert!(a.claim_supervisor_read_reply(&af).is_err());
}
#[test]
fn resolution_fence_and_interrupt_prevent_write_but_retain_exact_late_receipt() {
    for case in 0..3 {
        let mut s = running();
        let r = request(&mut s, "call", json!(8));
        let f = s.prepare_supervisor_read_reply(&r, "data").unwrap();
        let c = s.claim_supervisor_read_reply(&f).unwrap();
        match case {
            0 => {
                rx(&mut s,json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":8}})).unwrap();
            }
            1 => s.fence(),
            _ => {
                s.interrupt(&binding()).unwrap();
            }
        }
        assert!(s.validate_supervisor_read_reply_write(&c).is_err());
        s.record_supervisor_read_reply_written(c).unwrap();
        assert!(s.claim_supervisor_read_reply(&f).is_err());
    }
}
#[test]
fn early_completion_needs_original_claim_and_exact_response_not_a_receipt_inference() {
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    let f = s.prepare_supervisor_read_reply(&r, "data").unwrap();
    let value = wire(&f);
    let c = s.claim_supervisor_read_reply(&f).unwrap();
    rx(&mut s, completed("call", &value["result"])).unwrap();
    assert!(s.validate_supervisor_read_reply_write(&c).is_err());
    s.record_supervisor_read_reply_written(c).unwrap();
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    let f = s.prepare_supervisor_read_reply(&r, "data").unwrap();
    assert!(rx(&mut s, completed("call", &wire(&f)["result"])).is_err());
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    let f = s.prepare_supervisor_read_reply(&r, "data").unwrap();
    let _claim = s.claim_supervisor_read_reply(&f).unwrap();
    assert!(rx(
        &mut s,
        completed(
            "call",
            &json!({"contentItems":[{"type":"inputText","text":"changed"}],"success":true})
        )
    )
    .is_err());
}
#[test]
fn call_count_response_and_escaped_wire_budgets_are_independent() {
    let mut s = running();
    for n in 0..MAX_SUPERVISOR_READ_CALLS {
        rx(
            &mut s,
            started(&format!("call-{n}"), "codeswitch_team_snapshot", json!({})),
        )
        .unwrap();
    }
    assert!(rx(
        &mut s,
        started("overflow", "codeswitch_team_snapshot", json!({}))
    )
    .is_err());
    let mut s = running();
    let r = request(&mut s, "call", json!(8));
    assert!(s
        .prepare_supervisor_read_reply(&r, &"x".repeat(MAX_SUPERVISOR_READ_RESULT + 1))
        .is_err());
    assert!(s
        .prepare_supervisor_read_reply(&r, &"\0".repeat(MAX_SUPERVISOR_READ_RESULT))
        .is_err());
    assert!(s.prepare_supervisor_read_reply(&r, "bounded").is_ok());
}
#[test]
fn aggregate_reply_budget_remains_across_distinct_calls() {
    let mut s = running();
    let payload = "x".repeat(MAX_SUPERVISOR_READ_RESULT);
    let mut written_bytes = 0;
    for n in 0..MAX_SUPERVISOR_READ_CALLS {
        let r = request(&mut s, &format!("call-{n}"), json!(100 + n));
        match s.prepare_supervisor_read_reply(&r, &payload) {
            Ok(f) => {
                written_bytes += f.bytes().len();
                assert!(written_bytes <= MAX_SUPERVISOR_READ_TOTAL);
            }
            Err(SessionError::LimitExceeded) => {
                assert!(written_bytes + payload.len() > MAX_SUPERVISOR_READ_TOTAL);
                return;
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    panic!("aggregate cap was not enforced");
}
#[test]
fn legacy_profile_does_not_accept_dynamic_calls() {
    let p = legacy();
    let mut s = opened(p.clone());
    s.start_turn(
        TurnIntent::new(
            binding(),
            &p,
            "context".into(),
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
    let events = rx(
        &mut s,
        request_value("call", json!(9), "codeswitch_team_snapshot", json!({})),
    )
    .unwrap();
    assert!(matches!(&events[0], SessionEvent::Unsupported { .. }));
}

#[test]
fn retained_synthetic_jsonl_fixture_requires_original_typed_reply_between_events() {
    let mut s = running();
    let mut phases = Vec::new();
    for line in include_str!("fixtures/codex-supervisor-reads-v1/synthetic-session.jsonl").lines() {
        for e in s.receive(line.as_bytes()).unwrap() {
            match e {
                SessionEvent::SupervisorRead(SupervisorReadEvent::Started(_)) => {
                    phases.push("started")
                }
                SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)) => {
                    phases.push("requested");
                    let f = s
                        .prepare_supervisor_read_reply(&r, "{\"fixture\":\"synthetic only\"}")
                        .unwrap();
                    let c = s.claim_supervisor_read_reply(&f).unwrap();
                    s.record_supervisor_read_reply_written(c).unwrap();
                }
                SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(_)) => {
                    phases.push("completed")
                }
                other => panic!("unexpected {other:?}"),
            }
        }
    }
    assert_eq!(phases, ["started", "requested", "completed"]);
    let declarations: Value = serde_json::from_str(include_str!(
        "fixtures/codex-supervisor-reads-v1/upstream-declarations.json"
    ))
    .unwrap();
    assert!(declarations
        .to_string()
        .contains("thread/start.dynamicTools"));
    let request_schema: Value = serde_json::from_str(include_str!(
        "fixtures/codex-supervisor-reads-v1/DynamicToolCallParams.json"
    ))
    .unwrap();
    let response_schema: Value = serde_json::from_str(include_str!(
        "fixtures/codex-supervisor-reads-v1/DynamicToolCallResponse.json"
    ))
    .unwrap();
    assert!(request_schema["properties"].get("callId").is_some());
    assert!(response_schema["properties"].get("contentItems").is_some());
}

#[test]
fn retained_parallel_transcript_accepts_two_original_replies_before_reversed_completions() {
    let mut s = running();
    let mut replies = Vec::new();
    let mut completed = Vec::new();
    for line in
        include_str!("fixtures/codex-supervisor-reads-v1/synthetic-two-requests.jsonl").lines()
    {
        for event in s.receive(line.as_bytes()).unwrap() {
            match event {
                SessionEvent::SupervisorRead(SupervisorReadEvent::Requested(r)) => {
                    let f = s
                        .prepare_supervisor_read_reply(&r, "{\"fixture\":\"synthetic only\"}")
                        .unwrap();
                    let c = s.claim_supervisor_read_reply(&f).unwrap();
                    s.record_supervisor_read_reply_written(c).unwrap();
                    replies.push(r.call().call_id().to_string());
                }
                SessionEvent::SupervisorRead(SupervisorReadEvent::Completed(c)) => {
                    assert_eq!(replies.len(), 2);
                    completed.push(c.call_id().to_string());
                }
                SessionEvent::SupervisorRead(SupervisorReadEvent::Started(_)) => {}
                other => panic!("{other:?}"),
            }
        }
    }
    assert_eq!(replies, ["fixture-read", "fixture-read-2"]);
    assert_eq!(completed, ["fixture-read-2", "fixture-read"]);
}
