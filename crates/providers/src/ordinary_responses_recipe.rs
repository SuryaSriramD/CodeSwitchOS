//! Separate fixed endpoint candidate at the pinned source commit. This recipe
//! does not qualify account/loaded image/containment or issue network authority.
use serde_json::{json, Value};
pub const TEMPLATE: &str = "codex-0.153.4-ordinary-responses-gateway-v1";
pub const PROVIDER: &str = "codeswitch_ordinary_http";

fn valid_base(base: &str) -> bool {
    let Some(rest) = base.strip_prefix("http://127.0.0.1:") else {
        return false;
    };
    let Some((port, path)) = rest.split_once("/codeswitch/") else {
        return false;
    };
    port.parse::<u16>()
        .is_ok_and(|n| n != 0 && n.to_string() == port)
        && path.len() == 64
        && path.bytes().all(|b| b.is_ascii_hexdigit())
}
pub fn configuration(base: &str) -> Option<String> {
    if !valid_base(base) {
        return None;
    }
    let mut text = super::recipe::configuration().replacen(
        "model_provider = \"openai\"",
        &format!("model_provider = \"{PROVIDER}\""),
        1,
    );
    text.push_str("enable_request_compression = false\n");
    text.push_str(&format!("\n[model_providers.{PROVIDER}]\nname = \"CodeSwitchOS Ordinary\"\nbase_url = \"{base}\"\nwire_api = \"responses\"\nrequires_openai_auth = true\nsupports_websockets = false\nsupports_standalone_web_search = false\nrequest_max_retries = 0\nstream_max_retries = 0\nstream_idle_timeout_ms = 60000\nwebsocket_connect_timeout_ms = 5000\n"));
    Some(text)
}
/// Exact effective configuration observation for the same original factory.
/// The returned digest is not a provider account ID, credential proof or grant.
pub(crate) fn credential_route(
    account: &Value,
    result: &Value,
    base: &str,
) -> Result<(String, String), crate::connection::ConnectionError> {
    use crate::connection::{ordinary::observe_codex_account, ConnectionError};
    use sha2::{Digest, Sha256};
    let invalid = || ConnectionError::InvalidResponse;
    if !valid_base(base) {
        return Err(invalid());
    }
    let config = result
        .get("config")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    for (key, expected) in [
        ("model_provider", PROVIDER),
        ("forced_login_method", "chatgpt"),
        ("cli_auth_credentials_store", "file"),
        ("sandbox_mode", "read-only"),
        ("approval_policy", "never"),
        ("web_search", "disabled"),
    ] {
        if config.get(key).and_then(Value::as_str) != Some(expected) {
            return Err(invalid());
        }
    }
    for key in ["chatgpt_base_url", "openai_base_url"] {
        if config.get(key).is_some_and(|v| !v.is_null()) {
            return Err(invalid());
        }
    }
    for key in ["mcp_servers", "hooks"] {
        if !config
            .get(key)
            .and_then(Value::as_object)
            .is_some_and(serde_json::Map::is_empty)
        {
            return Err(invalid());
        }
    }
    let providers = config
        .get("model_providers")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    if providers.len() != 1 {
        return Err(invalid());
    }
    let provider = providers
        .get(PROVIDER)
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    let expected = json!({"name":"CodeSwitchOS Ordinary", "base_url":base, "wire_api":"responses",
        "requires_openai_auth":true, "supports_websockets":false, "supports_standalone_web_search":false,
        "request_max_retries":0, "stream_max_retries":0, "stream_idle_timeout_ms":60000, "websocket_connect_timeout_ms":5000});
    let expected = expected.as_object().ok_or_else(invalid)?;
    if expected
        .iter()
        .any(|(key, value)| provider.get(key) != Some(value))
    {
        return Err(invalid());
    }
    for (key, value) in provider {
        if !expected.contains_key(key)
            && !(matches!(
                key.as_str(),
                "env_key"
                    | "env_key_instructions"
                    | "experimental_bearer_token"
                    | "auth"
                    | "aws"
                    | "query_params"
                    | "http_headers"
                    | "env_http_headers"
            ) && value.is_null())
        {
            return Err(invalid());
        }
    }
    let features = config
        .get("features")
        .and_then(Value::as_object)
        .ok_or_else(invalid)?;
    if features.get("skip_host_skill_discovery") != Some(&Value::Bool(true))
        || features.get("enable_request_compression") != Some(&Value::Bool(false))
        || super::recipe::DISABLED_FEATURES
            .iter()
            .any(|key| features.get(*key) != Some(&Value::Bool(false)))
        || config.get("analytics").and_then(|v| v.get("enabled")) != Some(&Value::Bool(false))
    {
        return Err(invalid());
    }
    let (observation, native_account) = observe_codex_account(account)?;
    let encoded = serde_json::to_vec(&(
        TEMPLATE,
        &observation.account_fingerprint,
        &native_account,
        configuration(base).ok_or_else(invalid)?,
    ))
    .map_err(|_| invalid())?;
    Ok((native_account, format!("{:x}", Sha256::digest(encoded))))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn base() -> String {
        format!("http://127.0.0.1:4321/codeswitch/{}", "a".repeat(64))
    }
    fn account() -> Value {
        json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture@example.test","planType":"pro"}})
    }
    fn effective() -> Value {
        let mut features = serde_json::Map::new();
        features.insert("skip_host_skill_discovery".into(), true.into());
        features.insert("enable_request_compression".into(), false.into());
        for key in super::super::recipe::DISABLED_FEATURES {
            features.insert((*key).into(), false.into());
        }
        json!({"config":{"model_provider":PROVIDER,"forced_login_method":"chatgpt","cli_auth_credentials_store":"file",
            "sandbox_mode":"read-only","approval_policy":"never","web_search":"disabled","analytics":{"enabled":false},
            "mcp_servers":{},"hooks":{},"features":features,"model_providers":{(PROVIDER):{
                "name":"CodeSwitchOS Ordinary","base_url":base(),"wire_api":"responses","requires_openai_auth":true,
                "supports_websockets":false,"supports_standalone_web_search":false,"request_max_retries":0,"stream_max_retries":0,
                "stream_idle_timeout_ms":60000,"websocket_connect_timeout_ms":5000}}}})
    }
    #[test]
    fn fixed_responses_recipe_preserves_auth_and_disables_alternate_transports() {
        let fixed = configuration(&base()).unwrap();
        assert!(fixed.starts_with(&format!("model_provider = \"{PROVIDER}\"\n")));
        assert!(fixed.contains("requires_openai_auth = true\n"));
        assert!(fixed.contains("supports_websockets = false\n"));
        assert!(fixed.contains("request_max_retries = 0\nstream_max_retries = 0\n"));
        assert!(fixed.contains("enable_request_compression = false\n"));
        for invalid in [
            "https://127.0.0.1:4321/codeswitch/x",
            "http://127.0.0.1:0/codeswitch/x",
            "http://localhost:4321/codeswitch/x",
            "http://127.0.0.1:4321/codeswitch/\"\n",
        ] {
            assert!(configuration(invalid).is_none());
        }
        assert_eq!(credential_route(&account(), &effective(), &base()).unwrap().0,
            crate::connection::ordinary::codex_credential_route(&account(), &json!({"config":{"forced_login_method":"chatgpt","model_provider":"openai","model_providers":{}}})).unwrap().0);
    }
    #[test]
    fn effective_provider_account_or_override_drift_is_not_qualified() {
        let observed = credential_route(&account(), &effective(), &base()).unwrap();
        for (key, value) in [
            ("base_url", json!("https://other.invalid")),
            ("requires_openai_auth", json!(false)),
            ("supports_websockets", json!(true)),
            ("request_max_retries", json!(1)),
            ("http_headers", json!({"Authorization":"other"})),
        ] {
            let mut current = effective();
            current["config"]["model_providers"][PROVIDER][key] = value;
            assert!(credential_route(&account(), &current, &base()).is_err());
        }
        for key in ["chatgpt_base_url", "openai_base_url"] {
            let mut current = effective();
            current["config"][key] = json!("https://other.invalid");
            assert!(credential_route(&account(), &current, &base()).is_err());
        }
        let mut current = effective();
        current["config"]["features"]["enable_request_compression"] = json!(true);
        assert!(credential_route(&account(), &current, &base()).is_err());
        let mut changed = account();
        changed["account"]["email"] = json!("other@example.test");
        assert_ne!(
            credential_route(&changed, &effective(), &base()).unwrap(),
            observed
        );
        changed["requiresOpenaiAuth"] = json!(false);
        assert!(credential_route(&changed, &effective(), &base()).is_err());
    }
}
