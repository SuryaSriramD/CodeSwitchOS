use codeswitch_providers::{session::*, EventBody, ProviderKind, RequestId};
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
fn item(s: &mut CodexSession, name: &str, kind: &str) {
    rx(
        s,
        json!({"method":"item/started","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":name,"type":kind,"command":"echo fixture","cwd":"/tmp/managed","changes":[{"path":"/tmp/managed/a.txt","kind":{"type":"add"},"diff":"+fixture"}]}}}),
    );
}
fn approval(s: &mut CodexSession, request: i64, extra: Value) -> SessionApproval {
    let mut params = json!({"threadId":SESSION,"turnId":"native-a","itemId":"item-a","startedAtMs":100,"command":"echo fixture","cwd":"/tmp/managed"});
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let events = rx(
        s,
        json!({"id":request,"method":"item/commandExecution/requestApproval","params":params}),
    );
    match events.into_iter().next().unwrap() {
        SessionEvent::ApprovalRequested(a) => a,
        _ => panic!("approval expected"),
    }
}

#[test]
fn command_and_file_grant_or_policy_amendments_never_support_accept_once() {
    for method in [
        "item/commandExecution/requestApproval",
        "item/fileChange/requestApproval",
    ] {
        for field in [
            "networkApprovalContext",
            "proposedExecpolicyAmendment",
            "proposedNetworkPolicyAmendments",
            "grantRoot",
            "environmentId",
        ] {
            let mut session = running();
            item(
                &mut session,
                "item-a",
                if method.contains("commandExecution") {
                    "commandExecution"
                } else {
                    "fileChange"
                },
            );
            let mut params =
                json!({"threadId":SESSION,"turnId":"native-a","itemId":"item-a","startedAtMs":100});
            params[field] = json!({"synthetic":"unsupported permission expansion"});
            let mut events = rx(
                &mut session,
                json!({"id":900,"method":method,"params":params}),
            );
            let SessionEvent::ApprovalRequested(request) = events.remove(0) else {
                panic!();
            };
            assert!(!request.accept_once_supported, "{method} {field}");
            assert!(session
                .prepare_approval_reply(&request, ApprovalChoice::AcceptOnce)
                .is_err());
            assert!(session
                .prepare_approval_reply(&request, ApprovalChoice::Decline)
                .is_ok());
        }
    }
}
fn complete(s: &mut CodexSession, turn: &str) {
    rx(
        s,
        json!({"method":"turn/completed","params":{"threadId":SESSION,"turn":{"id":turn,"status":"completed"}}}),
    );
}

#[test]
fn codex_inference_is_only_explicit_turn_intent_and_acceptance_is_correlated_response() {
    let mut s = ready();
    let frame = s.start_turn(intent(ProviderKind::Codex, "a")).unwrap();
    assert_eq!(wire(&frame)["method"], "turn/start");
    assert_eq!(wire(&frame)["params"]["approvalPolicy"], "untrusted");
    assert_eq!(wire(&frame)["params"]["approvalsReviewer"], "user");
    assert_eq!(
        wire(&frame)["params"]["sandboxPolicy"],
        json!({"type":"readOnly","networkAccess":false})
    );
    assert_eq!(frame.binding(), Some(&binding("a")));
    let sealed_profile = frame.profile().expect("turn profile");
    assert_eq!(sealed_profile, &profile(ProviderKind::Codex));
    assert_eq!(sealed_profile.cwd(), std::path::Path::new("/tmp/managed"));
    assert_eq!(sealed_profile.access(), SessionAccess::ReadOnly);
    assert_eq!(
        wire(&frame)["params"]["cwd"],
        sealed_profile.cwd().to_str().unwrap()
    );
    assert_eq!(
        frame.profile_digest(),
        Some(profile(ProviderKind::Codex).digest().as_str())
    );
    assert_eq!(
        frame.input_digest(),
        Some(intent(ProviderKind::Codex, "a").input_digest())
    );
    assert!(s.start_turn(intent(ProviderKind::Codex, "b")).is_err());
    let started = rx(
        &mut s,
        json!({"method":"turn/started","params":{"threadId":SESSION,"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    assert!(started
        .iter()
        .all(|event| !matches!(event, SessionEvent::ProviderAccepted { .. })));
    let accepted = rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    assert!(
        matches!(&accepted[0],SessionEvent::ProviderAccepted {binding:b,native_turn_id,..} if b==&binding("a") && native_turn_id=="native-a")
    );
    complete(&mut s, "native-a");
    assert!(s.start_turn(intent(ProviderKind::Codex, "a")).is_err());
    assert!(s.start_turn(intent(ProviderKind::Codex, "b")).is_ok());
}

#[test]
fn codex_complete_before_response_still_binds_acceptance_to_original_action() {
    let mut s = ready();
    s.start_turn(intent(ProviderKind::Codex, "a")).unwrap();
    complete(&mut s, "native-a");
    assert!(s.start_turn(intent(ProviderKind::Codex, "b")).is_err());
    let e = rx(
        &mut s,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    assert!(matches!(&e[0],SessionEvent::ProviderAccepted {binding:b,..} if b==&binding("a")));
    assert!(s.start_turn(intent(ProviderKind::Codex, "b")).is_ok());
}

#[test]
fn codex_duplicate_response_and_wrong_native_session_fence_the_instance() {
    let mut s = running();
    assert_eq!(
        s.receive(br#"{"id":2,"result":{"turn":{"id":"native-a"}}}"#)
            .unwrap_err(),
        SessionError::RequestIdentity
    );
    assert_eq!(
        s.start_turn(intent(ProviderKind::Codex, "b")).unwrap_err(),
        SessionError::Fenced
    );
    let mut s = running();
    assert_eq!(s.receive(br#"{"method":"item/agentMessage/delta","params":{"threadId":"other","turnId":"native-a","itemId":"text","delta":"unexpected"}}"#).unwrap_err(),SessionError::BindingMismatch);
}

#[test]
fn codex_approvals_bind_full_callback_and_item_and_cannot_expand_scope() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let a = approval(&mut s, 40, json!({"approvalId":"callback-1"}));
    assert!(a.accept_once_supported);
    assert_eq!(a.item_digest.len(), 64);
    assert_eq!(a.callback_id.as_deref(), Some("callback-1"));
    let mut changed = a.clone();
    changed.binding.core_generation = 2;
    assert_eq!(
        s.answer_approval(&changed, ApprovalChoice::AcceptOnce)
            .unwrap_err(),
        SessionError::InvalidApproval
    );
    let answer = s.answer_approval(&a, ApprovalChoice::AcceptOnce).unwrap();
    assert_eq!(
        wire(&answer),
        json!({"id":40,"result":{"decision":"accept"}})
    );
    assert_eq!(
        s.answer_approval(&a, ApprovalChoice::AcceptOnce)
            .unwrap_err(),
        SessionError::InvalidApproval
    );
    let network = approval(
        &mut s,
        41,
        json!({"networkApprovalContext":{"host":"example.com","protocol":"https"}}),
    );
    assert_eq!(network.kind, ApprovalKind::Network);
    assert!(!network.accept_once_supported);
    assert!(s
        .answer_approval(&network, ApprovalChoice::AcceptOnce)
        .is_err());
    assert_eq!(
        wire(
            &s.answer_approval(&network, ApprovalChoice::Decline)
                .unwrap()
        )["result"]["decision"],
        "decline"
    );
}

#[test]
fn codex_approval_identity_reuse_is_fatal_and_unknown_fields_prevent_accept() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let a = approval(
        &mut s,
        40,
        json!({"additionalPermissions":{"filesystem":{"write":["/"]}}}),
    );
    assert!(!a.accept_once_supported);
    assert!(s.answer_approval(&a, ApprovalChoice::AcceptOnce).is_err());
    let bytes = serde_json::to_vec(
        &json!({"id":40,"method":"item/commandExecution/requestApproval","params":{}}),
    )
    .unwrap();
    assert_eq!(
        s.receive(&bytes).unwrap_err(),
        SessionError::RequestIdentity
    );
}

#[test]
fn codex_resolutions_after_completion_keep_original_binding_and_late_answers_fail() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let a = approval(&mut s, 40, json!({}));
    complete(&mut s, "native-a");
    assert!(s.answer_approval(&a, ApprovalChoice::AcceptOnce).is_err());
    s.start_turn(intent(ProviderKind::Codex, "b")).unwrap();
    let events = rx(
        &mut s,
        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":40}}),
    );
    assert!(
        matches!(&events[0],SessionEvent::ApprovalResolved {binding:b,request_id:RequestId::Number(40)} if b==&binding("a"))
    );
}

#[test]
fn codex_file_approvals_include_exact_diff_and_item_completion_revokes_request() {
    let mut s = running();
    item(&mut s, "file-a", "fileChange");
    let events = rx(
        &mut s,
        json!({"id":"file-request","method":"item/fileChange/requestApproval","params":{"threadId":SESSION,"turnId":"native-a","itemId":"file-a","startedAtMs":10}}),
    );
    let a = match &events[0] {
        SessionEvent::ApprovalRequested(a) => a,
        _ => panic!(),
    };
    assert_eq!(a.file_changes[0].diff, "+fixture");
    let mut changed = a.clone();
    changed.file_changes[0].diff = "+different".into();
    assert!(s
        .prepare_approval_reply(&changed, ApprovalChoice::AcceptOnce)
        .is_err());
    let reply = s
        .prepare_approval_reply(a, ApprovalChoice::AcceptOnce)
        .unwrap();
    assert_eq!(
        wire(&reply),
        json!({"id":"file-request","result":{"decision":"accept"}})
    );
    assert_eq!(
        reply.approval_reply().unwrap().request().file_changes,
        a.file_changes
    );
    let claim = s.claim_approval_reply(&reply).unwrap();
    s.validate_approval_reply_write(&claim, &reply).unwrap();
    rx(
        &mut s,
        json!({"method":"item/completed","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":"file-a","type":"fileChange","status":"completed"}}}),
    );
    assert!(s.answer_approval(a, ApprovalChoice::AcceptOnce).is_err());
    assert!(s.validate_approval_reply_write(&claim, &reply).is_err());
    s.record_approval_reply_written(claim, &reply).unwrap();
}

#[test]
fn codex_unknown_requests_and_interrupt_never_become_success_or_new_authority() {
    let mut s = running();
    let events = rx(
        &mut s,
        json!({"id":77,"method":"item/permissions/requestApproval","params":{"credential":"never-retained"}}),
    );
    assert!(
        matches!(&events[0],SessionEvent::Unsupported {event_type,request_id:Some(RequestId::Number(77))} if event_type=="item/permissions/requestApproval")
    );
    assert_eq!(
        s.interrupt(&binding("a")).unwrap_err(),
        SessionError::Fenced
    );
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let a = approval(&mut s, 40, json!({}));
    let frame = s.interrupt(&binding("a")).unwrap();
    assert_eq!(wire(&frame)["params"]["turnId"], "native-a");
    assert!(s.answer_approval(&a, ApprovalChoice::AcceptOnce).is_err());
    assert!(matches!(
        rx(&mut s, json!({"id":3,"result":{}}))[0],
        SessionEvent::InterruptAccepted { .. }
    ));
    assert!(s.active_binding().is_some());
}

#[test]
fn codex_resume_requires_exact_selected_session_and_rechecks_effective_settings() {
    for mismatch in ["thread", "model", "approval"] {
        let mut s = CodexSession::new(profile(ProviderKind::Codex)).unwrap();
        s.initialize("0.1.0").unwrap();
        rx(&mut s, json!({"id":0,"result":{"userAgent":"fixture"}}));
        s.initialized_notification().unwrap();
        let frame = s.open_session(Some(SESSION)).unwrap();
        assert_eq!(wire(&frame)["params"]["excludeTurns"], true);
        let mut response = thread_response(1, SESSION);
        match mismatch {
            "thread" => response["result"]["thread"]["id"] = json!("other"),
            "model" => response["result"]["model"] = json!("other"),
            _ => response["result"]["approvalPolicy"] = json!("never"),
        }
        assert!(s.receive(&serde_json::to_vec(&response).unwrap()).is_err());
    }
}

fn claude_initialized() -> ClaudeSession {
    let mut s = ClaudeSession::new(profile(ProviderKind::Claude), SESSION.into(), false).unwrap();
    s.start_turn(intent(ProviderKind::Claude, "a")).unwrap();
    s.receive(&serde_json::to_vec(&json!({"type":"system","subtype":"init","session_id":SESSION,"claude_code_version":"2.1.232","model":"fixture-model","cwd":"/tmp/managed","permissionMode":"dontAsk"})).unwrap()).unwrap();
    s
}

#[test]
fn claude_exact_replay_proves_receipt_but_does_not_invent_turn_acceptance() {
    let mut s = claude_initialized();
    let v = json!({"type":"user","uuid":MESSAGE,"session_id":SESSION,"isReplay":true,"parent_tool_use_id":null,"message":{"role":"user","content":"Exact context 🦀"}});
    let bytes = serde_json::to_vec(&v).unwrap();
    let events = s.receive(&bytes).unwrap();
    assert!(matches!(&events[0],SessionEvent::InputEchoed {binding:b,..} if b==&binding("a")));
    assert!(s.receive(&bytes).unwrap().is_empty());
    let done = json!({"type":"result","session_id":SESSION,"subtype":"success","is_error":false});
    let result = s.receive(&serde_json::to_vec(&done).unwrap()).unwrap();
    assert!(
        matches!(&result[0],SessionEvent::Observed {event,..} if matches!(event.body,EventBody::TurnCompleted {..}) && event.native_turn_id.is_none())
    );
    assert!(s.start_turn(intent(ProviderKind::Claude, "b")).is_ok());
}

#[test]
fn claude_foreign_replay_and_changed_content_and_external_prompts_are_fenced() {
    for variant in 0..3 {
        let mut s = claude_initialized();
        let mut v = json!({"type":"user","uuid":MESSAGE,"session_id":SESSION,"isReplay":true,"message":{"role":"user","content":"Exact context 🦀"}});
        match variant {
            0 => v["uuid"] = json!(OTHER_MESSAGE),
            1 => v["message"]["content"] = json!("different"),
            _ => v["isReplay"] = json!(false),
        }
        assert!(s.receive(&serde_json::to_vec(&v).unwrap()).is_err());
        assert_eq!(
            s.start_turn(intent(ProviderKind::Claude, "b")).unwrap_err(),
            SessionError::Fenced
        );
    }
}

#[test]
fn claude_control_requests_and_stop_have_no_invented_wire_approval() {
    let mut s = claude_initialized();
    let events=s.receive(br#"{"type":"control_request","request_id":"unknown","request":{"subtype":"can_use_tool"}}"#).unwrap();
    assert!(matches!(events[0], SessionEvent::Unsupported { .. }));
    assert!(s.start_turn(intent(ProviderKind::Claude, "b")).is_err());
    let mut s = claude_initialized();
    s.request_runner_stop(&binding("a")).unwrap();
    assert_eq!(
        s.start_turn(intent(ProviderKind::Claude, "b")).unwrap_err(),
        SessionError::Fenced
    );
}

#[test]
fn profile_and_input_are_bounded_exact_and_do_not_admit_new_runtime_versions() {
    assert!(SessionProfile::new(
        ProviderKind::Codex,
        "0.153.5".into(),
        "c".repeat(64),
        "/tmp/x".into(),
        "fixture".into(),
        SessionAccess::ReadOnly
    )
    .is_err());
    assert!(SessionProfile::new(
        ProviderKind::Claude,
        "2.1.232".into(),
        "c".repeat(64),
        "/tmp/x".into(),
        "fixture".into(),
        SessionAccess::WorkspaceWrite
    )
    .is_err());
    assert!(TurnIntent::new(
        binding("a"),
        &profile(ProviderKind::Codex),
        "x".repeat(MAX_INPUT_BYTES + 1),
        MESSAGE.into()
    )
    .is_err());
    let changed = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "d".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap();
    let mut s = ready();
    let changed =
        TurnIntent::new(binding("a"), &changed, "context".into(), MESSAGE.into()).unwrap();
    assert_eq!(
        s.start_turn(changed).unwrap_err(),
        SessionError::BindingMismatch
    );
    let s = ClaudeSession::new(profile(ProviderKind::Claude), SESSION.into(), false).unwrap();
    assert!(!s.arguments().iter().any(|arg| arg == "--bare"
        || arg == "--dangerously-skip-permissions"
        || arg == "--fallback-model"));
}

#[test]
fn malformed_and_oversized_frames_poison_session_without_continuation() {
    for bytes in [
        b"[]".to_vec(),
        b"{broken".to_vec(),
        vec![b'x'; codeswitch_providers::MAX_FRAME_BYTES + 1],
    ] {
        let mut s = running();
        assert!(s.receive(&bytes).is_err());
        assert_eq!(
            s.interrupt(&binding("a")).unwrap_err(),
            SessionError::Fenced
        );
    }
}

#[test]
fn session_core_generation_and_client_message_ids_cannot_be_reused() {
    let mut s = running();
    complete(&mut s, "native-a");
    let reused = TurnIntent::new(
        binding("b"),
        &profile(ProviderKind::Codex),
        "new context".into(),
        MESSAGE.into(),
    )
    .unwrap();
    assert_eq!(
        s.start_turn(reused).unwrap_err(),
        SessionError::RequestIdentity
    );
    let mut changed = binding("b");
    changed.core_generation = 2;
    let changed = TurnIntent::new(
        changed,
        &profile(ProviderKind::Codex),
        "new context".into(),
        OTHER_MESSAGE.into(),
    )
    .unwrap();
    assert_eq!(
        s.start_turn(changed).unwrap_err(),
        SessionError::BindingMismatch
    );
    assert!(s.start_turn(intent(ProviderKind::Codex, "b")).is_ok());
}

#[test]
fn approval_flood_is_bounded_and_cancel_revokes_every_pending_request() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    for i in 0..MAX_APPROVALS_PER_TURN {
        approval(
            &mut s,
            100 + i as i64,
            json!({"approvalId":format!("callback-{i}")}),
        );
    }
    let extra = json!({"id":999,"method":"item/commandExecution/requestApproval","params":{"threadId":SESSION,"turnId":"native-a","itemId":"item-a","startedAtMs":100}});
    assert_eq!(
        s.receive(&serde_json::to_vec(&extra).unwrap()).unwrap_err(),
        SessionError::LimitExceeded
    );
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let first = approval(&mut s, 100, json!({}));
    let second = approval(&mut s, 101, json!({}));
    let cancel = s
        .prepare_approval_reply(&first, ApprovalChoice::Cancel)
        .unwrap();
    // Preparation alone neither consumes its callback nor interrupts the turn.
    s.validate_approval_reply_current(&cancel).unwrap();
    let other = s
        .prepare_approval_reply(&second, ApprovalChoice::AcceptOnce)
        .unwrap();
    let claim = s.claim_approval_reply(&cancel).unwrap();
    s.validate_approval_reply_write(&claim, &cancel).unwrap();
    s.record_approval_reply_written(claim, &cancel).unwrap();
    assert!(s.validate_approval_reply_current(&other).is_err());
    assert_eq!(
        s.answer_approval(&second, ApprovalChoice::AcceptOnce)
            .unwrap_err(),
        SessionError::InvalidApproval
    );
}

#[test]
fn handshake_frames_cannot_supply_sealed_turn_metadata() {
    let mut s = CodexSession::new(profile(ProviderKind::Codex)).unwrap();
    let frame = s.initialize("0.1.0").unwrap();
    assert_eq!(frame.operation(), OutboundOperation::Initialize);
    assert!(
        frame.binding().is_none()
            && frame.input_digest().is_none()
            && frame.profile_digest().is_none()
            && frame.profile().is_none()
            && frame.approval_reply().is_none()
    );
    let mut s = ClaudeSession::new(profile(ProviderKind::Claude), SESSION.into(), false).unwrap();
    let frame = s.start_turn(intent(ProviderKind::Claude, "a")).unwrap();
    assert_eq!(frame.operation(), OutboundOperation::StartTurn);
    assert_eq!(
        frame.profile_digest(),
        Some(profile(ProviderKind::Claude).digest().as_str())
    );
    assert_eq!(wire(&frame)["message"]["content"], "Exact context 🦀");
    assert_eq!(frame.profile(), Some(&profile(ProviderKind::Claude)));
    assert!(frame.approval_reply().is_none());
    assert_eq!(
        frame.profile_digest(),
        frame.profile().map(SessionProfile::digest).as_deref()
    );
}

#[test]
fn codex_initialize_suppresses_only_remote_status_and_accepts_named_client_metadata() {
    let mut session = CodexSession::new(profile(ProviderKind::Codex)).unwrap();
    let frame = session.initialize("0.1.0").unwrap();
    let original_wire = wire(&frame);
    let original_digest = frame.digest();
    assert_eq!(
        original_wire,
        json!({"id":0,"method":"initialize","params":{
            "clientInfo":{"name":"codeswitchos","title":"CodeSwitchOS","version":"0.1.0"},
            "capabilities":{"experimentalApi":false,"optOutNotificationMethods":["remoteControl/status/changed"]}
        }})
    );
    assert!(session.initialize("0.1.0").is_err());
    assert!(session.open_session(None).is_err());
    assert!(matches!(
        rx(
            &mut session,
            json!({"id":0,"result":{
                "userAgent":"codeswitchos/0.153.4 (Mac OS 99.1; arm64) unknown (codeswitchos; 0.1.0)",
                "platformFamily":"unix","platformOs":"macos","codexHome":"/synthetic/private-home"
            }})
        )[0],
        SessionEvent::Initialized
    ));
    // A capability is not a new owner, a write acknowledgment, or turn authority.
    assert_eq!(wire(&frame), original_wire);
    assert_eq!(frame.digest(), original_digest);
    assert!(frame.binding().is_none() && frame.profile().is_none());
    assert!(session.active_binding().is_none());
    session.initialized_notification().unwrap();
    assert_eq!(
        wire(&session.open_session(None).unwrap())["method"],
        "thread/start"
    );
}

#[test]
fn requested_suppression_never_turns_unexpected_notification_into_session_acceptance() {
    for method in ["remoteControl/status/changed", "unexpected/startup"] {
        let mut session = CodexSession::new(profile(ProviderKind::Codex)).unwrap();
        let frame = session.initialize("0.1.0").unwrap();
        let digest = frame.digest();
        let events = rx(
            &mut session,
            json!({"method":method,"params":{
                "status":"disabled","serverName":"PRIVATE-HOST","installationId":"PRIVATE-ID"
            }}),
        );
        assert!(
            matches!(&events[..], [SessionEvent::Unsupported { event_type, request_id:None }] if event_type == method)
        );
        assert!(!format!("{events:?}").contains("PRIVATE-"));
        assert!(session.initialized_notification().is_err());
        assert!(session.open_session(None).is_err());
        assert!(session.initialize("0.1.0").is_err());
        assert_eq!(frame.digest(), digest);
        assert!(session.active_binding().is_none());
    }
}

#[test]
fn codex_reply_metadata_seals_exact_request_profile_and_choice_without_turn_authority() {
    for choice in [
        ApprovalChoice::AcceptOnce,
        ApprovalChoice::Decline,
        ApprovalChoice::Cancel,
    ] {
        let mut s = running();
        item(&mut s, "item-a", "commandExecution");
        let request = approval(
            &mut s,
            40,
            json!({"approvalId":"callback-a","reason":"review this command"}),
        );
        let frame = s.prepare_approval_reply(&request, choice).unwrap();
        let metadata = frame.approval_reply().unwrap();
        assert_eq!(metadata.request(), &request);
        assert_eq!(metadata.choice(), choice);
        assert_eq!(metadata.profile(), &profile(ProviderKind::Codex));
        assert_eq!(
            metadata.profile_digest(),
            profile(ProviderKind::Codex).digest()
        );
        assert_eq!(frame.binding(), Some(&request.binding));
        assert_eq!(frame.operation(), OutboundOperation::ApprovalReply);
        assert!(frame.input_digest().is_none());
        assert!(frame.profile_digest().is_none());
        assert!(frame.profile().is_none());
        let decision = match choice {
            ApprovalChoice::AcceptOnce => "accept",
            ApprovalChoice::Decline => "decline",
            ApprovalChoice::Cancel => "cancel",
        };
        assert_eq!(
            wire(&frame),
            json!({"id":40,"result":{"decision":decision}})
        );
        s.validate_approval_reply_current(&frame).unwrap();
        let claim = s.claim_approval_reply(&frame).unwrap();
        s.validate_approval_reply_write(&claim, &frame).unwrap();
        // Rechecking native validity does not imply another submission or IO.
        s.validate_approval_reply_write(&claim, &frame).unwrap();
        s.record_approval_reply_written(claim, &frame).unwrap();
        assert!(s.validate_approval_reply_current(&frame).is_err());
        assert!(s.claim_approval_reply(&frame).is_err());
        assert!(s.prepare_approval_reply(&request, choice).is_err());
    }
}

#[test]
fn codex_preparation_rejects_changed_request_callback_item_and_action_details() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let request = approval(&mut s, 40, json!({"approvalId":"callback-a"}));
    let changes: &[fn(&mut SessionApproval)] = &[
        |r| r.request_id = RequestId::Text("40".into()),
        |r| r.binding.action_id = "other".into(),
        |r| r.binding.authority_digest = "b".repeat(64),
        |r| r.native_session_id = OTHER_MESSAGE.into(),
        |r| r.native_turn_id = "other-turn".into(),
        |r| r.item_id = "other-item".into(),
        |r| r.callback_id = Some("other-callback".into()),
        |r| r.request_digest = "b".repeat(64),
        |r| r.item_digest = "b".repeat(64),
        |r| r.command = Some("different command".into()),
        |r| r.cwd = Some("/other".into()),
        |r| r.reason = Some("different reason".into()),
        |r| r.kind = ApprovalKind::FileChange,
        |r| {
            r.file_changes.push(ProposedFileChange {
                path: "/other".into(),
                kind: "add".into(),
                diff: "+changed".into(),
            })
        },
        |r| r.accept_once_supported = false,
    ];
    for change in changes {
        let mut altered = request.clone();
        change(&mut altered);
        assert_eq!(
            s.prepare_approval_reply(&altered, ApprovalChoice::AcceptOnce)
                .unwrap_err(),
            SessionError::InvalidApproval
        );
    }
    // Invalid proposals do not reserve a response for the real callback.
    s.prepare_approval_reply(&request, ApprovalChoice::AcceptOnce)
        .unwrap();
}

#[test]
fn codex_duplicate_conflicting_and_abandoned_reply_ownership_cannot_be_recreated() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let request = approval(&mut s, 40, json!({}));
    let frame = s
        .prepare_approval_reply(&request, ApprovalChoice::Decline)
        .unwrap();
    for choice in [
        ApprovalChoice::AcceptOnce,
        ApprovalChoice::Decline,
        ApprovalChoice::Cancel,
    ] {
        assert!(s.prepare_approval_reply(&request, choice).is_err());
    }
    let claim = s.claim_approval_reply(&frame).unwrap();
    assert!(s.claim_approval_reply(&frame).is_err());
    drop(claim); // Uncertain/lost ownership requires reconciliation, not a retry.
    assert!(s.claim_approval_reply(&frame).is_err());
    assert!(s
        .prepare_approval_reply(&request, ApprovalChoice::Decline)
        .is_err());
    let another = approval(&mut s, 41, json!({}));
    drop(
        s.prepare_approval_reply(&another, ApprovalChoice::AcceptOnce)
            .unwrap(),
    );
    assert!(s
        .prepare_approval_reply(&another, ApprovalChoice::AcceptOnce)
        .is_err());
}

#[test]
fn codex_equal_wire_frames_from_other_instances_and_wrong_claim_pairs_are_rejected() {
    let mut first = running();
    let mut other = running();
    item(&mut first, "item-a", "commandExecution");
    item(&mut other, "item-a", "commandExecution");
    let a = approval(&mut first, 40, json!({}));
    let b = approval(&mut other, 40, json!({}));
    assert_eq!(a, b);
    let frame = first
        .prepare_approval_reply(&a, ApprovalChoice::AcceptOnce)
        .unwrap();
    let foreign = other
        .prepare_approval_reply(&b, ApprovalChoice::AcceptOnce)
        .unwrap();
    assert_eq!(frame.bytes(), foreign.bytes());
    assert_eq!(frame.digest(), foreign.digest());
    assert!(first.validate_approval_reply_current(&foreign).is_err());
    assert!(first.claim_approval_reply(&foreign).is_err());
    let claim = first.claim_approval_reply(&frame).unwrap();
    let foreign_claim = other.claim_approval_reply(&foreign).unwrap();
    assert!(first
        .validate_approval_reply_write(&foreign_claim, &frame)
        .is_err());
    assert!(first
        .validate_approval_reply_write(&claim, &foreign)
        .is_err());
    let second = approval(&mut first, 41, json!({}));
    let second_frame = first
        .prepare_approval_reply(&second, ApprovalChoice::Decline)
        .unwrap();
    let second_claim = first.claim_approval_reply(&second_frame).unwrap();
    assert!(first
        .validate_approval_reply_write(&claim, &second_frame)
        .is_err());
    assert!(first
        .validate_approval_reply_write(&second_claim, &frame)
        .is_err());
    assert!(first
        .record_approval_reply_written(second_claim, &frame)
        .is_err());
    first.validate_approval_reply_write(&claim, &frame).unwrap();
    first.record_approval_reply_written(claim, &frame).unwrap();
    other
        .record_approval_reply_written(foreign_claim, &foreign)
        .unwrap();
}

#[test]
fn codex_native_lifecycle_invalidates_prepared_and_claimed_replies_but_keeps_late_receipts() {
    for claimed in [false, true] {
        for cause in [
            "resolved",
            "item",
            "turn",
            "interrupt",
            "fence",
            "changed-item",
        ] {
            let mut s = running();
            item(&mut s, "item-a", "commandExecution");
            let request = approval(&mut s, 40, json!({}));
            let frame = s
                .prepare_approval_reply(&request, ApprovalChoice::AcceptOnce)
                .unwrap();
            let claim = claimed.then(|| s.claim_approval_reply(&frame).unwrap());
            match cause {
                "resolved" => {
                    rx(
                        &mut s,
                        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":40}}),
                    );
                }
                "item" => {
                    rx(
                        &mut s,
                        json!({"method":"item/completed","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":"item-a","type":"commandExecution","status":"completed"}}}),
                    );
                }
                "turn" => complete(&mut s, "native-a"),
                "interrupt" => {
                    s.interrupt(&binding("a")).unwrap();
                }
                "fence" => s.fence(),
                "changed-item" => {
                    assert!(s.receive(&serde_json::to_vec(&json!({"method":"item/started","params":{"threadId":SESSION,"turnId":"native-a","item":{"id":"item-a","type":"commandExecution","command":"changed"}}})).unwrap()).is_err());
                }
                _ => unreachable!(),
            }
            assert!(
                s.validate_approval_reply_current(&frame).is_err(),
                "{cause}"
            );
            assert!(s.claim_approval_reply(&frame).is_err(), "{cause}");
            if let Some(claim) = claim {
                assert!(
                    s.validate_approval_reply_write(&claim, &frame).is_err(),
                    "{cause}"
                );
                s.record_approval_reply_written(claim, &frame).unwrap();
                assert!(
                    s.validate_approval_reply_current(&frame).is_err(),
                    "{cause}"
                );
            }
            assert!(s
                .prepare_approval_reply(&request, ApprovalChoice::AcceptOnce)
                .is_err());
        }
    }
}

#[test]
fn codex_late_cancel_receipt_does_not_interrupt_a_later_action_or_revive_old_request() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    let request = approval(&mut s, 40, json!({}));
    let cancel = s
        .prepare_approval_reply(&request, ApprovalChoice::Cancel)
        .unwrap();
    let claim = s.claim_approval_reply(&cancel).unwrap();
    complete(&mut s, "native-a");
    s.start_turn(intent(ProviderKind::Codex, "b")).unwrap();
    rx(
        &mut s,
        json!({"id":3,"result":{"turn":{"id":"native-b","status":"inProgress"}}}),
    );
    s.record_approval_reply_written(claim, &cancel).unwrap();
    assert!(s.validate_approval_reply_current(&cancel).is_err());
    rx(
        &mut s,
        json!({"method":"item/started","params":{"threadId":SESSION,"turnId":"native-b","item":{"id":"item-b","type":"commandExecution","command":"echo new","cwd":"/tmp/managed"}}}),
    );
    let events = rx(
        &mut s,
        json!({"id":41,"method":"item/commandExecution/requestApproval","params":{"threadId":SESSION,"turnId":"native-b","itemId":"item-b","startedAtMs":100}}),
    );
    let SessionEvent::ApprovalRequested(next) = &events[0] else {
        panic!("approval expected")
    };
    let next_frame = s
        .prepare_approval_reply(next, ApprovalChoice::Decline)
        .unwrap();
    s.validate_approval_reply_current(&next_frame).unwrap();
}

#[test]
fn codex_resolved_reply_tombstones_remain_bounded_by_session_request_budget() {
    let mut s = running();
    item(&mut s, "item-a", "commandExecution");
    for id in 0..MAX_SESSION_REQUESTS {
        let request = approval(&mut s, 100 + id as i64, json!({}));
        let frame = s
            .prepare_approval_reply(&request, ApprovalChoice::Decline)
            .unwrap();
        let claim = s.claim_approval_reply(&frame).unwrap();
        s.record_approval_reply_written(claim, &frame).unwrap();
        rx(
            &mut s,
            json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":100 + id as i64}}),
        );
        assert!(s.claim_approval_reply(&frame).is_err());
        assert!(s
            .prepare_approval_reply(&request, ApprovalChoice::Decline)
            .is_err());
    }
    let next = json!({"id":9999,"method":"item/commandExecution/requestApproval","params":{"threadId":SESSION,"turnId":"native-a","itemId":"item-a","startedAtMs":100}});
    assert_eq!(
        s.receive(&serde_json::to_vec(&next).unwrap()).unwrap_err(),
        SessionError::LimitExceeded
    );
}

#[test]
fn inspection_is_nonconsuming_instance_bound_and_invalidated_with_native_request() {
    let mut first = running();
    item(&mut first, "item-a", "commandExecution");
    let request = approval(&mut first, 91, json!({}));
    let inspected = first.inspect_approval_request(&request).unwrap();
    assert_eq!(inspected.request(), &request);
    assert!(first.validate_approval_request_current(&inspected).is_ok());
    let mut foreign = running();
    item(&mut foreign, "item-a", "commandExecution");
    let foreign_request = approval(&mut foreign, 91, json!({}));
    assert_eq!(foreign_request, request);
    assert!(foreign
        .validate_approval_request_current(&inspected)
        .is_err());
    let foreign_frame = foreign
        .prepare_approval_reply(&foreign_request, ApprovalChoice::Decline)
        .unwrap();
    assert!(!inspected.matches_reply(foreign_frame.approval_reply().unwrap()));
    let frame = first
        .prepare_approval_reply(&request, ApprovalChoice::Decline)
        .unwrap();
    assert!(inspected.matches_reply(frame.approval_reply().unwrap()));
    rx(
        &mut first,
        json!({"method":"serverRequest/resolved","params":{"threadId":SESSION,"requestId":91}}),
    );
    assert!(first.validate_approval_request_current(&inspected).is_err());
    // Immutable correlation survives resolution; it does not revive validity.
    assert!(inspected.matches_reply(frame.approval_reply().unwrap()));
}
