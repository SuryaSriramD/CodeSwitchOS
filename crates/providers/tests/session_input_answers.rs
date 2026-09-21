//! Synthetic pinned transcripts exercise the original protocol owner only.
//! These tests provide no runtime qualification, admission or execution proof.
use codeswitch_providers::{session::*, EventBody, ProviderKind, RequestId};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const MESSAGE: &str = "22222222-2222-4222-8222-222222222222";

fn legacy(provider: ProviderKind) -> SessionProfile {
    SessionProfile::new(
        provider,
        match provider {
            ProviderKind::Codex => "0.153.4",
            ProviderKind::Claude => "2.1.232",
        }
        .into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap()
}
fn profile() -> SessionProfile {
    legacy(ProviderKind::Codex)
        .with_codex_worker_input_answers_v1()
        .unwrap()
}
fn binding() -> TurnBinding {
    TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: "run-a".into(),
        action_id: "a".into(),
        dispatch_id: "dispatch-a".into(),
        authority_digest: "a".repeat(64),
    }
}
fn wire(frame: &OutboundFrame) -> Value {
    serde_json::from_slice(frame.bytes()).unwrap()
}
fn rx(session: &mut CodexSession, value: Value) -> Vec<SessionEvent> {
    session
        .receive(&serde_json::to_vec(&value).unwrap())
        .unwrap()
}
fn initialized(p: SessionProfile) -> CodexSession {
    let mut session = CodexSession::new(p).unwrap();
    session.initialize("0.1.0").unwrap();
    rx(
        &mut session,
        json!({"id":0,"result":{"userAgent":"synthetic fixture"}}),
    );
    session.initialized_notification().unwrap();
    session
}
fn running_profile(p: SessionProfile) -> CodexSession {
    let mut session = initialized(p.clone());
    session.open_session(None).unwrap();
    rx(
        &mut session,
        json!({"id":1,"result":{"thread":{"id":SESSION},"cwd":"/tmp/managed","model":"fixture-model","modelProvider":"openai","sandbox":{"type":"readOnly","networkAccess":false},"approvalPolicy":"untrusted","approvalsReviewer":"user"}}),
    );
    let frame = session
        .start_turn(
            TurnIntent::new(
                binding(),
                &p,
                "Original admitted input".into(),
                MESSAGE.into(),
            )
            .unwrap(),
        )
        .unwrap();
    assert_eq!(frame.operation(), OutboundOperation::StartTurn);
    rx(
        &mut session,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    session
}
fn running() -> CodexSession {
    running_profile(profile())
}
fn request(id: Value) -> Value {
    json!({"id":id,"method":"item/tool/requestUserInput","params":{"threadId":SESSION,"turnId":"native-a","itemId":"question-item","isBlocking":true,"autoResolutionMs":null,"questions":[{"id":"design","header":"Storage","question":"Which persistence boundary should be retained?","isOther":false,"isSecret":false,"options":[{"label":"Current scope","description":"Keep the approved scope."},{"label":"Ask the User","description":"Escalate the change."}]}]}})
}
fn observe(session: &mut CodexSession, value: Value) -> SessionInputRequest {
    match rx(session, value).remove(0) {
        SessionEvent::InputRequested(request) => request,
        _ => panic!("expected typed original input request"),
    }
}
fn answers() -> InputAnswers {
    BTreeMap::from([("design".into(), vec!["Current scope".into()])])
}
fn resolve(session: &mut CodexSession, id: Value) {
    let events = rx(
        session,
        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":id}}),
    );
    assert!(matches!(
        events[0],
        SessionEvent::InputRequestResolved { .. }
    ));
}

#[test]
fn input_answer_profile_is_explicit_digest_changing_and_legacy_wire_is_unchanged() {
    let old = legacy(ProviderKind::Codex);
    let expected = format!(
        r#"{{"provider":"codex","runtime_version":"0.153.4","configuration_digest":"{}","cwd":"/tmp/managed","model":"fixture-model","access":"ReadOnly"}}"#,
        "c".repeat(64)
    );
    assert_eq!(serde_json::to_string(&old).unwrap(), expected);
    assert!(!old.has_codex_worker_input_answers_v1());
    assert_ne!(old.digest(), profile().digest());
    let mut old_session = CodexSession::new(old).unwrap();
    let mut new_session = CodexSession::new(profile()).unwrap();
    let old_init = wire(&old_session.initialize("0.1.0").unwrap());
    let mut new_init = wire(&new_session.initialize("0.1.0").unwrap());
    assert_eq!(new_init["params"]["capabilities"]["experimentalApi"], true);
    new_init["params"]["capabilities"]["experimentalApi"] = json!(false);
    assert_eq!(old_init, new_init);
    assert!(legacy(ProviderKind::Claude)
        .with_codex_worker_input_answers_v1()
        .is_err());
    assert!(profile().with_codex_supervisor_reads_v1().is_err());
    assert!(legacy(ProviderKind::Codex)
        .with_codex_supervisor_reads_v1()
        .unwrap()
        .with_codex_worker_input_answers_v1()
        .is_err());
    let mut old_running = running_profile(legacy(ProviderKind::Codex));
    let original = observe(&mut old_running, request(json!("same-id")));
    assert!(old_running.inspect_input_request(&original).is_err());
    assert!(old_running
        .prepare_input_reply(&original, &answers())
        .is_err());
}

#[test]
fn input_answer_opt_in_cannot_resume_an_existing_native_session() {
    let mut session = initialized(profile());
    assert_eq!(
        session.open_session(Some(SESSION)).unwrap_err(),
        SessionError::UnsupportedProfile
    );
    assert_eq!(
        wire(&session.open_session(None).unwrap())["method"],
        "thread/start"
    );
    let mut legacy = initialized(legacy(ProviderKind::Codex));
    assert_eq!(
        wire(&legacy.open_session(Some(SESSION)).unwrap())["method"],
        "thread/resume"
    );
}

#[test]
fn input_answer_preserves_original_typed_rpc_id_and_same_turn_progress() {
    for id in [json!("9007199254740993"), json!(9007199254740993_i64)] {
        let mut session = running();
        let original = observe(&mut session, request(id.clone()));
        let token = session.inspect_input_request(&original).unwrap();
        let frame = session.prepare_input_reply(&original, &answers()).unwrap();
        assert_eq!(
            wire(&frame),
            json!({"id":id,"result":{"answers":{"design":{"answers":["Current scope"]}}}})
        );
        assert_eq!(frame.operation(), OutboundOperation::InputReply);
        assert_eq!(frame.binding(), Some(&binding()));
        assert!(frame.input_digest().is_none());
        assert!(frame.profile().is_none());
        assert!(token.matches_reply(frame.input_reply().unwrap()));
        assert_eq!(
            frame.input_reply().unwrap().profile_digest(),
            profile().digest()
        );
        assert_eq!(
            frame.input_reply().unwrap().answer_digest(),
            input_answers_digest(&original, &answers()).unwrap()
        );
        let claim = session.claim_input_reply(&frame).unwrap();
        session.validate_input_reply_write(&claim).unwrap();
        session.record_input_reply_written(claim).unwrap();
        assert_eq!(session.active_binding(), Some(&binding()));
        let events = rx(
            &mut session,
            json!({"method":"item/agentMessage/delta","params":{"threadId":SESSION,"turnId":"native-a","itemId":"text","delta":"Continued on the original turn"}}),
        );
        assert!(events.iter().any(|event| matches!(event, SessionEvent::Observed {binding:b,event} if b == &binding() && matches!(&event.body, EventBody::TextDelta{text} if text == "Continued on the original turn"))));
        resolve(&mut session, id);
        assert!(session.validate_input_request_current(&token).is_err());
    }
}

#[test]
fn input_answer_is_single_prepare_single_claim_even_if_claim_is_dropped() {
    let mut session = running();
    let original = observe(&mut session, request(json!("once")));
    let frame = session.prepare_input_reply(&original, &answers()).unwrap();
    assert!(session.prepare_input_reply(&original, &answers()).is_err());
    let claim = session.claim_input_reply(&frame).unwrap();
    assert!(session.claim_input_reply(&frame).is_err());
    drop(claim);
    assert!(session.claim_input_reply(&frame).is_err());
    assert!(session.prepare_input_reply(&original, &answers()).is_err());
}

#[test]
fn input_answer_token_frame_and_claim_cannot_cross_identical_protocol_owners() {
    let mut first = running();
    let mut second = running();
    let a = observe(&mut first, request(json!("same")));
    let b = observe(&mut second, request(json!("same")));
    assert_eq!(a, b); // Immutable observed data can match; local owner identity cannot.
    let token = first.inspect_input_request(&a).unwrap();
    assert!(second.validate_input_request_current(&token).is_err());
    let frame = first.prepare_input_reply(&a, &answers()).unwrap();
    let second_frame = second.prepare_input_reply(&b, &answers()).unwrap();
    assert_eq!(frame.bytes(), second_frame.bytes());
    assert!(!token.matches_reply(second_frame.input_reply().unwrap()));
    assert!(second.validate_input_reply_current(&frame).is_err());
    assert!(second.claim_input_reply(&frame).is_err());
    let claim = first.claim_input_reply(&frame).unwrap();
    assert!(second.validate_input_reply_write(&claim).is_err());
    assert!(second.record_input_reply_written(claim).is_err());
    assert!(first.claim_input_reply(&frame).is_err());
    let second_claim = second.claim_input_reply(&second_frame).unwrap();
    second.record_input_reply_written(second_claim).unwrap();
}

#[test]
fn input_answer_requires_every_original_question_and_exact_fixed_option_labels() {
    let mut session = running();
    let mut value = request(json!("two"));
    let mut second = value["params"]["questions"][0].clone();
    second["id"] = json!("another");
    value["params"]["questions"]
        .as_array_mut()
        .unwrap()
        .push(second);
    let original = observe(&mut session, value);
    let valid = BTreeMap::from([
        ("design".into(), vec!["Current scope".into()]),
        ("another".into(), vec!["Ask the User".into()]),
    ]);
    validate_input_answers(&original, &valid).unwrap();
    assert!(validate_input_answers(&original, &answers()).is_err());
    for changed in 0..8 {
        let mut invalid = valid.clone();
        match changed {
            0 => {
                invalid.insert("unknown".into(), vec!["Current scope".into()]);
            }
            1 => {
                invalid.remove("design");
                invalid.insert("wrong".into(), vec!["Current scope".into()]);
            }
            2 => {
                invalid.insert("design".into(), vec![]);
            }
            3 => {
                invalid.insert("design".into(), vec!["Current scope".into(); 2]);
            }
            4 => {
                invalid.insert("design".into(), vec!["current scope".into()]);
            }
            5 => {
                invalid.insert("design".into(), vec![" Current scope".into()]);
            }
            6 => {
                invalid.insert("design".into(), vec!["Current\0scope".into()]);
            }
            _ => {
                invalid.insert("design".into(), vec!["   ".into()]);
            }
        }
        assert!(
            validate_input_answers(&original, &invalid).is_err(),
            "case {changed}"
        );
    }
    let frame = session.prepare_input_reply(&original, &valid).unwrap();
    let bytes = std::str::from_utf8(frame.bytes()).unwrap();
    assert!(bytes.find("another").unwrap() < bytes.find("design").unwrap());
}

#[test]
fn input_answer_free_text_and_utf8_encoded_map_limits_are_enforced() {
    for with_options in [true, false] {
        let mut session = running();
        let mut value = request(json!("free"));
        value["params"]["questions"][0]["isOther"] = json!(with_options);
        if !with_options {
            value["params"]["questions"][0]["options"] = Value::Null;
        }
        let original = observe(&mut session, value);
        let mut map = BTreeMap::from([("design".into(), vec!["🦀".repeat(512)])]);
        validate_input_answers(&original, &map).unwrap();
        map.get_mut("design").unwrap()[0].push('a');
        assert!(validate_input_answers(&original, &map).is_err());
        map.insert("design".into(), (0..8).map(|n| n.to_string()).collect());
        validate_input_answers(&original, &map).unwrap();
        map.get_mut("design").unwrap().push("9".into());
        assert!(validate_input_answers(&original, &map).is_err());
        // Each value is individually valid; the complete map exceeds 8192 bytes.
        map.insert(
            "design".into(),
            (0..4).map(|n| format!("{n}{}", "x".repeat(2047))).collect(),
        );
        assert!(validate_input_answers(&original, &map).is_err());
        // Escaping, not just raw text length, participates in the encoded cap.
        map.insert(
            "design".into(),
            (0..5)
                .map(|n| format!("{n}{}", "\n".repeat(1023)))
                .collect(),
        );
        assert!(validate_input_answers(&original, &map).is_err());
    }
}

#[test]
fn input_answer_secret_and_ambiguous_option_labels_remain_observable_but_unanswerable() {
    for secret in [true, false] {
        let mut session = running();
        let mut value = request(json!("unsupported"));
        if secret {
            value["params"]["questions"][0]["isSecret"] = json!(true);
        } else {
            value["params"]["questions"][0]["options"][1]["label"] = json!("Current scope");
        }
        let original = observe(&mut session, value);
        assert!(session.inspect_input_request(&original).is_err());
        assert!(session.prepare_input_reply(&original, &answers()).is_err());
    }
}

#[test]
fn input_answer_resolution_stop_completion_and_fence_prevent_new_bytes_but_allow_exact_late_fact() {
    for lifecycle in 0..4 {
        let mut session = running();
        let original = observe(&mut session, request(json!("late")));
        let token = session.inspect_input_request(&original).unwrap();
        let frame = session.prepare_input_reply(&original, &answers()).unwrap();
        let claim = session.claim_input_reply(&frame).unwrap();
        match lifecycle {
            0 => resolve(&mut session, json!("late")),
            1 => {
                session.interrupt(&binding()).unwrap();
            }
            2 => {
                rx(
                    &mut session,
                    json!({"method":"turn/completed","params":{"threadId":SESSION,"turn":{"id":"native-a","status":"completed"}}}),
                );
            }
            _ => session.fence(),
        }
        assert!(session.validate_input_request_current(&token).is_err());
        assert!(session.validate_input_reply_write(&claim).is_err());
        session.record_input_reply_written(claim).unwrap();
        assert!(session.validate_input_reply_current(&frame).is_err());
        assert!(session.claim_input_reply(&frame).is_err());
    }
}

#[test]
fn input_answer_closed_item_refuses_reply_without_clearing_other_request_identity() {
    let mut session = running();
    rx(
        &mut session,
        json!({"method":"item/started","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":"question-item","type":"agentMessage","text":""}}}),
    );
    let first = observe(&mut session, request(json!("first")));
    let mut second_wire = request(json!(7));
    second_wire["params"]["itemId"] = json!("another-item");
    let second = observe(&mut session, second_wire);
    let first_token = session.inspect_input_request(&first).unwrap();
    let second_token = session.inspect_input_request(&second).unwrap();
    rx(
        &mut session,
        json!({"method":"item/completed","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":"question-item","type":"agentMessage","text":""}}}),
    );
    assert!(session
        .validate_input_request_current(&first_token)
        .is_err());
    session
        .validate_input_request_current(&second_token)
        .unwrap();
    assert_eq!(second.request_id(), &RequestId::Number(7));
    let frame = session.prepare_input_reply(&second, &answers()).unwrap();
    let claim = session.claim_input_reply(&frame).unwrap();
    session.record_input_reply_written(claim).unwrap();
    assert_ne!(
        input_answers_digest(&first, &answers()).unwrap(),
        input_answers_digest(&second, &answers()).unwrap()
    );
}
