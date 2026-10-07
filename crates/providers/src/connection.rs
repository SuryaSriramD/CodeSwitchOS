//! Opt-in official status observations. This module never logs in, requests
//! inference, reads credential files, or exposes a general RPC endpoint.
use crate::ProviderKind;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use thiserror::Error;

#[cfg(unix)]
#[path = "status_transport.rs"]
mod transport;

#[path = "runtime_probe_protocol.rs"]
pub mod probe;
#[path = "status_protocol.rs"]
mod status_protocol;

#[path = "runtime_inspection.rs"]
pub mod inspection;

#[path = "ordinary_qualification.rs"]
pub mod ordinary;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AuthenticationState {
    Authenticated,
    Unauthenticated,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConnectionAuthMode {
    Subscription,
    ApiOrCloud,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BillingSource {
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionObservation {
    pub provider: ProviderKind,
    pub installed: bool,
    pub version: Option<String>,
    pub authentication: AuthenticationState,
    pub auth_mode: ConnectionAuthMode,
    pub account_fingerprint: Option<String>,
    pub account_label: Option<String>,
    pub observed_at: String,
    pub billing_source: BillingSource,
    pub credential_precedence_verified: bool,
    pub execution_eligible: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ConnectionError {
    #[error("Account status is unavailable on this platform.")]
    UnsupportedPlatform,
    #[error("The provider version could not be verified. Check its native installation.")]
    VersionUnavailable,
    #[error("The provider status process could not start.")]
    StartFailed,
    #[error("The provider status check timed out. No account was connected.")]
    TimedOut,
    #[error("The provider returned an unsuccessful status check.")]
    StatusFailed,
    #[error("The provider status stream was malformed or incompatible.")]
    InvalidResponse,
    #[error("The provider status stream exceeded its bounded output limit.")]
    OutputLimit,
    #[error("The provider status stream closed before completing its response.")]
    StreamClosed,
    #[error("The provider returned an unexpected response identity.")]
    ResponseMismatch,
    #[error("The provider rejected the status request.")]
    RequestRejected,
    #[error("The provider status process could not be reconciled after stopping.")]
    CleanupFailed,
}

/// User-triggered status only. Native execution is always unavailable.
pub fn observe_connection(
    provider: ProviderKind,
) -> Result<ConnectionObservation, ConnectionError> {
    observe_impl(provider)
}

#[cfg(not(unix))]
fn observe_impl(_provider: ProviderKind) -> Result<ConnectionObservation, ConnectionError> {
    Err(ConnectionError::UnsupportedPlatform)
}

#[cfg(unix)]
fn observe_impl(provider: ProviderKind) -> Result<ConnectionObservation, ConnectionError> {
    let probe = crate::probe_runtime(provider);
    let mut observation = blank(provider, probe.installed, None);
    let Some(executable) = probe.executable else {
        observation.detail =
            "The native provider runtime is not installed on the application PATH.".into();
        return Ok(observation);
    };
    observation.version = Some(
        probe
            .version
            .filter(|version| safe_version(provider, version))
            .ok_or(ConnectionError::VersionUnavailable)?,
    );
    let spec = transport::status_spec(provider, executable);
    let report = transport::read_status(provider, &spec, std::time::Duration::from_secs(8))?;
    apply_report(&mut observation, &report)?;
    observation.observed_at = Utc::now().to_rfc3339();
    Ok(observation)
}

// A status result must not echo arbitrary version-command stdout. Until a
// prerelease format is deliberately supported, accept the stable official
// numeric format only and fail closed on logs, addresses or other text.
fn safe_version(provider: ProviderKind, version: &str) -> bool {
    let number = match provider {
        ProviderKind::Claude => version.strip_suffix(" (Claude Code)"),
        ProviderKind::Codex => version.strip_prefix("codex-cli "),
    };
    let Some(number) = number else {
        return false;
    };
    let components = number.split('.').collect::<Vec<_>>();
    components.len() == 3
        && components.iter().all(|part| {
            !part.is_empty() && part.len() <= 8 && part.bytes().all(|byte| byte.is_ascii_digit())
        })
}

fn blank(
    provider: ProviderKind,
    installed: bool,
    version: Option<String>,
) -> ConnectionObservation {
    ConnectionObservation {
        provider,
        installed,
        version,
        authentication: AuthenticationState::Unknown,
        auth_mode: ConnectionAuthMode::Unknown,
        account_fingerprint: None,
        account_label: None,
        observed_at: Utc::now().to_rfc3339(),
        billing_source: BillingSource::Unknown,
        credential_precedence_verified: false,
        execution_eligible: false,
        detail: "Authentication, effective billing and native execution remain unverified.".into(),
    }
}

fn apply_report(
    observation: &mut ConnectionObservation,
    report: &Value,
) -> Result<(), ConnectionError> {
    if !report.is_object() {
        return Err(ConnectionError::InvalidResponse);
    }
    observation.authentication = AuthenticationState::Unknown;
    observation.auth_mode = ConnectionAuthMode::Unknown;
    observation.account_fingerprint = None;
    observation.account_label = None;
    observation.billing_source = BillingSource::Unknown;
    observation.credential_precedence_verified = false;
    observation.execution_eligible = false;
    match observation.provider {
        ProviderKind::Claude => apply_claude(observation, report),
        ProviderKind::Codex => apply_codex(observation, report),
    }
}

fn apply_claude(
    observation: &mut ConnectionObservation,
    report: &Value,
) -> Result<(), ConnectionError> {
    let logged_in = report["loggedIn"]
        .as_bool()
        .ok_or(ConnectionError::InvalidResponse)?;
    let method = report["authMethod"]
        .as_str()
        .ok_or(ConnectionError::InvalidResponse)?;
    let api_provider = report["apiProvider"]
        .as_str()
        .ok_or(ConnectionError::InvalidResponse)?;
    for key in [
        "apiKeySource",
        "forcedLoginMethod",
        "email",
        "orgId",
        "subscriptionType",
    ] {
        if report
            .get(key)
            .is_some_and(|value| !value.is_null() && !value.is_string())
        {
            return Err(ConnectionError::InvalidResponse);
        }
    }
    let api_key_source = report["apiKeySource"]
        .as_str()
        .filter(|value| !value.is_empty());
    let console_forced = report["forcedLoginMethod"] == "console";
    // The installed CLI can derive loggedIn=true from a third-party configuration
    // or an auth helper alone. Neither proves a usable provider identity.
    let explicit_api = api_key_source.is_some()
        || console_forced
        || matches!(method, "api_key" | "api_key_helper" | "third_party")
        || api_provider != "firstParty";
    if explicit_api {
        observation.auth_mode = ConnectionAuthMode::ApiOrCloud;
        observation.detail = "The provider reports an API, helper, mixed-credential or cloud configuration. Credential validity and billing are unverified; this subscription connection cannot execute.".into();
        return Ok(());
    }
    if !logged_in {
        observation.authentication = AuthenticationState::Unauthenticated;
        observation.detail =
            "The native provider reports no signed-in account. This check did not start a login."
                .into();
        return Ok(());
    }
    if method == "claude.ai" {
        let subscription = report["subscriptionType"]
            .as_str()
            .filter(|value| matches!(*value, "pro" | "max" | "team" | "enterprise"));
        if subscription.is_some() {
            observation.authentication = AuthenticationState::Authenticated;
            observation.auth_mode = ConnectionAuthMode::Subscription;
            assign_identity(
                observation,
                report["email"].as_str(),
                report["orgId"].as_str(),
            );
            observation.detail = "Claude Code reports a subscription session. Only a masked identity is returned; credential precedence, current allowance, billing exposure and execution remain unverified.".into();
        } else {
            observation.detail = "Claude Code reports a session without an identifiable subscription mode. No subscription binding or execution was enabled.".into();
        }
    } else {
        observation.detail = "The provider reports an authentication mode that this observer cannot verify. No account binding or execution was enabled.".into();
    }
    Ok(())
}

fn apply_codex(
    observation: &mut ConnectionObservation,
    report: &Value,
) -> Result<(), ConnectionError> {
    let requires_auth = report["requiresOpenaiAuth"]
        .as_bool()
        .ok_or(ConnectionError::InvalidResponse)?;
    let account = &report["account"];
    if account.is_null() {
        if requires_auth {
            observation.authentication = AuthenticationState::Unauthenticated;
            observation.detail =
                "Codex reports no signed-in account. No login or token refresh was requested."
                    .into();
        } else {
            observation.detail = "The active Codex provider does not require OpenAI authentication. Its credential validity and billing source are unknown.".into();
        }
        return Ok(());
    }
    match account["type"].as_str().ok_or(ConnectionError::InvalidResponse)? {
        "chatgpt" => {
            if !requires_auth {
                observation.detail = "The selected Codex provider does not require OpenAI authentication, so its cached ChatGPT identity cannot establish the active connection.".into();
                return Ok(());
            }
            if account.get("email").is_none() { return Err(ConnectionError::InvalidResponse); }
            if !account["email"].is_null() && !account["email"].is_string() {
                return Err(ConnectionError::InvalidResponse);
            }
            if account["planType"].as_str().is_none() { return Err(ConnectionError::InvalidResponse); }
            observation.authentication = AuthenticationState::Authenticated;
            observation.auth_mode = ConnectionAuthMode::Subscription;
            assign_identity(observation, account["email"].as_str(), None);
            observation.detail = "Codex reports a ChatGPT session. The status interface does not expose a stable workspace/account ID; effective credentials, billing and native execution remain unverified.".into();
        }
        "apiKey" | "amazonBedrock" => {
            observation.auth_mode = ConnectionAuthMode::ApiOrCloud;
            observation.detail = "Codex reports an API-key or cloud configuration. This status does not validate its credentials or billing and cannot enable the subscription connector.".into();
        }
        _ => observation.detail = "Codex reports an unrecognized account mode. No account binding or execution was enabled.".into(),
    }
    Ok(())
}

fn assign_identity(
    observation: &mut ConnectionObservation,
    email: Option<&str>,
    organization: Option<&str>,
) {
    let Some(email) = email.map(str::trim).filter(|email| valid_email(email)) else {
        return;
    };
    let organization = organization.filter(|org| {
        !org.is_empty()
            && org.len() <= 128
            && org
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    });
    // Hash only identity reported by the official interface. Never hash a generic
    // label, plan tier, provider version, organization alone, or anonymous value.
    let mut hash = Sha256::new();
    hash.update(b"codeswitchos-official-identity-v1\0");
    hash.update(observation.provider.executable_name().as_bytes());
    hash.update(b"\0");
    hash.update(email.to_ascii_lowercase().as_bytes());
    if let Some(org) = organization {
        hash.update(b"\0");
        hash.update(org.as_bytes());
    }
    observation.account_fingerprint = Some(format!("{:x}", hash.finalize()));
    let (local, domain) = email.split_once('@').expect("validated identity");
    observation.account_label = Some(format!("{}***@{}***", &local[..1], &domain[..1]));
}

fn valid_email(email: &str) -> bool {
    if email.len() > 320 || !email.is_ascii() {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !domain.is_empty()
        && local
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._%+-".contains(&byte))
        && domain
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
        && domain.bytes().any(|byte| byte.is_ascii_alphanumeric())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn status_versions_never_echo_arbitrary_stdout() {
        assert!(safe_version(ProviderKind::Claude, "2.1.232 (Claude Code)"));
        assert!(safe_version(ProviderKind::Codex, "codex-cli 0.153.4"));
        for version in [
            "codex-cli user@example.test",
            "codex-cli 0.153.4\nsecret-fixture",
            "codex-cli 0.153.4-secret-fixture",
            "secret-fixture (Claude Code)",
        ] {
            assert!(!safe_version(ProviderKind::Claude, version));
            assert!(!safe_version(ProviderKind::Codex, version));
        }
    }

    #[test]
    fn official_identity_is_masked_and_provider_scoped_without_execution_claims() {
        let claude = json!({"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"fixture-user@example.test","orgId":"org-fixture","subscriptionType":"max","unexpectedToken":"secret-fixture"});
        let codex = json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture-user@example.test","planType":"pro","accessToken":"secret-fixture"}});
        let mut a = blank(ProviderKind::Claude, true, Some("fixture".into()));
        let mut b = blank(ProviderKind::Codex, true, Some("fixture".into()));
        apply_report(&mut a, &claude).unwrap();
        apply_report(&mut b, &codex).unwrap();
        assert_ne!(a.account_fingerprint, b.account_fingerprint);
        for value in [&a, &b] {
            assert_eq!(value.authentication, AuthenticationState::Authenticated);
            assert_eq!(value.auth_mode, ConnectionAuthMode::Subscription);
            assert_eq!(value.account_label.as_deref(), Some("f***@e***"));
            assert_eq!(value.account_fingerprint.as_ref().unwrap().len(), 64);
            assert!(!value.execution_eligible);
            assert!(!value.credential_precedence_verified);
            assert_eq!(value.billing_source, BillingSource::Unknown);
            let output = serde_json::to_string(value).unwrap();
            assert!(
                !output.contains("fixture-user")
                    && !output.contains("example.test")
                    && !output.contains("secret-fixture")
            );
        }
    }

    #[test]
    fn missing_or_invalid_identity_is_never_replaced_by_anonymous_fingerprint() {
        for email in [
            Value::Null,
            json!(""),
            json!("anonymous"),
            json!("user@bad@host"),
            json!("user\n@example.test"),
        ] {
            let mut observation = blank(ProviderKind::Codex, true, None);
            apply_report(&mut observation, &json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":email,"planType":"pro"}})).unwrap();
            assert!(
                observation.account_fingerprint.is_none() && observation.account_label.is_none()
            );
        }
    }

    #[test]
    fn mixed_api_and_cloud_configuration_never_claims_subscription_identity() {
        for patch in [
            json!({"apiKeySource":"ANTHROPIC_API_KEY"}),
            json!({"apiProvider":"bedrock"}),
            json!({"authMethod":"api_key_helper"}),
            json!({"forcedLoginMethod":"console"}),
        ] {
            let mut report = json!({"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max","email":"fixture@example.test"});
            report
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            let mut observation = blank(ProviderKind::Claude, true, None);
            apply_report(&mut observation, &report).unwrap();
            assert_eq!(observation.auth_mode, ConnectionAuthMode::ApiOrCloud);
            assert_eq!(observation.authentication, AuthenticationState::Unknown);
            assert!(observation.account_fingerprint.is_none());
        }
        for account in [
            json!({"type":"apiKey"}),
            json!({"type":"amazonBedrock","usesCodexManagedCredentials":false}),
        ] {
            let mut observation = blank(ProviderKind::Codex, true, None);
            apply_report(
                &mut observation,
                &json!({"requiresOpenaiAuth":false,"account":account}),
            )
            .unwrap();
            assert_eq!(observation.authentication, AuthenticationState::Unknown);
            assert_eq!(observation.auth_mode, ConnectionAuthMode::ApiOrCloud);
        }
    }

    #[test]
    fn unauthenticated_unknown_and_malformed_reports_stay_distinct() {
        let mut observation = blank(ProviderKind::Codex, true, None);
        apply_report(
            &mut observation,
            &json!({"requiresOpenaiAuth":true,"account":null}),
        )
        .unwrap();
        assert_eq!(
            observation.authentication,
            AuthenticationState::Unauthenticated
        );
        let mut observation = blank(ProviderKind::Codex, true, None);
        apply_report(
            &mut observation,
            &json!({"requiresOpenaiAuth":false,"account":null}),
        )
        .unwrap();
        assert_eq!(observation.authentication, AuthenticationState::Unknown);
        assert_eq!(
            apply_report(&mut observation, &json!({"account":null})),
            Err(ConnectionError::InvalidResponse)
        );
        let mut observation = blank(ProviderKind::Claude, true, None);
        apply_report(
            &mut observation,
            &json!({"loggedIn":false,"authMethod":"none","apiProvider":"firstParty"}),
        )
        .unwrap();
        assert_eq!(
            observation.authentication,
            AuthenticationState::Unauthenticated
        );
        assert_eq!(
            apply_report(&mut observation, &json!({"loggedIn":"false"})),
            Err(ConnectionError::InvalidResponse)
        );
    }

    #[test]
    fn cached_chatgpt_identity_is_not_active_when_provider_does_not_require_openai_auth() {
        let mut observation = blank(ProviderKind::Codex, true, None);
        let mut report = json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture@example.test","planType":"pro"}});
        apply_report(&mut observation, &report).unwrap();
        assert!(observation.account_fingerprint.is_some());
        report["requiresOpenaiAuth"] = json!(false);
        apply_report(&mut observation, &report).unwrap();
        assert_eq!(observation.authentication, AuthenticationState::Unknown);
        assert_eq!(observation.auth_mode, ConnectionAuthMode::Unknown);
        assert!(observation.account_fingerprint.is_none());
        assert!(observation.account_label.is_none());
    }
}
