//! Conservative observations, not an attestation of the captured startup proxy.
use super::*;
use std::collections::BTreeMap;

pub(super) const PROFILE: &str = "codeswitch_outer_startup_v1";
type DirectoryIdentity = (u64, u64, u32, u32, i64, i64);
const DOMAIN: &CStr = c"com.openai.codex";
const KEYS: [&CStr; 2] = [c"config_toml_base64", c"requirements_toml_base64"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PresenceObservation {
    pub system_directory_present: bool,
    pub system_directory_identity: Option<DirectoryIdentity>,
    pub fixed_files_absent: bool,
    pub preference_keys_absent: bool,
    pub captured_proxy_directly_observed: bool,
}
fn system_absent(directory: &Path) -> Result<(bool, Option<DirectoryIdentity>)> {
    let before = match fs::symlink_metadata(directory) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((false, None)),
        Err(e) => return Err(e.into()),
    };
    if !before.is_dir() || before.uid() != 0 || before.mode() & 0o022 != 0 {
        return Err(problem("Managed configuration directory cannot be authenticated").into());
    }
    let held = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(directory)?;
    let identity = |m: &fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.mode(),
            m.uid(),
            m.mtime(),
            m.mtime_nsec(),
        )
    };
    if identity(&held.metadata()?) != identity(&before) {
        return Err(problem("Managed directory changed").into());
    }
    for name in [c"config.toml", c"requirements.toml", c"managed_config.toml"] {
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        let rc = unsafe {
            libc::fstatat(
                held.as_raw_fd(),
                name.as_ptr(),
                stat.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc == 0 {
            return Err(problem("Managed configuration present; experiment skipped").into());
        }
        if io::Error::last_os_error().raw_os_error() != Some(libc::ENOENT) {
            return Err(problem("Managed configuration absence unknown").into());
        }
    }
    if identity(&held.metadata()?) != identity(&before)
        || identity(&fs::symlink_metadata(directory)?) != identity(&before)
    {
        return Err(problem("Managed directory changed during absence check").into());
    }
    Ok((true, Some(identity(&before))))
}
// Create/get rules are kept explicit. Values are only checked for presence;
// no managed value is converted, decoded, logged or serialized.
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFStringCreateWithCString(
        allocator: *const std::ffi::c_void,
        text: *const libc::c_char,
        encoding: u32,
    ) -> *const std::ffi::c_void;
    fn CFPreferencesCopyAppValue(
        key: *const std::ffi::c_void,
        application: *const std::ffi::c_void,
    ) -> *const std::ffi::c_void;
    fn CFRelease(value: *const std::ffi::c_void);
}
struct Cf(*const std::ffi::c_void);
impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CFRelease(self.0) };
        }
    }
}
fn cf_string(value: &CStr) -> Result<Cf> {
    let result =
        Cf(unsafe { CFStringCreateWithCString(std::ptr::null(), value.as_ptr(), 0x08000100) });
    if result.0.is_null() {
        return Err(problem("Fixed preference identifier allocation failed").into());
    }
    Ok(result)
}
pub(super) fn native_presence() -> Result<PresenceObservation> {
    let (present, identity) = system_absent(Path::new("/private/etc/codex"))?;
    let domain = cf_string(DOMAIN)?;
    for key in KEYS {
        let key = cf_string(key)?;
        let value = Cf(unsafe { CFPreferencesCopyAppValue(key.0, domain.0) });
        if !value.0.is_null() {
            return Err(problem("Managed preferences present; experiment skipped").into());
        }
    }
    Ok(PresenceObservation {
        system_directory_present: present,
        system_directory_identity: identity,
        fixed_files_absent: true,
        preference_keys_absent: true,
        captured_proxy_directly_observed: false,
    })
}

pub(super) fn environment(configuration: &Path) -> Result<BTreeMap<String, String>> {
    Ok(BTreeMap::from([
        ("HOME".into(), path_parameter(&configuration.join("home"))?),
        (
            "CODEX_HOME".into(),
            path_parameter(&configuration.join("provider-home"))?,
        ),
        (
            "TMPDIR".into(),
            path_parameter(&configuration.join("runtime-tmp"))?,
        ),
        ("PATH".into(), "/usr/bin:/bin:/usr/sbin:/sbin".into()),
        ("LANG".into(), "C".into()),
    ]))
}
pub(super) fn configuration(repository: &Path, helper: &Path) -> Result<Vec<u8>> {
    let repo = path_parameter(repository)?;
    let helper = path_parameter(helper)?;
    Ok(format!(
        r#"default_permissions = "{PROFILE}"
approval_policy = "never"
web_search = "disabled"
cli_auth_credentials_store = "file"
check_for_update_on_startup = false
[analytics]
enabled = false
[features]
hooks = false
apps = false
network_proxy = false
remote_control = false
[agents]
enabled = false
[mcp_servers]
[shell_environment_policy]
inherit = "none"
[permissions.{PROFILE}.filesystem]
":root" = "deny"
":minimal" = "read"
{repo:?} = "read"
{helper:?} = "read"
[permissions.{PROFILE}.network]
enabled = false
"#
    )
    .into_bytes())
}
fn object<'a>(value: &'a Value, keys: &[&str]) -> Result<&'a serde_json::Map<String, Value>> {
    let map = value
        .as_object()
        .ok_or_else(|| problem("Configuration object required"))?;
    if map.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(problem("Unknown configuration envelope field").into());
    }
    Ok(map)
}
pub(super) fn requirements(value: &Value) -> Result<()> {
    let object = object(value, &["requirements"])?;
    if object.get("requirements") != Some(&Value::Null) {
        return Err(
            problem("Any configured requirements stop this conservative experiment").into(),
        );
    }
    Ok(())
}
// Only the explicitly guarded sections admit serializer-added keys, and only
// absent Option fields (null) or the fixed source-defined feature values below.
// These are pinned Rust serialization facts, not defaults learned from a reply.
fn fixed_section(actual: &Value, fixed: &Value, optional_null: &[&str]) -> bool {
    let (Some(got), Some(wanted)) = (actual.as_object(), fixed.as_object()) else {
        return actual == fixed;
    };
    wanted
        .iter()
        .all(|(key, value)| got.get(key) == Some(value))
        && got.iter().all(|(key, value)| {
            wanted.contains_key(key) || (optional_null.contains(&key.as_str()) && value.is_null())
        })
}
fn fixed_permissions(actual: &Value, fixed: &Value) -> bool {
    let (Some(got), Some(wanted)) = (actual.as_object(), fixed.as_object()) else {
        return false;
    };
    if got.len() != 1 || wanted.len() != 1 {
        return false;
    }
    let (Some(got), Some(wanted)) = (
        got.get(PROFILE).and_then(Value::as_object),
        wanted.get(PROFILE).and_then(Value::as_object),
    ) else {
        return false;
    };
    got.iter().all(|(key, value)| match key.as_str() {
        "filesystem" => wanted
            .get(key)
            .is_some_and(|fixed| fixed_section(value, fixed, &["glob_scan_max_depth"])),
        "network" => wanted.get(key).is_some_and(|fixed| {
            fixed_section(
                value,
                fixed,
                &[
                    "proxy_url",
                    "enable_socks5",
                    "socks_url",
                    "enable_socks5_udp",
                    "allow_upstream_proxy",
                    "dangerously_allow_non_loopback_proxy",
                    "dangerously_allow_all_unix_sockets",
                    "mode",
                    "domains",
                    "unix_sockets",
                    "allow_local_binding",
                    "mitm",
                ],
            )
        }),
        "description" | "extends" | "workspace_roots" => value.is_null(),
        _ => false,
    }) && got.contains_key("filesystem")
        && got.contains_key("network")
}
fn fixed_features(actual: &Value, fixed: &Value) -> bool {
    let (Some(got), Some(wanted)) = (actual.as_object(), fixed.as_object()) else {
        return false;
    };
    // ConfigRequestProcessor::read adds these exact feature keys; their fixed
    // defaults come from the pinned features/src/lib.rs. No model/thread RPC
    // occurs in this experiment, and these values do not prove startup state.
    let defaults = [
        ("auth_elicitation", true),
        ("background_paginated_rollout_migration", false),
        ("mcp_2026_07_28", false),
        ("memories", false),
        ("mentions_v2", true),
        ("remote_plugin", true),
        ("tool_suggest", true),
    ];
    wanted
        .iter()
        .all(|(key, value)| got.get(key) == Some(value))
        && got.iter().all(|(key, value)| {
            wanted.contains_key(key)
                || defaults
                    .iter()
                    .any(|(name, enabled)| key == name && value == &Value::Bool(*enabled))
        })
}
fn fixed_effective_section(key: &str, actual: &Value, fixed: &Value) -> bool {
    match key {
        "shell_environment_policy" => fixed_section(
            actual,
            fixed,
            &[
                "ignore_default_excludes",
                "exclude",
                "set",
                "include_only",
                "filters",
                "experimental_use_profile",
            ],
        ),
        "agents" => fixed_section(
            actual,
            fixed,
            &[
                "max_concurrent_threads_per_session",
                "max_depth",
                "default_subagent_model",
                "default_subagent_reasoning_effort",
                "job_max_runtime_seconds",
                "interrupt_message",
            ],
        ),
        "permissions" => fixed_permissions(actual, fixed),
        "features" => fixed_features(actual, fixed),
        // Includes exactly empty mcp_servers and exactly disabled analytics.
        _ => actual == fixed,
    }
}
pub(super) fn config_read(value: &Value, config_path: &Path, expected: &[u8]) -> Result<()> {
    let envelope = object(value, &["config", "layers", "origins"])?;
    let configured: toml::Value = toml::from_str(std::str::from_utf8(expected)?)?;
    let expected = serde_json::to_value(configured)?;
    let effective = envelope
        .get("config")
        .and_then(Value::as_object)
        .ok_or_else(|| problem("Missing effective configuration"))?;
    // This guards only our explicitly configured top-level sections. Other
    // top-level ConfigToml defaults are not attested, nor is the startup proxy.
    // Within each guarded section, unexpected effective entries fail closed.
    for (key, wanted) in expected
        .as_object()
        .ok_or_else(|| problem("Invalid fixed config"))?
    {
        if !effective
            .get(key)
            .is_some_and(|actual| fixed_effective_section(key, actual, wanted))
        {
            return Err(problem("Effective fixed configuration differs").into());
        }
    }
    let layers = envelope
        .get("layers")
        .and_then(Value::as_array)
        .ok_or_else(|| problem("Missing configuration layers"))?;
    if layers.is_empty() || layers.len() > 8 {
        return Err(problem("Configuration layer bound rejected").into());
    }
    let mut user = false;
    let mut session = false;
    for layer in layers {
        let layer = object(layer, &["name", "version", "config", "disabledReason"])?;
        if layer.get("disabledReason").is_some_and(|v| !v.is_null()) {
            return Err(problem("Disabled configuration layer rejected").into());
        }
        let version = layer
            .get("version")
            .and_then(Value::as_str)
            .ok_or_else(|| problem("Layer version missing"))?;
        if version.is_empty() || version.len() > 256 || version.chars().any(char::is_control) {
            return Err(problem("Layer version rejected").into());
        }
        let name = layer
            .get("name")
            .ok_or_else(|| problem("Layer source missing"))?;
        let name = object(name, &["type", "file", "profile"])?;
        match name.get("type").and_then(Value::as_str) {
            Some("user") if !user => {
                if name.get("file").and_then(Value::as_str) != config_path.to_str()
                    || name.get("profile").is_some_and(|v| !v.is_null())
                    || layer.get("config") != Some(&expected)
                {
                    return Err(problem("Original user layer mismatch").into());
                }
                user = true;
            }
            Some("sessionFlags") if !session => {
                if name.len() != 1
                    || layer.get("config") != Some(&json!({"cli_auth_credentials_store":"file"}))
                {
                    return Err(problem("Fixed session override differs").into());
                }
                session = true;
            }
            _ => return Err(problem("Unexpected managed/system/project/cloud layer").into()),
        }
    }
    if !user || !session {
        return Err(problem("Fixed user and session layers required").into());
    }
    let origins = envelope
        .get("origins")
        .and_then(Value::as_object)
        .ok_or_else(|| problem("Origins missing"))?;
    if origins.len() > 256 {
        return Err(problem("Origins limit").into());
    }
    for (key, origin) in origins {
        if key.len() > 1024 {
            return Err(problem("Origin key bound").into());
        }
        let origin = object(origin, &["name", "version"])?;
        let source = origin
            .get("name")
            .ok_or_else(|| problem("Origin source missing"))?;
        if !layers.iter().any(|layer| {
            layer.get("name") == Some(source) && layer.get("version") == origin.get("version")
        }) {
            return Err(problem("Origin not in authenticated fixed layer set").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    pub(super) fn response() -> (Value, Vec<u8>, PathBuf) {
        let path = PathBuf::from("/private/tmp/research/config/provider-home/config.toml");
        let bytes = configuration(
            Path::new("/private/tmp/research/fixture/repository"),
            Path::new("/private/tmp/build/codeswitch-runner"),
        )
        .unwrap();
        let config: toml::Value = toml::from_str(std::str::from_utf8(&bytes).unwrap()).unwrap();
        let v = serde_json::to_value(config).unwrap();
        (
            json!({"config":v,"origins":{},"layers":[
                {"name":{"type":"sessionFlags"},"version":"session-fixed","config":{"cli_auth_credentials_store":"file"}},
                {"name":{"type":"user","file":path},"version":"user-fixed","config":v}
            ]}),
            bytes,
            path,
        )
    }
    #[test]
    fn frozen_config_and_layer_semantics_accept_exact_only() {
        let (v, b, p) = response();
        config_read(&v, &p, &b).unwrap();
        for path in [
            "/config/features/network_proxy",
            "/config/features/hooks",
            "/config/permissions/codeswitch_outer_startup_v1/network/enabled",
        ] {
            let mut x = v.clone();
            *x.pointer_mut(path).unwrap() = json!(true);
            assert!(config_read(&x, &p, &b).is_err());
        }
        let mut x = v.clone();
        x["layers"][1]["name"]["file"] = json!("/foreign/config.toml");
        assert!(config_read(&x, &p, &b).is_err());
        let mut x = v.clone();
        x["layers"][1]["name"]["type"] = json!("mdm");
        assert!(config_read(&x, &p, &b).is_err());
        let mut x = v;
        x["layers"][0]["config"] = json!({"ignore_managed_requirements":true});
        assert!(config_read(&x, &p, &b).is_err());
    }
    #[test]
    fn only_explicit_null_requirements_pass() {
        requirements(&json!({"requirements":null})).unwrap();
        for x in [
            json!({}),
            json!({"requirements":{}}),
            json!({"requirements":{"network":{"enabled":false}}}),
            json!({"requirements":null,"extra":false}),
        ] {
            assert!(requirements(&x).is_err());
        }
    }
    #[test]
    fn config_never_requests_credentials_network_or_ambient_environment() {
        let (_, bytes, _) = response();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("inherit = \"none\""));
        assert!(text.contains("network_proxy = false"));
        let e = environment(Path::new("/private/tmp/config")).unwrap();
        assert_eq!(e.len(), 5);
        assert_ne!(e["TMPDIR"], "/private/tmp/research/fixture/tmp");
    }
    #[test]
    fn reviewed_config_golden_predates_any_native_response() {
        let (_, bytes, _) = response();
        assert_eq!(
            bytes,
            include_bytes!("outer_codex_app_server_v1.synthetic.toml")
        );
    }
    #[test]
    fn only_pinned_null_defaults_and_feature_values_are_allowed() {
        let (mut v, b, p) = response();
        v["config"]["shell_environment_policy"]["exclude"] = Value::Null;
        v["config"]["shell_environment_policy"]["set"] = Value::Null;
        v["config"]["agents"]["max_depth"] = Value::Null;
        v["config"]["permissions"][PROFILE]["filesystem"]["glob_scan_max_depth"] = Value::Null;
        v["config"]["permissions"][PROFILE]["network"]["proxy_url"] = Value::Null;
        v["config"]["features"]["tool_suggest"] = json!(true);
        v["config"]["features"]["memories"] = json!(false);
        config_read(&v, &p, &b).unwrap();
        v["config"]["features"]["memories"] = json!(true);
        assert!(config_read(&v, &p, &b).is_err());
    }
    #[test]
    fn effective_mcp_and_environment_injection_rejected_with_unchanged_layers() {
        let (v, b, p) = response();
        for (section, key, injected) in [
            ("mcp_servers", "unexpected", json!({"command":"/foreign"})),
            (
                "shell_environment_policy",
                "set",
                json!({"TOKEN":"unexpected"}),
            ),
            ("shell_environment_policy", "set", json!({})),
            ("shell_environment_policy", "exclude", json!([])),
            (
                "shell_environment_policy",
                "ignore_default_excludes",
                json!(true),
            ),
            ("shell_environment_policy", "unreviewed", Value::Null),
            ("agents", "foreign_role", json!({"config_file":"/foreign"})),
            ("analytics", "unreviewed", json!(false)),
            ("features", "unreviewed", json!(false)),
        ] {
            let mut x = v.clone();
            x["config"][section][key] = injected;
            assert_eq!(x["layers"], v["layers"]);
            assert!(config_read(&x, &p, &b).is_err(), "{section}.{key}");
        }
    }
    #[test]
    fn effective_permission_expansion_rejected_with_unchanged_layers() {
        let (v, b, p) = response();
        for (section, key, injected) in [
            ("filesystem", "/foreign", json!("read")),
            ("filesystem", "glob_scan_max_depth", json!(3)),
            ("network", "proxy_url", json!("http://localhost:1")),
            ("network", "allow_local_binding", json!(true)),
        ] {
            let mut x = v.clone();
            x["config"]["permissions"][PROFILE][section][key] = injected;
            assert!(config_read(&x, &p, &b).is_err());
        }
        let mut x = v;
        x["config"]["permissions"]["extra"] = json!({});
        assert!(config_read(&x, &p, &b).is_err());
    }
    #[test]
    fn origins_and_layer_cardinality_are_bounded_and_exact() {
        let (v, b, p) = response();
        let mut duplicate = v.clone();
        duplicate["layers"]
            .as_array_mut()
            .unwrap()
            .push(v["layers"][1].clone());
        assert!(config_read(&duplicate, &p, &b).is_err());
        let mut foreign = v.clone();
        foreign["origins"] = json!({"network":{"name":{"type":"mdm"},"version":"foreign"}});
        assert!(config_read(&foreign, &p, &b).is_err());
        let mut unknown = v;
        unknown["layers"][0]["unreviewed"] = json!(true);
        assert!(config_read(&unknown, &p, &b).is_err());
    }
}
