use super::*;
use super::{guard as actual_guard, protocol as actual_protocol};

// Frozen references keep their own two-layer guard. The actual V4 protocol
// separately runs its full-handshake/requirements tests with three layers.
use super::frozen_guard as guard;
#[path = "outer_codex_app_server_v3_tests.rs"]
mod frozen_v3_tests;
#[path = "outer_codex_app_server_v3_protocol.rs"]
mod protocol;

fn response() -> (Value, Vec<u8>, PathBuf) {
    let path = PathBuf::from("/private/tmp/research/config/provider-home/config.toml");
    let bytes = actual_guard::configuration(
        Path::new("/private/tmp/research/fixture/repository"),
        Path::new("/private/tmp/build/codeswitch-runner"),
    )
    .unwrap();
    let config: toml::Value = toml::from_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
    let config = serde_json::to_value(config).unwrap();
    let session = json!({"cli_auth_credentials_store":"file"});
    let user_version = format!("sha256:{}", digest(&serde_json::to_vec(&config).unwrap()));
    let session_version = format!("sha256:{}", digest(&serde_json::to_vec(&session).unwrap()));
    (
        json!({"config":config,"origins":{
            "approval_policy":{"name":{"type":"user","file":path,"profile":null},"version":user_version},
            "cli_auth_credentials_store":{"name":{"type":"sessionFlags"},"version":session_version}
        },"layers":[
            {"name":{"type":"sessionFlags"},"version":session_version,"config":session},
            {"name":{"type":"user","file":path,"profile":null},"version":user_version,"config":config},
            {"name":{"type":"system","file":"/etc/codex/config.toml"},"version":actual_guard::EMPTY_SYSTEM_VERSION,"config":{}}
        ]}),
        bytes,
        path,
    )
}

#[test]
fn source_shaped_empty_system_layer_accepts_without_mutating_raw_response() {
    let (value, bytes, path) = response();
    let original = value.clone();
    assert!(frozen_guard::config_read(&value, &path, &bytes).is_err());
    actual_guard::config_read(&value, &path, &bytes).unwrap();
    assert_eq!(value, original);
    assert_eq!(value["layers"].as_array().unwrap().len(), 3);
    let mut explicit_null = value;
    explicit_null["layers"][2]["disabledReason"] = Value::Null;
    actual_guard::config_read(&explicit_null, &path, &bytes).unwrap();
}

#[test]
fn empty_version_is_the_pinned_canonical_object_hash() {
    assert_eq!(serde_json::to_vec(&json!({})).unwrap(), b"{}");
    assert_eq!(
        actual_guard::EMPTY_SYSTEM_VERSION,
        format!("sha256:{}", digest(b"{}"))
    );
    assert_ne!(
        actual_guard::EMPTY_SYSTEM_VERSION,
        format!("sha256:{}", digest(b""))
    );
}

#[test]
fn only_exact_empty_system_shape_path_and_version_are_allowed() {
    let (value, bytes, path) = response();
    for (pointer, replacement) in [
        (
            "/layers/2/config",
            json!({"features":{"network_proxy":true}}),
        ),
        (
            "/layers/2/config",
            json!({"proxy_url":"http://127.0.0.1:1"}),
        ),
        ("/layers/2/config", Value::Null),
        ("/layers/2/config", json!([])),
        (
            "/layers/2/name/file",
            json!("/private/etc/codex/config.toml"),
        ),
        ("/layers/2/name/file", json!("/etc/codex/requirements.toml")),
        ("/layers/2/name/type", json!("mdm")),
        ("/layers/2/version", json!("sha256:wrong")),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        assert!(
            actual_guard::config_read(&changed, &path, &bytes).is_err(),
            "{pointer}"
        );
    }
    for (pointer, key, replacement) in [
        ("/layers/2", "disabledReason", json!("untrusted")),
        ("/layers/2", "extra", Value::Null),
        ("/layers/2/name", "profile", Value::Null),
    ] {
        let mut changed = value.clone();
        changed
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert(key.into(), replacement);
        assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    }
}

#[test]
fn missing_duplicate_extra_or_reordered_layers_are_rejected() {
    let (value, bytes, path) = response();
    for index in 0..3 {
        let mut changed = value.clone();
        changed["layers"].as_array_mut().unwrap().remove(index);
        assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
        let mut changed = value.clone();
        let duplicate = changed["layers"][index].clone();
        changed["layers"].as_array_mut().unwrap().push(duplicate);
        assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    }
    let mut changed = value;
    changed["layers"].as_array_mut().unwrap().swap(0, 1);
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
}

#[test]
fn an_empty_system_layer_cannot_contribute_any_origin() {
    let (mut value, bytes, path) = response();
    value["origins"]["approval_policy"] = json!({
        "name":{"type":"system","file":"/etc/codex/config.toml"},
        "version":actual_guard::EMPTY_SYSTEM_VERSION
    });
    assert!(actual_guard::config_read(&value, &path, &bytes).is_err());
}

#[test]
fn immutable_guard_still_checks_original_user_session_and_origin_binding() {
    let (value, bytes, path) = response();
    for (pointer, replacement) in [
        ("/layers/1/name/file", json!("/foreign/config.toml")),
        ("/layers/1/config/approval_policy", json!("on-request")),
        (
            "/layers/0/config/cli_auth_credentials_store",
            json!("keyring"),
        ),
        ("/origins/approval_policy/version", json!("foreign")),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    }
    let mut changed = value;
    changed["unknown"] = Value::Null;
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
}

#[test]
fn empty_layer_does_not_weaken_effective_control_checks() {
    let (value, bytes, path) = response();
    for (pointer, replacement) in [
        ("/config/features/network_proxy", json!(true)),
        ("/config/mcp_servers", json!({"injected":{}})),
        (
            "/config/shell_environment_policy",
            json!({"inherit":"none","set":{"EXTRA":"value"}}),
        ),
        (
            "/config/permissions/codeswitch_outer_startup_v1/network/enabled",
            json!(true),
        ),
        ("/config/agents", json!({"enabled":false,"extra":null})),
    ] {
        let mut changed = value.clone();
        *changed.pointer_mut(pointer).unwrap() = replacement;
        assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    }
}

#[test]
fn reduced_view_is_bounded_before_cloning() {
    let (value, bytes, path) = response();
    let mut changed = value.clone();
    changed["config"]["outside_guard"] = Value::Array(vec![Value::Null; 257]);
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    let mut changed = value.clone();
    changed["config"]["outside_guard"] = json!({"x".repeat(1025):null});
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    let mut changed = value.clone();
    changed["config"]["outside_guard"] = json!("x".repeat(32769));
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    let mut changed = value.clone();
    changed["config"]["outside_guard"] = json!(["\n".repeat(20000), "\n".repeat(20000)]);
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    let mut changed = value.clone();
    changed["config"]["outside_guard"] =
        Value::Array(vec![Value::Array(vec![Value::Null; 32]); 129]);
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
    let mut changed = value;
    let mut nested = Value::Null;
    for _ in 0..18 {
        nested = json!([nested]);
    }
    changed["config"]["outside_guard"] = nested;
    assert!(actual_guard::config_read(&changed, &path, &bytes).is_err());
}

#[test]
fn duplicate_layer_fields_are_rejected_by_the_unchanged_wire_parser() {
    for raw in [
        br#"{"layers":[{"config":{},"config":{}}]}"#.as_slice(),
        br#"{"layers":[{"name":{"type":"system","type":"user"}}]}"#,
    ] {
        assert!(actual_protocol::exact_json(raw).is_err());
    }
}

#[test]
fn config_and_environment_remain_the_original_fixed_builders() {
    let (_, bytes, _) = response();
    assert_eq!(
        bytes,
        include_bytes!("outer_codex_app_server_v1.synthetic.toml")
    );
    let root = Path::new("/private/tmp/config");
    assert_eq!(
        actual_guard::environment(root).unwrap(),
        frozen_guard::environment(root).unwrap()
    );
    assert_eq!(
        actual_guard::requirements(&json!({"requirements":null})).is_ok(),
        frozen_guard::requirements(&json!({"requirements":null})).is_ok()
    );
    assert!(actual_guard::requirements(&json!({"requirements":{}})).is_err());
}

#[test]
fn v4_preserves_policy_protocol_and_frozen_guard_pins() {
    let repository = Path::new("/private/tmp/research/fixture/repository");
    let helper = Path::new("/private/tmp/build/codeswitch-runner");
    let environment = actual_guard::environment(Path::new("/private/tmp/config")).unwrap();
    let request = QualificationCanaryRequest {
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
    };
    let actual_frames =
        actual_protocol::frames(repository, helper, &request, &environment).unwrap();
    let frozen_frames = protocol::frames(repository, helper, &request, &environment).unwrap();
    assert_eq!(actual_frames.len(), 5);
    assert_eq!(actual_frames, frozen_frames);
    assert_eq!(actual_protocol::WRITE_CHUNK, protocol::WRITE_CHUNK);
    let (_, bytes, path) = response();
    let actual = actual_protocol::Protocol::new(
        environment["CODEX_HOME"].clone(),
        path.clone(),
        bytes.clone(),
        actual_frames,
    )
    .unwrap();
    let frozen = protocol::Protocol::new(
        environment["CODEX_HOME"].clone(),
        path,
        bytes,
        frozen_frames,
    )
    .unwrap();
    assert_eq!(actual.frame(0), frozen.frame(0));
    assert_eq!(
        include_str!("outer_codex_app_server_v4_protocol.rs")
            .split("#[cfg(test)]")
            .next(),
        include_str!("outer_codex_app_server_v3_protocol.rs")
            .split("#[cfg(test)]")
            .next()
    );
    assert_eq!(
        digest(POLICY),
        "43fdbe5e7b864d3e60d07fa1a971f1ea674c4fc2ebbb84eabc31f9588e003dce"
    );
    assert_eq!(
        digest(include_bytes!("outer_codex_app_server_v3_protocol.rs")),
        "969de6e152cdb5745a56b3f718ca6c40df27ca14bdf8889b83f31dc28dfcd434"
    );
    assert_eq!(
        digest(include_bytes!("outer_codex_app_server_v1_guard.rs")),
        "e61cf13581f4eef3b33ac69b2f6a39aa48e1e8e1767e8b71e8be508e72d82581"
    );
    assert_eq!(
        V3_RESULT_SHA256,
        "498c67e1e3d69871ba13a8f3e62dad0126d33a057d14f610cec37882de5819c4"
    );
}

#[test]
fn source_shaped_config_reply_still_waits_for_original_actual_write() {
    let (value, bytes, path) = response();
    let home = path.parent().unwrap().to_str().unwrap().to_owned();
    let mut parser =
        actual_protocol::Protocol::new(home.clone(), path, bytes, vec![b"{}\n".to_vec(); 5])
            .unwrap();
    let line = |v: &Value| {
        let mut b = serde_json::to_vec(v).unwrap();
        b.push(b'\n');
        b
    };
    parser.attempt(0).unwrap();
    parser.written(0).unwrap();
    parser.push(&line(&json!({"id":1,"result":{"codexHome":home,"platformFamily":"unix","platformOs":"macos","userAgent":"codeswitch_outer_research_v1/0.153.4 (Mac OS; arm64) test (codeswitch_outer_research_v1; 1)"}}))).unwrap();
    parser.attempt(1).unwrap();
    parser.written(1).unwrap();
    parser.attempt(2).unwrap();
    parser.push(&line(&json!({"id":2,"result":value}))).unwrap();
    assert_eq!(parser.next_frame(), Some(2));
    parser.written(2).unwrap();
    assert_eq!(parser.next_frame(), Some(3));
    assert!(parser.finish().is_err());
}
