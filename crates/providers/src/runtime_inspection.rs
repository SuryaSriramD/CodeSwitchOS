//! Installation-scoped observations, never qualification or launch authority.
//! Raw provider configuration, environment and credentials are not returned.
use super::{ConnectionError, ConnectionObservation};
use crate::ProviderKind;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportedSandbox {
    ReadOnly,
    WorkspaceWrite,
    FullAccess,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportedApproval {
    OnRequest,
    OnFailure,
    Untrusted,
    Never,
    Granular,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportedLogin {
    Chatgpt,
    Api,
    Unspecified,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReportedModelProvider {
    Openai,
    Other,
    Unspecified,
    Unknown,
}

/// A deliberately incomplete, allowlisted summary. Its digest cannot stand in
/// for an effective launch configuration or a native enforcement measurement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexConfigurationSummary {
    pub sandbox: ReportedSandbox,
    pub approval: ReportedApproval,
    pub forced_login: ReportedLogin,
    pub model_provider: ReportedModelProvider,
    pub workspace_network_access: Option<bool>,
    pub custom_providers_present: Option<bool>,
    pub mcp_configuration_present: Option<bool>,
    pub hooks_configuration_present: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeasuredExecutable {
    pub path: PathBuf,
    pub sha256: String,
    pub size_bytes: u64,
    // Strings preserve full native identities through JavaScript.
    pub device: String,
    pub inode: String,
    pub file_mode: u32,
    pub modified_at_ns: String,
    pub changed_at_ns: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InspectionEnvironment {
    pub credential_overrides_present: bool,
    pub provider_endpoint_overrides_present: bool,
    pub runtime_home_override_present: bool,
}

/// No Deserialize: this type is constructed only by the trusted native probe.
/// All booleans about qualification deliberately remain false.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexRuntimeInspection {
    pub provider: ProviderKind,
    pub observed_at: String,
    pub executable: MeasuredExecutable,
    pub runtime_version: String,
    pub inspection_cwd: PathBuf,
    pub environment: InspectionEnvironment,
    pub configuration: CodexConfigurationSummary,
    pub connection: ConnectionObservation,
    pub inspection_digest: String,
    pub execution_eligible: bool,
    pub credential_precedence_verified: bool,
    pub limitations: Vec<InspectionLimitation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuity_isolation:
        Option<crate::ordinary_isolation_host::ContinuityIsolationObservation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InspectionLimitation {
    InstallationScopeOnly,
    PartialConfiguration,
    MeasuredFileOnly,
    AccountIdentityIncomplete,
    CredentialPrecedenceUnverified,
    ChargeExposureUnknown,
    ContainmentUnverified,
    LifecycleUnverified,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum InspectionError {
    #[error("Codex runtime inspection is unavailable on this platform.")]
    UnsupportedPlatform,
    #[error("A supported local Codex executable could not be measured.")]
    ExecutableUnavailable,
    #[error("The Codex executable changed during inspection. Inspect it again.")]
    ExecutableChanged,
    #[error("Codex executable measurement exceeded its time limit. No execution was enabled.")]
    MeasurementTimedOut,
    #[error("Codex configuration inspection returned an incompatible response.")]
    InvalidConfiguration,
    #[error(transparent)]
    Status(#[from] ConnectionError),
}

/// Explicit user-triggered installation inspection. No login, token refresh,
/// thread/turn creation, history import, profile enrollment or config writes.
pub fn inspect_codex_runtime() -> Result<CodexRuntimeInspection, InspectionError> {
    #[cfg(unix)]
    {
        inspect_native()
    }
    #[cfg(not(unix))]
    {
        Err(InspectionError::UnsupportedPlatform)
    }
}

#[cfg(unix)]
fn inspect_native() -> Result<CodexRuntimeInspection, InspectionError> {
    use super::{apply_report, blank, safe_version, transport};
    use std::time::Duration;
    let executable =
        crate::discovery::find_executable("codex", std::env::var_os("PATH").as_deref())
            .ok_or(InspectionError::ExecutableUnavailable)?;
    let before = measure_executable(&executable)?;
    // Version output is checked through the same measured absolute path.
    let version = inspect_version(&executable)?;
    if !safe_version(ProviderKind::Codex, &version) {
        return Err(ConnectionError::VersionUnavailable.into());
    }
    let spec = transport::status_spec(ProviderKind::Codex, executable.clone());
    let environment = inspect_environment(&spec.environment);
    let (account, configuration) = transport::read_codex_inspection(&spec, Duration::from_secs(8))?;
    let configuration = summarize_configuration(&configuration)?;
    let mut connection = blank(ProviderKind::Codex, true, Some(version.clone()));
    apply_report(&mut connection, &account)?;
    let after = measure_executable(&executable)?;
    if before != after {
        return Err(InspectionError::ExecutableChanged);
    }
    let observed_at = chrono::Utc::now().to_rfc3339();
    connection.observed_at = observed_at.clone();
    // Only these allowlisted observations participate. This is explicitly NOT
    // a hash of the raw effective config, launch environment or credentials.
    let digest = Sha256::digest(
        serde_json::to_vec(&(
            &before,
            &version,
            &spec.cwd,
            &environment,
            &configuration,
            &connection.account_fingerprint,
            connection.auth_mode,
        ))
        .map_err(|_| InspectionError::InvalidConfiguration)?,
    );
    Ok(CodexRuntimeInspection {
        provider: ProviderKind::Codex,
        observed_at,
        executable: before,
        runtime_version: version,
        inspection_cwd: spec.cwd,
        environment,
        configuration,
        connection,
        inspection_digest: format!("{digest:x}"),
        execution_eligible: false,
        credential_precedence_verified: false,
        continuity_isolation: Some(
            crate::ordinary_isolation_host::observe_continuity_isolation_host(),
        ),
        limitations: vec![
            InspectionLimitation::InstallationScopeOnly,
            InspectionLimitation::PartialConfiguration,
            InspectionLimitation::MeasuredFileOnly,
            InspectionLimitation::AccountIdentityIncomplete,
            InspectionLimitation::CredentialPrecedenceUnverified,
            InspectionLimitation::ChargeExposureUnknown,
            InspectionLimitation::ContainmentUnverified,
            InspectionLimitation::LifecycleUnverified,
        ],
    })
}

#[cfg(unix)]
fn inspect_version(executable: &std::path::Path) -> Result<String, InspectionError> {
    inspect_version_with_path(executable, std::env::var_os("PATH"))
}

#[cfg(unix)]
fn inspect_version_with_path(
    executable: &std::path::Path,
    search_path: Option<std::ffi::OsString>,
) -> Result<String, InspectionError> {
    use crate::runner::{CommandSpec, NativeRunner};
    use std::{collections::BTreeMap, time::Duration};
    let mut environment = BTreeMap::new();
    if let Some(path) = search_path {
        environment.insert("PATH".into(), path);
    }
    let spec = CommandSpec {
        program: executable.to_owned(),
        args: vec!["--version".into()],
        cwd: "/".into(),
        environment,
        max_output_bytes: 4096,
    };
    let mut result = NativeRunner::spawn(&spec)
        .and_then(|runner| runner.wait(Duration::from_secs(4)))
        .map_err(|_| ConnectionError::VersionUnavailable)?;
    result.output.stderr.fill(0);
    let version = if result.status.success()
        && !result.timed_out
        && result.output.discarded_bytes == 0
        && result.output.capture_complete
    {
        std::str::from_utf8(&result.output.stdout)
            .ok()
            .filter(|v| v.len() <= 256)
            .map(|v| v.trim().to_owned())
    } else {
        None
    };
    result.output.stdout.fill(0);
    version.ok_or_else(|| ConnectionError::VersionUnavailable.into())
}

#[cfg(unix)]
fn inspect_environment(
    environment: &std::collections::BTreeMap<std::ffi::OsString, std::ffi::OsString>,
) -> InspectionEnvironment {
    let present = |name: &str| environment.contains_key(std::ffi::OsStr::new(name));
    InspectionEnvironment {
        credential_overrides_present: [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_ORG_ID",
            "OPENAI_PROJECT_ID",
            "AWS_PROFILE",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_BEARER_TOKEN_BEDROCK",
            "AWS_SHARED_CREDENTIALS_FILE",
            "AWS_CONFIG_FILE",
        ]
        .into_iter()
        .any(present),
        provider_endpoint_overrides_present: present("OPENAI_BASE_URL"),
        runtime_home_override_present: present("CODEX_HOME"),
    }
}

pub(super) fn summarize_configuration(
    result: &serde_json::Value,
) -> Result<CodexConfigurationSummary, InspectionError> {
    use serde_json::Value;
    let config = result
        .get("config")
        .and_then(Value::as_object)
        .ok_or(InspectionError::InvalidConfiguration)?;
    let value = |key: &str| config.get(key).unwrap_or(&Value::Null);
    let string = |key: &str| config.get(key).and_then(Value::as_str);
    // Absent/null collection fields are unknown, never evidence of no hooks or
    // MCP. Strings, paths, commands and arbitrary keys are never reflected.
    let configured = |key: &str| match value(key) {
        Value::Object(v) => Some(!v.is_empty()),
        Value::Array(v) => Some(!v.is_empty()),
        _ => None,
    };
    Ok(CodexConfigurationSummary {
        sandbox: match string("sandbox_mode") {
            Some("read-only") => ReportedSandbox::ReadOnly,
            Some("workspace-write") => ReportedSandbox::WorkspaceWrite,
            Some("danger-full-access") => ReportedSandbox::FullAccess,
            _ => ReportedSandbox::Unknown,
        },
        approval: match string("approval_policy") {
            Some("on-request") => ReportedApproval::OnRequest,
            Some("on-failure") => ReportedApproval::OnFailure,
            Some("untrusted") => ReportedApproval::Untrusted,
            Some("never") => ReportedApproval::Never,
            _ if value("approval_policy").get("granular").is_some_and(|v| {
                v.is_object()
                    && ["mcp_elicitations", "rules", "sandbox_approval"]
                        .into_iter()
                        .all(|key| v[key].is_boolean())
            }) =>
            {
                ReportedApproval::Granular
            }
            _ => ReportedApproval::Unknown,
        },
        forced_login: match string("forced_login_method") {
            Some("chatgpt") => ReportedLogin::Chatgpt,
            Some("api") => ReportedLogin::Api,
            _ if value("forced_login_method").is_null() => ReportedLogin::Unspecified,
            _ => ReportedLogin::Unknown,
        },
        model_provider: match string("model_provider") {
            Some("openai") => ReportedModelProvider::Openai,
            Some(_) => ReportedModelProvider::Other,
            _ if value("model_provider").is_null() => ReportedModelProvider::Unspecified,
            _ => ReportedModelProvider::Unknown,
        },
        workspace_network_access: value("sandbox_workspace_write")
            .get("network_access")
            .and_then(Value::as_bool),
        custom_providers_present: configured("model_providers"),
        mcp_configuration_present: configured("mcp_servers"),
        hooks_configuration_present: configured("hooks"),
    })
}

#[cfg(unix)]
pub(crate) fn measure_executable(
    path: &std::path::Path,
) -> Result<MeasuredExecutable, InspectionError> {
    use std::{
        fs::{self, OpenOptions},
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
        time::{Duration, Instant},
    };
    const MAX_BYTES: u64 = 512 * 1024 * 1024;
    let canonical = path
        .canonicalize()
        .map_err(|_| InspectionError::ExecutableUnavailable)?;
    if canonical != path || !path.is_absolute() {
        return Err(InspectionError::ExecutableUnavailable);
    }
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| InspectionError::ExecutableUnavailable)?;
    let before = file
        .metadata()
        .map_err(|_| InspectionError::ExecutableUnavailable)?;
    if !before.is_file()
        || before.mode() & 0o111 == 0
        || before.len() == 0
        || before.len() > MAX_BYTES
    {
        return Err(InspectionError::ExecutableUnavailable);
    }
    let stamp = |m: &fs::Metadata| {
        (
            m.dev(),
            m.ino(),
            m.len(),
            m.mode(),
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec(),
        )
    };
    // The installed macOS binary is over 200 MiB. Hashing in an unoptimized
    // debug build needs more than the four-second version-command budget.
    // Keep file size and per-pass elapsed bounds independent of the RPC timer.
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| InspectionError::ExecutableUnavailable)?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if total > MAX_BYTES {
            return Err(InspectionError::ExecutableUnavailable);
        }
        if Instant::now() > deadline {
            return Err(InspectionError::MeasurementTimedOut);
        }
        hash.update(&buffer[..count]);
    }
    let after = file
        .metadata()
        .map_err(|_| InspectionError::ExecutableChanged)?;
    let current = fs::symlink_metadata(path).map_err(|_| InspectionError::ExecutableChanged)?;
    if total != before.len() || stamp(&before) != stamp(&after) || stamp(&before) != stamp(&current)
    {
        return Err(InspectionError::ExecutableChanged);
    }
    Ok(MeasuredExecutable {
        path: canonical,
        sha256: format!("{:x}", hash.finalize()),
        size_bytes: total,
        device: before.dev().to_string(),
        inode: before.ino().to_string(),
        file_mode: before.mode(),
        modified_at_ns: format!("{}:{:09}", before.mtime(), before.mtime_nsec()),
        changed_at_ns: format!("{}:{:09}", before.ctime(), before.ctime_nsec()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn summary_never_reflects_secrets_or_claims_complete_configuration() {
        let summary = summarize_configuration(&json!({"config":{
            "sandbox_mode":"workspace-write", "approval_policy":"on-request",
            "forced_login_method":"chatgpt", "model_provider":"openai",
            "sandbox_workspace_write":{"network_access":false},
            "model_providers":{"secret-fixture":{"api_key":"secret-fixture"}},
            "mcp_servers":{"secret-fixture":{"command":"secret-fixture"}},
            "hooks":["secret-fixture"], "instructions":"secret-fixture"
        }, "origins":{"secret-fixture":"secret-fixture"}}))
        .unwrap();
        assert_eq!(summary.sandbox, ReportedSandbox::WorkspaceWrite);
        assert_eq!(summary.workspace_network_access, Some(false));
        assert_eq!(summary.custom_providers_present, Some(true));
        assert!(!serde_json::to_string(&summary)
            .unwrap()
            .contains("secret-fixture"));
    }

    #[test]
    fn absent_and_unrecognized_fields_never_assume_safe_defaults() {
        for config in [
            json!({}),
            json!({"sandbox_mode":"new-mode","approval_policy":42,
            "forced_login_method":true,"model_provider":{},"mcp_servers":"secret-fixture",
            "sandbox_workspace_write":{"network_access":"false"}}),
        ] {
            let summary = summarize_configuration(&json!({"config":config})).unwrap();
            assert_eq!(summary.sandbox, ReportedSandbox::Unknown);
            assert_eq!(summary.approval, ReportedApproval::Unknown);
            assert_eq!(summary.workspace_network_access, None);
            assert_eq!(summary.mcp_configuration_present, None);
        }
        assert_eq!(
            summarize_configuration(&json!({"config":[]})),
            Err(InspectionError::InvalidConfiguration)
        );
    }

    #[cfg(unix)]
    #[test]
    fn forwarded_credential_selectors_are_presence_only() {
        use std::{collections::BTreeMap, ffi::OsString};
        for key in [
            "OPENAI_API_KEY",
            "CODEX_API_KEY",
            "CODEX_ACCESS_TOKEN",
            "OPENAI_ORG_ID",
            "OPENAI_PROJECT_ID",
            "AWS_PROFILE",
            "AWS_ACCESS_KEY_ID",
            "AWS_SECRET_ACCESS_KEY",
            "AWS_SESSION_TOKEN",
            "AWS_BEARER_TOKEN_BEDROCK",
            "AWS_SHARED_CREDENTIALS_FILE",
            "AWS_CONFIG_FILE",
        ] {
            let environment =
                BTreeMap::from([(OsString::from(key), OsString::from("secret-fixture"))]);
            let result = inspect_environment(&environment);
            assert!(result.credential_overrides_present, "{key}");
            assert!(!serde_json::to_string(&result)
                .unwrap()
                .contains("secret-fixture"));
        }
        assert!(!inspect_environment(&BTreeMap::new()).credential_overrides_present);
    }

    #[cfg(unix)]
    #[test]
    fn executable_measurement_rejects_aliases_nonfiles_and_detects_changed_bytes() {
        use std::{
            fs,
            os::unix::fs::{symlink, PermissionsExt},
        };
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let path = root.join("codex");
        fs::write(&path, b"first").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let first = measure_executable(&path).unwrap();
        fs::write(&path, b"other").unwrap();
        let second = measure_executable(&path).unwrap();
        assert_ne!(first.sha256, second.sha256);
        symlink(&path, root.join("alias")).unwrap();
        assert!(measure_executable(&root.join("alias")).is_err());
        assert!(measure_executable(&root).is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        assert!(measure_executable(&path).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn version_probe_preserves_explicit_path_for_launcher_interpreters() {
        use std::{fs, os::unix::fs::PermissionsExt};
        let tmp = tempfile::tempdir().unwrap();
        let launcher = tmp.path().join("codex");
        let interpreter = tmp.path().join("codeswitch-version-fixture");
        fs::write(&launcher, b"#!/usr/bin/env codeswitch-version-fixture\n").unwrap();
        fs::write(
            &interpreter,
            b"#!/bin/sh\nprintf '%s\\n' 'codex-cli 0.153.4'\n",
        )
        .unwrap();
        for path in [&launcher, &interpreter] {
            fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert_eq!(
            inspect_version_with_path(&launcher, Some(tmp.path().as_os_str().to_owned())).unwrap(),
            "codex-cli 0.153.4"
        );
    }
}
