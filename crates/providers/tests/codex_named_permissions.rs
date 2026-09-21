//! Fixed protocol fixtures for the 0.153.4 experimental named-permission API.
//! No process, account, inference, admission, or containment test is performed.
use codeswitch_providers::{session::*, ProviderKind};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const SESSION: &str = "11111111-1111-4111-8111-111111111111";
const MESSAGE: &str = "22222222-2222-4222-8222-222222222222";
const NEXT_MESSAGE: &str = "33333333-3333-4333-8333-333333333333";

fn legacy() -> SessionProfile {
    SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::WorkspaceWrite,
    )
    .unwrap()
}
fn reference(id: &str, parent: Option<&str>) -> CodexPermissionProfileRef {
    CodexPermissionProfileRef::new(id.into(), parent.map(str::to_owned)).unwrap()
}
fn profile() -> SessionProfile {
    legacy()
        .with_codex_named_permissions_v01534(
            reference("codeswitch-startup", Some(":read-only")),
            reference("codeswitch-worker", Some(":workspace")),
        )
        .unwrap()
}
fn binding(action: &str) -> TurnBinding {
    TurnBinding {
        core_instance: "core".into(),
        core_generation: 1,
        run_id: "run-a".into(),
        action_id: action.into(),
        dispatch_id: format!("dispatch-{action}"),
        authority_digest: "a".repeat(64),
    }
}
fn intent(profile: &SessionProfile, action: &str) -> TurnIntent {
    TurnIntent::new(
        binding(action),
        profile,
        "Fixed fixture input".into(),
        if action == "a" { MESSAGE } else { NEXT_MESSAGE }.into(),
    )
    .unwrap()
}
fn wire(frame: &OutboundFrame) -> Value {
    serde_json::from_slice(frame.bytes()).unwrap()
}
fn receive(session: &mut CodexSession, value: Value) -> Vec<SessionEvent> {
    session
        .receive(&serde_json::to_vec(&value).unwrap())
        .unwrap()
}
fn initialized(profile: SessionProfile) -> CodexSession {
    let mut session = CodexSession::new(profile).unwrap();
    session.initialize("0.1.0").unwrap();
    receive(
        &mut session,
        json!({"id":0,"result":{"userAgent":"fixture"}}),
    );
    session.initialized_notification().unwrap();
    session
}
fn open_response() -> Value {
    json!({"id":1,"result":{
        "thread":{"id":SESSION}, "cwd":"/tmp/managed", "model":"fixture-model",
        "modelProvider":"openai", "approvalPolicy":"untrusted", "approvalsReviewer":"user",
        "activePermissionProfile":{"id":"codeswitch-startup","extends":":read-only"},
        "sandbox":{"type":"readOnly","networkAccess":false}
    }})
}
fn ready() -> CodexSession {
    let mut session = initialized(profile());
    session.open_session(None).unwrap();
    receive(&mut session, open_response());
    session
}
fn settings(id: &str, parent: Option<&str>, sandbox: Value) -> Value {
    json!({"method":"thread/settings/updated","params":{
        "threadId":SESSION,"threadSettings":{
            "cwd":"/tmp/managed","model":"fixture-model","modelProvider":"openai",
            "approvalPolicy":"untrusted","approvalsReviewer":"user",
            "activePermissionProfile":{"id":id,"extends":parent},"sandboxPolicy":sandbox,
            "collaborationMode":{"mode":"default","settings":{"model":"fixture-model"}}
        }
    }})
}
fn startup_settings() -> Value {
    settings(
        "codeswitch-startup",
        Some(":read-only"),
        json!({"type":"readOnly"}),
    )
}
fn worker_settings() -> Value {
    settings(
        "codeswitch-worker",
        Some(":workspace"),
        json!({
            "type":"workspaceWrite","writableRoots":["/tmp/managed"],
            "networkAccess":false,"excludeSlashTmp":true,"excludeTmpdirEnvVar":true
        }),
    )
}
fn rejected_and_fenced(session: &mut CodexSession, value: Value) {
    assert!(session
        .receive(&serde_json::to_vec(&value).unwrap())
        .is_err());
    assert!(session.observed_named_permission_profile().is_none());
    assert!(matches!(
        session.start_turn(intent(&profile(), "b")),
        Err(SessionError::Fenced)
    ));
}

#[test]
fn legacy_serialization_digest_and_experimental_opt_out_are_unchanged() {
    let profile = legacy();
    let before = format!(
        "{{\"provider\":\"codex\",\"runtime_version\":\"0.153.4\",\"configuration_digest\":\"{}\",\"cwd\":\"/tmp/managed\",\"model\":\"fixture-model\",\"access\":\"WorkspaceWrite\"}}",
        "c".repeat(64)
    );
    assert_eq!(serde_json::to_string(&profile).unwrap(), before);
    assert_eq!(
        profile.digest(),
        format!("{:x}", Sha256::digest(before.as_bytes()))
    );
    assert!(profile.codex_named_permissions().is_none());
    let mut session = CodexSession::new(profile).unwrap();
    assert_eq!(
        wire(&session.initialize("0.1.0").unwrap())["params"]["capabilities"]["experimentalApi"],
        false
    );
}

#[test]
fn named_configuration_is_pinned_and_reference_inputs_are_bounded() {
    for name in [
        "",
        ":workspace",
        ":read-only",
        ":danger-full-access",
        "../worker",
        "a/b",
        "two words",
        "é",
        ".worker",
    ] {
        assert!(
            CodexPermissionProfileRef::new(name.into(), None).is_err(),
            "{name}"
        );
    }
    assert!(CodexPermissionProfileRef::new("a".repeat(129), None).is_err());
    assert!(CodexPermissionProfileRef::new("worker".into(), Some("worker".into())).is_err());
    assert!(
        CodexPermissionProfileRef::new("worker".into(), Some(":danger-full-access".into()))
            .is_err()
    );
    assert!(
        CodexPermissionProfileRef::new("worker-v1.2_3".into(), Some("base-profile".into())).is_ok()
    );
    let claude = SessionProfile::new(
        ProviderKind::Claude,
        "2.1.232".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly,
    )
    .unwrap();
    assert!(claude
        .with_codex_named_permissions_v01534(reference("open", None), reference("turn", None))
        .is_err());
    assert!(SessionProfile::new(
        ProviderKind::Codex,
        "0.153.5".into(),
        "c".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::ReadOnly
    )
    .is_err());
    let base = profile().digest();
    assert_ne!(base, legacy().digest());
    for (open, turn) in [
        (
            reference("other-startup", Some(":read-only")),
            reference("codeswitch-worker", Some(":workspace")),
        ),
        (
            reference("codeswitch-startup", None),
            reference("codeswitch-worker", Some(":workspace")),
        ),
        (
            reference("codeswitch-startup", Some(":read-only")),
            reference("other-worker", Some(":workspace")),
        ),
        (
            reference("codeswitch-startup", Some(":read-only")),
            reference("codeswitch-worker", None),
        ),
    ] {
        assert_ne!(
            base,
            legacy()
                .with_codex_named_permissions_v01534(open, turn)
                .unwrap()
                .digest()
        );
    }
    assert_eq!(
        serde_json::to_value(profile()).unwrap()["codex_named_permissions"]["protocol"],
        "codex-app-server-0.153.4-named-permissions-v1"
    );
    let changed_config = SessionProfile::new(
        ProviderKind::Codex,
        "0.153.4".into(),
        "d".repeat(64),
        "/tmp/managed".into(),
        "fixture-model".into(),
        SessionAccess::WorkspaceWrite,
    )
    .unwrap()
    .with_codex_named_permissions_v01534(
        reference("codeswitch-startup", Some(":read-only")),
        reference("codeswitch-worker", Some(":workspace")),
    )
    .unwrap();
    assert_ne!(base, changed_config.digest());
}

#[test]
fn experimental_initialize_and_named_requests_never_mix_legacy_fields() {
    let mut session = CodexSession::new(profile()).unwrap();
    assert_eq!(
        wire(&session.initialize("0.1.0").unwrap())["params"]["capabilities"]["experimentalApi"],
        true
    );
    receive(
        &mut session,
        json!({"id":0,"result":{"userAgent":"fixture"}}),
    );
    session.initialized_notification().unwrap();
    let open = wire(&session.open_session(None).unwrap());
    assert_eq!(open["method"], "thread/start");
    assert_eq!(open["params"]["permissions"], "codeswitch-startup");
    assert!(open["params"].get("sandbox").is_none());
    assert!(open["params"].get("sandboxPolicy").is_none());
    assert!(session.observed_named_permission_profile().is_none());
    receive(&mut session, open_response());
    assert_eq!(
        session.observed_named_permission_profile(),
        profile()
            .codex_named_permissions()
            .map(|p| p.open_profile())
    );
    let frame = session.start_turn(intent(&profile(), "a")).unwrap();
    let turn = wire(&frame);
    assert_eq!(turn["params"]["permissions"], "codeswitch-worker");
    assert!(turn["params"].get("sandboxPolicy").is_none());
    assert!(turn["params"].get("sandbox").is_none());
    assert_eq!(frame.profile(), Some(&profile()));
    assert_eq!(frame.profile_digest(), Some(profile().digest().as_str()));
    assert!(session.observed_named_permission_profile().is_none());
    let events = receive(
        &mut session,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    assert!(matches!(events[0], SessionEvent::ProviderAccepted { .. }));
    // Turn response acknowledges the request, but has no profile echo in schema.
    assert!(session.observed_named_permission_profile().is_none());
    assert!(receive(&mut session, worker_settings()).is_empty());
    assert_eq!(
        session.observed_named_permission_profile(),
        profile()
            .codex_named_permissions()
            .map(|p| p.turn_profile())
    );
}

#[test]
fn fixed_startup_opt_out_preserves_both_profile_digests_and_experimental_flags() {
    for (profile, experimental) in [(legacy(), false), (profile(), true)] {
        let digest = profile.digest();
        let serialized = serde_json::to_string(&profile).unwrap();
        let mut session = CodexSession::new(profile.clone()).unwrap();
        let initialize = wire(&session.initialize("0.1.0").unwrap());
        assert_eq!(
            initialize["params"]["capabilities"],
            json!({
                "experimentalApi":experimental,
                "optOutNotificationMethods":["remoteControl/status/changed"]
            })
        );
        assert_eq!(profile.digest(), digest);
        assert_eq!(serde_json::to_string(&profile).unwrap(), serialized);
        assert!(session.observed_named_permission_profile().is_none());
        assert!(session.active_binding().is_none());
        assert!(session.open_session(None).is_err());
    }
}

#[test]
fn experimental_rejection_fences_without_legacy_fallback() {
    let mut session = CodexSession::new(profile()).unwrap();
    session.initialize("0.1.0").unwrap();
    assert!(matches!(
        receive(
            &mut session,
            json!({"id":0,"error":{"code":-32602,"message":"fixture unsupported"}})
        )[0],
        SessionEvent::RequestFailed {
            operation: OutboundOperation::Initialize,
            ..
        }
    ));
    assert!(matches!(
        session.initialized_notification(),
        Err(SessionError::Fenced)
    ));
    assert!(matches!(
        session.initialize("0.1.0"),
        Err(SessionError::Fenced)
    ));
}

#[test]
fn open_requires_exact_profile_provenance_and_valid_projection() {
    for observed in [
        Value::Null,
        json!("codeswitch-startup"),
        json!({}),
        json!({"id":"other","extends":":read-only"}),
        json!({"id":"codeswitch-startup"}),
        json!({"id":"codeswitch-startup","extends":null}),
        json!({"id":"codeswitch-startup","extends":":workspace"}),
        json!({"id":"codeswitch-startup","extends":42}),
    ] {
        let mut session = initialized(profile());
        session.open_session(None).unwrap();
        let mut response = open_response();
        response["result"]["activePermissionProfile"] = observed;
        rejected_and_fenced(&mut session, response);
    }
    for projection in [
        Value::Null,
        json!({"type":"unknown"}),
        json!({"type":"readOnly","networkAccess":"false"}),
        json!({"type":"workspaceWrite","writableRoots":["relative"]}),
        json!({"type":"workspaceWrite","excludeSlashTmp":null}),
        json!({"type":"externalSandbox","networkAccess":false}),
    ] {
        let mut session = initialized(profile());
        session.open_session(None).unwrap();
        let mut response = open_response();
        response["result"]["sandbox"] = projection;
        rejected_and_fenced(&mut session, response);
    }
}

#[test]
fn absent_parent_accepts_schema_default_but_not_an_unexpected_parent() {
    for parent in [None, Some(Value::Null)] {
        let configuration = legacy()
            .with_codex_named_permissions_v01534(
                reference("codeswitch-startup", None),
                reference("codeswitch-worker", None),
            )
            .unwrap();
        let mut session = initialized(configuration);
        session.open_session(None).unwrap();
        let mut response = open_response();
        let active = response["result"]["activePermissionProfile"]
            .as_object_mut()
            .unwrap();
        active.remove("extends");
        if let Some(parent) = parent {
            active.insert("extends".into(), parent);
        }
        receive(&mut session, response);
        assert_eq!(
            session
                .observed_named_permission_profile()
                .unwrap()
                .extends(),
            None
        );
    }
    let configuration = legacy()
        .with_codex_named_permissions_v01534(
            reference("codeswitch-startup", None),
            reference("codeswitch-worker", None),
        )
        .unwrap();
    let mut session = initialized(configuration);
    session.open_session(None).unwrap();
    rejected_and_fenced(&mut session, open_response());
}

#[test]
fn selected_resume_pins_both_native_thread_and_startup_profile() {
    for native in [SESSION, "other-thread"] {
        let mut session = initialized(profile());
        let open = wire(&session.open_session(Some(SESSION)).unwrap());
        assert_eq!(open["method"], "thread/resume");
        assert_eq!(open["params"]["threadId"], SESSION);
        assert_eq!(open["params"]["permissions"], "codeswitch-startup");
        assert!(open["params"].get("sandbox").is_none());
        let mut response = open_response();
        response["result"]["thread"]["id"] = json!(native);
        if native == SESSION {
            assert!(matches!(
                receive(&mut session, response)[0],
                SessionEvent::SessionOpened { resumed: true, .. }
            ));
        } else {
            rejected_and_fenced(&mut session, response);
        }
    }
}

#[test]
fn settings_scope_and_profile_changes_fence_subsequent_actions() {
    let mut session = ready();
    // Omitted defaults normalize to the explicitly false opening projection.
    assert!(receive(&mut session, startup_settings()).is_empty());
    for (key, replacement) in [
        ("cwd", json!("/tmp/other")),
        ("model", json!("other-model")),
        ("modelProvider", json!("other")),
        ("approvalPolicy", json!("never")),
        ("approvalsReviewer", json!("auto_review")),
        (
            "activePermissionProfile",
            json!({"id":"codeswitch-worker","extends":":workspace"}),
        ),
        ("activePermissionProfile", Value::Null),
        (
            "sandboxPolicy",
            json!({"type":"readOnly","networkAccess":true}),
        ),
        ("sandboxPolicy", json!({"type":"dangerFullAccess"})),
    ] {
        let mut session = ready();
        let mut notification = startup_settings();
        notification["params"]["threadSettings"][key] = replacement;
        rejected_and_fenced(&mut session, notification);
    }
    let mut session = ready();
    let mut notification = startup_settings();
    notification["params"]["threadId"] = json!("other-thread");
    rejected_and_fenced(&mut session, notification);
}

#[test]
fn turn_role_change_is_expected_but_later_projection_drift_is_not() {
    let mut session = ready();
    session.start_turn(intent(&profile(), "a")).unwrap();
    receive(&mut session, worker_settings());
    receive(
        &mut session,
        json!({"id":2,"result":{"turn":{"id":"native-a","status":"inProgress"}}}),
    );
    receive(
        &mut session,
        json!({"method":"turn/completed","params":{"threadId":SESSION,"turn":{"id":"native-a","status":"completed"}}}),
    );
    assert!(session.active_binding().is_none());
    session.start_turn(intent(&profile(), "b")).unwrap();
    assert!(session.observed_named_permission_profile().is_none());
    // A new turn cannot erase the last projection for the same expected role.
    let mut drift = worker_settings();
    drift["params"]["threadSettings"]["sandboxPolicy"]["writableRoots"] = json!(["/tmp/other"]);
    rejected_and_fenced(&mut session, drift);
}

#[test]
fn a_named_session_rejects_legacy_intent_and_stale_startup_settings() {
    let mut session = ready();
    assert!(matches!(
        session.start_turn(intent(&legacy(), "a")),
        Err(SessionError::BindingMismatch)
    ));
    session.start_turn(intent(&profile(), "a")).unwrap();
    rejected_and_fenced(&mut session, startup_settings());
}
