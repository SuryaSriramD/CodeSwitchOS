//! Authored transcripts through the real pinned session parser, never runtime qualification.
use codeswitch_providers::{session::*, ProviderKind, RequestId};
use serde_json::{json, Value};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const MESSAGE: &str = "22222222-2222-4222-8222-222222222222";
const OTHER_MESSAGE: &str = "33333333-3333-4333-8333-333333333333";

fn profile(provider: ProviderKind) -> SessionProfile {
    SessionProfile::new(
        provider,
        if provider == ProviderKind::Codex {
            "0.153.4"
        } else {
            "2.1.232"
        }
        .into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
}
fn binding(action: &str) -> TurnBinding {
    TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: format!("run-{action}"),
        action_id: action.into(),
        dispatch_id: format!("dispatch-{action}"),
        authority_digest: "a".repeat(64),
    }
}
fn intent(provider: ProviderKind, action: &str) -> TurnIntent {
    TurnIntent::new(
        binding(action),
        &profile(provider),
        "Exact context 🦀".into(),
        if action == "a" {
            MESSAGE
        } else {
            OTHER_MESSAGE
        }
        .into(),
    )
    .unwrap()
}
fn wire(frame: &OutboundFrame) -> Value {
    serde_json::from_slice(frame.bytes()).unwrap()
}
fn rx(s: &mut CodexSession, v: Value) -> Vec<SessionEvent> {
    s.receive(&serde_json::to_vec(&v).unwrap()).unwrap()
}
fn thread_response(request: u64, native: &str) -> Value {
    json!({"id":request,"result":{"thread":{"id":native},"cwd":"/tmp/managed","model":"fixture-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}})
}
fn ready() -> CodexSession {
    let mut s = CodexSession::new(profile(ProviderKind::Codex)).unwrap();
    assert_eq!(wire(&s.initialize("0.1.0").unwrap())["id"], 0);
    assert!(s.open_session(None).is_err());
    assert!(matches!(
        rx(
            &mut s,
            json!({"id":0,"result":{"userAgent":"codex fixture"}})
        )[0],
        SessionEvent::Initialized
    ));
    assert_eq!(
        wire(&s.initialized_notification().unwrap())["method"],
        "initialized"
    );
    assert!(s.initialized_notification().is_err());
    let open = s.open_session(None).unwrap();
    assert_eq!(wire(&open)["params"]["sandbox"], "read-only");
    rx(&mut s, thread_response(1, SESSION));
    s
}
fn running() -> CodexSession {
    let mut s = ready();
    s.start_turn(intent(ProviderKind::Codex, "a")).unwrap();
    rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    s
}

fn request() -> Value {
    json!({"id":"input-1","method":"item/tool/requestUserInput","params":{"threadId":SESSION,"turnId":"native-a","itemId":"question-item","isBlocking":true,"autoResolutionMs":null,"questions":[{"id":"design","header":"Storage","question":"Which persistence boundary should be retained?","isOther":false,"isSecret":false,"options":[{"label":"Current scope","description":"Keep the approved scope."},{"label":"Ask the User","description":"Escalate the change."}]}]}})
}
fn observe(value: Value) -> SessionInputRequest {
    let mut s = running();
    let mut events = rx(&mut s, value);
    match events.remove(0) {
        SessionEvent::InputRequested(r) => r,
        _ => panic!("expected typed input request"),
    }
}
#[test]
fn actual_correlated_input_request_preserves_order_flags_identity_without_reply_builder() {
    let original = profile(ProviderKind::Codex).digest();
    let r = observe(request());
    assert_eq!(r.binding(), &binding("a"));
    assert_eq!(r.request_id(), &RequestId::Text("input-1".into()));
    assert_eq!(r.native_session_id(), SESSION);
    assert_eq!(r.native_turn_id(), "native-a");
    assert_eq!(r.item_id(), "question-item");
    assert!(r.is_blocking());
    assert_eq!(r.auto_resolution_ms(), None);
    assert_eq!(
        r.questions()[0].options.as_ref().unwrap()[1].label,
        "Ask the User"
    );
    assert_eq!(original, profile(ProviderKind::Codex).digest());
    let mut absent = request();
    absent["params"]
        .as_object_mut()
        .unwrap()
        .remove("isBlocking");
    assert!(observe(absent).is_blocking());
    let mut nonblocking = request();
    nonblocking["id"] = json!(9007199254740993_i64);
    nonblocking["params"]["isBlocking"] = json!(false);
    nonblocking["params"]["autoResolutionMs"] = json!(250);
    let r = observe(nonblocking);
    assert_eq!(r.request_id(), &RequestId::Number(9007199254740993));
    assert!(!r.is_blocking());
    assert_eq!(r.auto_resolution_ms(), Some(250));
}
#[test]
fn question_spoof_cross_turn_duplicate_request_and_unknown_fields_are_rejected() {
    for edit in [0, 1, 2, 3, 4] {
        let mut s = running();
        let mut r = request();
        match edit {
            0 => r["params"]["threadId"] = json!("other"),
            1 => r["params"]["turnId"] = json!("other"),
            2 => r["params"]["authority"] = json!("User"),
            3 => r["params"]["questions"][0]["instruction"] = json!(true),
            _ => r["params"]["isBlocking"] = json!("true"),
        }
        assert!(s.receive(&serde_json::to_vec(&r).unwrap()).is_err());
    }
    let mut s = running();
    rx(&mut s, request());
    assert!(s.receive(&serde_json::to_vec(&request()).unwrap()).is_err());
    let mut s = running();
    let mut spoof = request();
    spoof["method"] = json!("item/tool/requestUserInput/approved");
    assert!(matches!(
        rx(&mut s, spoof)[0],
        SessionEvent::Unsupported { .. }
    ));
}
#[test]
fn question_field_aggregate_duplicate_key_and_count_limits_fail_closed() {
    for edit in 0..6 {
        let mut s = running();
        let mut r = request();
        match edit {
            0 => r["params"]["questions"][0]["question"] = json!("a".repeat(2049)),
            1 => r["params"]["questions"][0]["id"] = json!(""),
            2 => r["params"]["questions"] = json!([]),
            3 => r["params"]["questions"] = json!(vec![r["params"]["questions"][0].clone(); 4]),
            4 => {
                r["params"]["questions"][0]["options"] =
                    json!(vec![json!({"label":"x","description":"y"}); 9])
            }
            _ => r["params"]["questions"][0]["question"] = json!("bad\0text"),
        }
        assert!(s.receive(&serde_json::to_vec(&r).unwrap()).is_err());
    }
    let raw = serde_json::to_string(&request()).unwrap();
    for (from, to) in [
        (
            "\"isBlocking\":true",
            "\"isBlocking\":true,\"isBlocking\":false",
        ),
        (
            "\"header\":\"Storage\"",
            "\"header\":\"Storage\",\"he\\u0061der\":\"Other\"",
        ),
        ("\"id\":\"input-1\"", "\"id\":\"input-1\",\"id\":2"),
    ] {
        let mut s = running();
        let duplicate = raw.replace(from, to);
        assert_ne!(duplicate, raw);
        assert!(s.receive(duplicate.as_bytes()).is_err());
    }
    let mut s = running();
    let mut r = request();
    let q = r["params"]["questions"][0].clone();
    r["params"]["questions"] = json!([q.clone(), q]);
    assert!(s.receive(&serde_json::to_vec(&r).unwrap()).is_err());
    let mut s = running();
    let padded = format!("{}{}", raw, " ".repeat(32768));
    assert!(s.receive(padded.as_bytes()).is_err());
}
#[test]
fn native_resolution_is_only_cleanup_and_stop_prevents_another_request() {
    let mut s = running();
    let events = rx(&mut s, request());
    let SessionEvent::InputRequested(r) = &events[0] else {
        panic!()
    };
    let digest = r.request_digest().to_owned();
    s.interrupt(&binding("a")).unwrap();
    let events = rx(
        &mut s,
        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":"input-1"}}),
    );
    assert!(
        matches!(&events[0],SessionEvent::InputRequestResolved{binding:b,request_id:RequestId::Text(id),request_digest} if b==&binding("a") && id=="input-1" && request_digest==&digest)
    );
    let mut next = request();
    next["id"] = json!("input-2");
    assert!(s.receive(&serde_json::to_vec(&next).unwrap()).is_err());
}
#[test]
fn pinned_input_fixture_is_an_actual_session_event_and_keeps_profile_wire_unchanged() {
    let v: Value = serde_json::from_str(include_str!(
        "fixtures/codex-worker-input-v1/upstream-declarations.json"
    ))
    .unwrap();
    assert_eq!(v["method"], "item/tool/requestUserInput");
    let mut s = running();
    for line in include_str!("fixtures/codex-worker-input-v1/synthetic-session.jsonl").lines() {
        assert!(matches!(
            s.receive(line.as_bytes()).unwrap()[0],
            SessionEvent::InputRequested(_)
        ));
    }
    let mut p = ready();
    let start = wire(&p.start_turn(intent(ProviderKind::Codex, "a")).unwrap());
    assert!(start["params"].get("dynamicTools").is_none());
    assert_eq!(start["params"]["approvalPolicy"], "untrusted");
}

#[test]
fn outstanding_request_bound_and_late_clear_preserve_original_identity_only() {
    let mut session = running();
    let mut original = Vec::new();
    for n in 0..8 {
        let mut value = request();
        value["id"] = json!(format!("input-{n}"));
        let events = rx(&mut session, value);
        let SessionEvent::InputRequested(observed) = &events[0] else {
            panic!()
        };
        original.push(observed.request_digest().to_owned());
    }
    let mut ninth = request();
    ninth["id"] = json!("input-8");
    assert!(session
        .receive(&serde_json::to_vec(&ninth).unwrap())
        .is_err());
    // A separate healthy session demonstrates that native cleanup can release
    // one bounded observation slot, without a reply operation or new turn.
    let mut session = running();
    let first = rx(&mut session, request());
    let SessionEvent::InputRequested(first) = &first[0] else {
        panic!()
    };
    let clear = rx(
        &mut session,
        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":"input-1"}}),
    );
    assert!(
        matches!(&clear[0], SessionEvent::InputRequestResolved { binding: original_binding, request_digest, .. }
        if original_binding == first.binding() && request_digest == first.request_digest())
    );
    // Reusing the resolved original ID still fails; cleanup is not replay authority.
    assert!(session
        .receive(&serde_json::to_vec(&request()).unwrap())
        .is_err());
    assert_eq!(original.len(), 8);
}
