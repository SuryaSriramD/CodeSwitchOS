//! Native ordinary-coding credential qualification. This scope is deliberately
//! separate from containment, descendant settlement and restricted verification.
use super::inspection::MeasuredExecutable;
use super::{
    apply_report, blank, AuthenticationState, ConnectionAuthMode, ConnectionError,
    ConnectionObservation,
};
use crate::{runner::CommandSpec, ProviderKind};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const CODEX_ORDINARY_TEMPLATE: &str = "codex-0.153.4-ordinary-chatgpt-v1";
pub const CODEX_ORDINARY_VERSION: &str = "0.153.4";
/// No Deserialize or public fields: only the fixed native probe constructs this.
/// Account identity is the official report fingerprint, not an invented stable
/// provider workspace ID. Charge exposure remains unknown.
pub struct OrdinaryRuntimeQualification {
    provider: ProviderKind,
    template: &'static str,
    runtime: MeasuredExecutable,
    root: PathBuf,
    launch_digest: String,
    credential_digest: String,
    native_account: String,
    observation: ConnectionObservation,
    observed_at_ms: u64,
}
impl OrdinaryRuntimeQualification {
    pub fn observed_at_ms(&self) -> u64 {
        self.observed_at_ms
    }
    pub fn verify_codex_credentials(
        &self,
        account: &Value,
        config: &Value,
    ) -> Result<(), ConnectionError> {
        let (observation, native_account, digest) = codex_credentials(account, config)?;
        if self.provider != ProviderKind::Codex
            || self.credential_digest != digest
            || self.native_account != native_account
            || self.observation.account_fingerprint != observation.account_fingerprint
        {
            return Err(ConnectionError::InvalidResponse);
        }
        Ok(())
    }
    pub fn provider(&self) -> ProviderKind {
        self.provider
    }
    pub fn template(&self) -> &str {
        self.template
    }
    pub fn runtime(&self) -> &MeasuredExecutable {
        &self.runtime
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn launch_digest(&self) -> &str {
        &self.launch_digest
    }
    pub fn credential_digest(&self) -> &str {
        &self.credential_digest
    }
    pub fn native_account(&self) -> &str {
        &self.native_account
    }
    pub fn observation(&self) -> &ConnectionObservation {
        &self.observation
    }
}
fn digest(value: &impl serde::Serialize) -> Result<String, ConnectionError> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(|_| ConnectionError::InvalidResponse)?)
    ))
}
pub fn ordinary_launch_digest(spec: &CommandSpec) -> Result<String, ConnectionError> {
    let args = spec
        .args
        .iter()
        .map(|arg| arg.to_str().ok_or(ConnectionError::InvalidResponse))
        .collect::<Result<Vec<_>, _>>()?;
    let env = spec
        .environment
        .iter()
        .map(|(key, value)| {
            Ok((
                key.to_str().ok_or(ConnectionError::InvalidResponse)?,
                value.to_str().ok_or(ConnectionError::InvalidResponse)?,
            ))
        })
        .collect::<Result<Vec<_>, ConnectionError>>()?;
    digest(&(
        "conversationLaunchV1",
        &spec.program,
        &spec.cwd,
        args,
        env,
        spec.max_output_bytes,
    ))
}
fn validate_codex_template(spec: &CommandSpec) -> Result<(), ConnectionError> {
    let expected = [
        "app-server",
        "--stdio",
        "-c",
        "analytics.enabled=false",
        "-c",
        "model_provider=\"openai\"",
        "-c",
        "forced_login_method=\"chatgpt\"",
        "-c",
        "sandbox_workspace_write.network_access=false",
        "-c",
        "mcp_servers={}",
        "-c",
        "features.multi_agent=false",
    ];
    if spec
        .args
        .iter()
        .map(|arg| arg.to_str())
        .ne(expected.into_iter().map(Some))
        || !spec.program.is_absolute()
        || !spec.cwd.is_absolute()
        || spec.cwd.canonicalize().ok().as_ref() != Some(&spec.cwd)
        || spec.environment.keys().any(|key| {
            !matches!(
                key.to_str(),
                Some("HOME" | "PATH" | "LANG" | "LC_ALL" | "GIT_TERMINAL_PROMPT" | "TMPDIR")
            )
        })
        || ["HOME", "PATH", "LANG", "LC_ALL", "GIT_TERMINAL_PROMPT"]
            .iter()
            .any(|key| {
                spec.environment
                    .get(std::ffi::OsStr::new(key))
                    .is_none_or(|value| value.is_empty())
            })
    {
        return Err(ConnectionError::InvalidResponse);
    }
    Ok(())
}
fn codex_credentials(
    account: &Value,
    configuration: &Value,
) -> Result<(ConnectionObservation, String, String), ConnectionError> {
    let config = configuration
        .get("config")
        .and_then(Value::as_object)
        .ok_or(ConnectionError::InvalidResponse)?;
    // The exact runtime's effective config must force the built-in OpenAI OAuth
    // route. A cached ChatGPT account alone cannot satisfy this check.
    if config.get("forced_login_method").and_then(Value::as_str) != Some("chatgpt")
        || config.get("model_provider").and_then(Value::as_str) != Some("openai")
        || !config
            .get("model_providers")
            .and_then(Value::as_object)
            .is_some_and(|value| value.is_empty())
        || config
            .get("chatgpt_base_url")
            .is_some_and(|value| !value.is_null())
        || config
            .get("openai_base_url")
            .is_some_and(|value| !value.is_null())
        || account["requiresOpenaiAuth"] != true
    {
        return Err(ConnectionError::InvalidResponse);
    }
    let (observation, native_account) = observe_codex_account(account)?;
    // Persist only the allowlisted effective route and hashed identity, never
    // configuration bodies, tokens, API keys, headers or raw account details.
    let credential_digest = digest(&(
        CODEX_ORDINARY_TEMPLATE,
        &observation.account_fingerprint,
        &native_account,
        "forced-chatgpt",
        "built-in-openai",
        "no-explicit-credential-environment",
    ))?;
    Ok((observation, native_account, credential_digest))
}
/// Account report interpretation only; never a bearer/organization proof or grant.
pub(crate) fn observe_codex_account(
    account: &Value,
) -> Result<(ConnectionObservation, String), ConnectionError> {
    if account["requiresOpenaiAuth"] != true {
        return Err(ConnectionError::InvalidResponse);
    }
    let mut observation = blank(
        ProviderKind::Codex,
        true,
        Some(CODEX_ORDINARY_VERSION.into()),
    );
    apply_report(&mut observation, account)?;
    if observation.authentication != AuthenticationState::Authenticated
        || observation.auth_mode != ConnectionAuthMode::Subscription
        || observation.account_fingerprint.is_none()
    {
        return Err(ConnectionError::InvalidResponse);
    }
    let native_account = digest(
        &serde_json::json!({"type":account["account"]["type"],"email":account["account"]["email"]}),
    )?;
    Ok((observation, native_account))
}
/// Qualification is unavailable before any provider process starts. The exact
/// upstream app-server has both startup and lazy extension surfaces. Metadata
/// that never activates a lazy environment cannot qualify its denial; flags
/// that disable selected hooks/plugins do not establish native containment.
/// Keep this gate until the native metadata startup profile is reviewed and
/// its negative controls pass. Reading a later config report is not prevention.
#[derive(Debug, thiserror::Error)]
pub enum OrdinaryQualificationError {
    #[error("Ordinary coding setup is unavailable: the native metadata startup boundary has not been qualified")]
    StartupUnavailable,
    #[error(transparent)]
    Observation(#[from] ConnectionError),
}
pub fn qualify_codex_ordinary(
    spec: &CommandSpec,
) -> Result<OrdinaryRuntimeQualification, OrdinaryQualificationError> {
    validate_codex_template(spec)?;
    Err(OrdinaryQualificationError::StartupUnavailable)
}

/// A same-process credential observation is evidence only, never a qualified
/// launch or an inference grant. Native transport owners compare this digest to
/// their independently qualified exact profile before sending model input.
pub fn codex_credential_route(
    account: &Value,
    config: &Value,
) -> Result<(String, String), ConnectionError> {
    let (_, native_account, digest) = codex_credentials(account, config)?;
    Ok((native_account, digest))
}
#[cfg(test)]
mod tests {
    use super::*;
    fn account() -> Value {
        serde_json::json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture@example.test","planType":"pro"}})
    }
    fn configuration() -> Value {
        serde_json::json!({"config":{"forced_login_method":"chatgpt","model_provider":"openai","model_providers":{},"chatgpt_base_url":null}})
    }
    #[test]
    fn credential_route_needs_effective_config_not_cached_login() {
        assert!(codex_credentials(&account(), &configuration()).is_ok());
        for invalid in [serde_json::json!({}), serde_json::json!({"config":{}})] {
            assert!(codex_credentials(&account(), &invalid).is_err());
        }
        let mut config = configuration();
        config["config"]["forced_login_method"] = Value::Null;
        assert!(codex_credentials(&account(), &config).is_err());
        let mut account = account();
        account["requiresOpenaiAuth"] = Value::Bool(false);
        assert!(codex_credentials(&account, &configuration()).is_err());
    }
    #[test]
    fn custom_provider_and_endpoint_routes_never_qualify() {
        for (key, value) in [
            ("model_provider", serde_json::json!("other")),
            (
                "model_providers",
                serde_json::json!({"openai":{"base_url":"https://example.invalid","env_key":"OPENAI_API_KEY"}}),
            ),
            (
                "chatgpt_base_url",
                serde_json::json!("https://example.invalid"),
            ),
            (
                "openai_base_url",
                serde_json::json!("https://example.invalid"),
            ),
        ] {
            let mut config = configuration();
            config["config"][key] = value;
            assert!(codex_credentials(&account(), &config).is_err());
        }
    }
    #[test]
    fn unsupported_startup_never_executes_the_provided_program() {
        let root = tempfile::tempdir().unwrap();
        let marker = root.path().join("must-not-run");
        let program = root.path().join("runtime");
        std::fs::write(
            &program,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        let spec = CommandSpec {
            program,
            args: [
                "app-server",
                "--stdio",
                "-c",
                "analytics.enabled=false",
                "-c",
                "model_provider=\"openai\"",
                "-c",
                "forced_login_method=\"chatgpt\"",
                "-c",
                "sandbox_workspace_write.network_access=false",
                "-c",
                "mcp_servers={}",
                "-c",
                "features.multi_agent=false",
            ]
            .into_iter()
            .map(Into::into)
            .collect(),
            cwd: root.path().canonicalize().unwrap(),
            environment: ["HOME", "PATH", "LANG", "LC_ALL", "GIT_TERMINAL_PROMPT"]
                .into_iter()
                .map(|key| (key.into(), "fixture".into()))
                .collect(),
            max_output_bytes: 4096,
        };
        assert!(matches!(
            qualify_codex_ordinary(&spec),
            Err(OrdinaryQualificationError::StartupUnavailable)
        ));
        assert!(!marker.exists());
    }
    #[test]
    fn actual_account_changes_the_frozen_route_digest() {
        let (original_account, original_digest) =
            codex_credential_route(&account(), &configuration()).unwrap();
        let mut changed = account();
        changed["account"]["email"] = serde_json::json!("other@example.test");
        let (changed_account, changed_digest) =
            codex_credential_route(&changed, &configuration()).unwrap();
        assert_ne!(original_account, changed_account);
        assert_ne!(original_digest, changed_digest);
        assert!(!original_digest.contains("fixture"));
    }
}
