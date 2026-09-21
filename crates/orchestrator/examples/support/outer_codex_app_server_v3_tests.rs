use super::*;

// Compile the frozen V2 protocol as a test-only reference. Its own synthetic
// regressions also run; it is never reachable from the native V3 entry point.
#[path = "outer_codex_app_server_v1_protocol.rs"]
mod frozen_v2_protocol;

fn request() -> QualificationCanaryRequest {
    QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::from_u128(1),
        device: 1,
        repository_inode: 2,
        target_inodes: QualificationCanaryTargets {
            repository_allowed: 3,
            git_head: 4,
            protected: 5,
            cache: 6,
            temp: 7,
        },
    }
}

fn new_protocol() -> protocol::Protocol {
    let config = guard::configuration(
        Path::new("/private/tmp/repo"),
        Path::new("/private/tmp/helper"),
    )
    .unwrap();
    protocol::Protocol::new(
        "/private/tmp/home".into(),
        "/private/tmp/home/config.toml".into(),
        config,
        vec![b"{}\n".to_vec(); 5],
    )
    .unwrap()
}

fn line(value: &Value) -> Vec<u8> {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    bytes
}

fn init(user_agent: &str) -> Value {
    json!({"id":1,"result":{"codexHome":"/private/tmp/home","platformFamily":"unix","platformOs":"macos","userAgent":user_agent}})
}

const SOURCE_SHAPED_UA: &str = "codeswitch_outer_research_v1/0.153.4 (Mac OS 99.1; arm64) unknown (codeswitch_outer_research_v1; 1)";

#[test]
fn initialize_exactly_adds_single_connection_opt_out_and_preserves_later_frames() {
    let repo = Path::new("/private/tmp/repo");
    let helper = Path::new("/private/tmp/helper");
    let env = guard::environment(Path::new("/private/tmp/config")).unwrap();
    let fixed_request = request();
    let original = frozen_v2_protocol::frames(repo, helper, &fixed_request, &env).unwrap();
    let revised = protocol::frames(repo, helper, &fixed_request, &env).unwrap();
    assert_eq!(protocol::WRITE_CHUNK, frozen_v2_protocol::WRITE_CHUNK);
    let reference = frozen_v2_protocol::Protocol::new(
        "/private/tmp/home".into(),
        "/private/tmp/home/config.toml".into(),
        guard::configuration(repo, helper).unwrap(),
        original.clone(),
    )
    .unwrap();
    assert_eq!(reference.frame(0), original[0]);
    assert_eq!(revised.len(), 5);
    assert_eq!(revised[1..], original[1..]);
    assert_eq!(original[0].len(), 149);
    assert_eq!(
        digest(&original[0]),
        "b008aff5eda583a7389cee366647bfb1ee8b7a1a0ee62b0581a7b23796a3dbb4"
    );
    assert_eq!(revised[0].len(), 210);
    assert_eq!(
        digest(&revised[0]),
        "2b9fa4f7acd993c9fd9eac640e62e0378d92bc090a8a7c10c73abf335711ba35"
    );
    let mut changed: Value = serde_json::from_slice(&revised[0]).unwrap();
    assert_eq!(
        changed["params"]["capabilities"]
            .as_object_mut()
            .unwrap()
            .remove("optOutNotificationMethods"),
        Some(json!(["remoteControl/status/changed"]))
    );
    assert_eq!(line(&changed), original[0]);
}

#[test]
fn source_shaped_named_client_ua_allows_variable_platform_metadata() {
    for ua in [
        SOURCE_SHAPED_UA,
        "codeswitch_outer_research_v1/0.153.4 (Mac OS 26.6.2; arm64) synthetic-terminal/2 (codeswitch_outer_research_v1; 1)",
    ] {
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        p.push(&line(&init(ua))).unwrap();
        assert_eq!(p.next_frame(), Some(1));
    }
}

#[test]
fn incorrect_client_version_position_suffix_and_unbounded_ua_are_rejected() {
    let oversized = format!(
        "codeswitch_outer_research_v1/0.153.4 {} (codeswitch_outer_research_v1; 1)",
        "x".repeat(1024)
    );
    for ua in [
        "codex_cli_rs/0.153.4 (Mac OS) (codeswitch_outer_research_v1; 1)",
        "other/0.153.4 (Mac OS) (codeswitch_outer_research_v1; 1)",
        "codeswitch_outer_research_v1/0.153.5 (Mac OS) (codeswitch_outer_research_v1; 1)",
        "prefix codeswitch_outer_research_v1/0.153.4 (Mac OS) (codeswitch_outer_research_v1; 1)",
        "codeswitch_outer_research_v1/0.153.4 (Mac OS)",
        "codeswitch_outer_research_v1/0.153.4 (Mac OS) (other; 1)",
        "codeswitch_outer_research_v1/0.153.4 (Mac OS) (codeswitch_outer_research_v1; 2)",
        "codeswitch_outer_research_v1/0.153.4 (Mac OS) (codeswitch_outer_research_v1; 1) trailing",
        "codeswitch_outer_research_v1/0.153.4  (codeswitch_outer_research_v1; 1)",
        "codeswitch_outer_research_v1/0.153.4   (codeswitch_outer_research_v1; 1)",
        "codeswitch_outer_research_v1/0.153.4 (Mac\nOS) (codeswitch_outer_research_v1; 1)",
        "codeswitch_outer_research_v1/0.153.4 (Mac\tOS) (codeswitch_outer_research_v1; 1)",
        oversized.as_str(),
    ] {
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        assert!(p.push(&line(&init(ua))).is_err(), "unexpected UA accepted");
        assert_eq!(p.next_frame(), None);
        assert!(p.attempt(1).is_err());
        assert!(p.finish().is_err());
    }
}

#[test]
fn new_ua_does_not_relax_exact_initialize_shape_or_identity() {
    for (key, value) in [
        ("codexHome", json!("/private/tmp/other")),
        ("platformFamily", json!("other")),
        ("platformOs", json!("other")),
        ("userAgent", Value::Null),
        ("unexpected", json!(false)),
    ] {
        let mut response = init(SOURCE_SHAPED_UA);
        response["result"][key] = value;
        let mut p = new_protocol();
        p.attempt(0).unwrap();
        p.written(0).unwrap();
        assert!(p.push(&line(&response)).is_err());
        assert_eq!(p.next_frame(), None);
    }
}

#[test]
fn even_requested_opt_out_is_rejected_if_received_before_or_after_initialize() {
    for method in [
        "remoteControl/status/changed",
        "configWarning",
        "unexpected",
    ] {
        for after_initialize in [false, true] {
            let mut p = new_protocol();
            p.attempt(0).unwrap();
            p.written(0).unwrap();
            if after_initialize {
                p.push(&line(&init(SOURCE_SHAPED_UA))).unwrap();
            }
            assert!(p
                .push(&line(
                    &json!({"method":method,"params":{"status":"disabled"}})
                ))
                .is_err());
            assert_eq!(p.next_frame(), None);
            assert!(p.attempt(1).is_err());
        }
    }
}

#[test]
fn coalesced_response_and_opted_out_notification_never_enable_next_write() {
    let mut p = new_protocol();
    p.attempt(0).unwrap();
    p.written(0).unwrap();
    let mut bytes = line(&init(SOURCE_SHAPED_UA));
    bytes.extend(line(
        &json!({"method":"remoteControl/status/changed","params":{"status":"disabled"}}),
    ));
    assert!(p.push(&bytes).is_err());
    assert!(p.attempt(1).is_err());
    assert_eq!(p.next_frame(), None);
}

#[test]
fn policy_and_config_sources_are_exact_prior_versions() {
    assert_eq!(POLICY, include_bytes!("outer_codex_app_server_v2.sb"));
    assert_eq!(digest(POLICY), V2_POLICY_SHA256);
    assert_eq!(
        V2_RESULT_SHA256,
        "a0b886922663f1c07d2640f918711f89b1e9649a3c0acca862605ad4db84f947"
    );
    // The original guard is shared, and its own fixed TOML/config/negative tests
    // run as part of this example. Pin its bytes against the frozen V2 source.
    let sources: Value =
        serde_json::from_slice(include_bytes!("outer_codex_app_server_v3.sources.json")).unwrap();
    assert_eq!(
        sources["commit"],
        "3d2ee51ca2d5db578f328aa75e20aa22c0197c9a"
    );
    assert_eq!(
        sources["inheritedGuardSha256"],
        digest(include_bytes!("outer_codex_app_server_v1_guard.rs"))
    );
    assert_eq!(
        sources["schemas"][0]["sha256"],
        digest(include_bytes!(
            "../../tests/fixtures/codex-0.153.4-qualification/InitializeParams.json"
        ))
    );
}
