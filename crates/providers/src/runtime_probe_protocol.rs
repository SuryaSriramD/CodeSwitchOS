//! Fixed zero-model Codex inspection state machine for an externally managed runner.
//! It cannot create threads, turns, auth refreshes or server-request responses.
use super::{
    apply_report, blank,
    inspection::{summarize_configuration, CodexConfigurationSummary},
    status_protocol::{classify_message, StatusMessage},
    AuthenticationState, ConnectionAuthMode, ConnectionError,
};
use crate::{codex_initialize, codex_initialized, JsonLineDecoder, ProviderKind};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const MAX_PROBE_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_MESSAGES: usize = 128;

/// Trusted local construction only. No process or credential file is opened.
/// The caller must freshly authorize and measure the exact executable and cwd.
pub fn fixed_codex_probe_spec(
    executable: PathBuf,
    cwd: PathBuf,
) -> Result<crate::runner::CommandSpec, ConnectionError> {
    if !executable.is_absolute() || !cwd.is_absolute() {
        return Err(ConnectionError::InvalidResponse);
    }
    let mut spec = super::transport::status_spec(ProviderKind::Codex, executable);
    spec.environment.retain(|name, _| {
        matches!(
            name.to_str(),
            Some(
                "HOME"
                    | "PATH"
                    | "USER"
                    | "LOGNAME"
                    | "TMPDIR"
                    | "LANG"
                    | "LC_ALL"
                    | "CODEX_HOME"
                    | "CODEX_API_KEY"
                    | "CODEX_ACCESS_TOKEN"
                    | "OPENAI_API_KEY"
                    | "OPENAI_BASE_URL"
                    | "OPENAI_ORG_ID"
                    | "OPENAI_PROJECT_ID"
            )
        )
    });
    spec.cwd = cwd;
    spec.max_output_bytes = 64 * 1024;
    Ok(spec)
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProbeRequestKind {
    Initialize,
    Initialized,
    AccountBefore,
    Configuration,
    AccountAfter,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProbeResponseKind {
    InitializeCompatible,
    AccountBefore,
    Configuration,
    AccountAfter,
}
/// Only the fixed protocol can construct outbound bytes.
pub struct ProbeFrame {
    kind: ProbeRequestKind,
    bytes: Vec<u8>,
}
impl ProbeFrame {
    pub fn kind(&self) -> ProbeRequestKind {
        self.kind
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexProbeFacts {
    pub authentication: AuthenticationState,
    pub auth_mode: ConnectionAuthMode,
    pub account_fingerprint: Option<String>,
    pub account_reports_equal: bool,
    pub configuration: CodexConfigurationSummary,
    pub model_requests_sent: u64,
    pub credential_precedence_verified: bool,
    pub execution_eligible: bool,
}

pub struct CodexProbeProtocol {
    decoder: JsonLineDecoder,
    cwd: PathBuf,
    app_version: String,
    runtime_version: String,
    next: u8,
    expected: Option<u64>,
    account: Option<Value>,
    config: Option<Value>,
    reported_auth_modes: Vec<Option<String>>,
    bytes: usize,
    messages: usize,
    failed: bool,
}
impl CodexProbeProtocol {
    pub fn new(
        cwd: &Path,
        app_version: &str,
        runtime_version: &str,
    ) -> Result<Self, ConnectionError> {
        if !cwd.is_absolute()
            || cwd.to_str().is_none()
            || [app_version, runtime_version]
                .into_iter()
                .any(|s| s.is_empty() || s.len() > 128 || s.chars().any(char::is_control))
        {
            return Err(ConnectionError::InvalidResponse);
        }
        Ok(Self {
            decoder: JsonLineDecoder::default(),
            cwd: cwd.into(),
            app_version: app_version.into(),
            runtime_version: runtime_version.into(),
            next: 0,
            expected: None,
            account: None,
            config: None,
            reported_auth_modes: vec![],
            bytes: 0,
            messages: 0,
            failed: false,
        })
    }
    pub fn next_frame(&mut self) -> Result<Option<ProbeFrame>, ConnectionError> {
        if self.failed {
            return Err(ConnectionError::StreamClosed);
        }
        if self.expected.is_some() || self.next == 5 {
            return Ok(None);
        }
        let (kind, frame, expected) = match self.next {
            0 => (
                ProbeRequestKind::Initialize,
                codex_initialize(0, &self.app_version),
                Some(0),
            ),
            1 => (ProbeRequestKind::Initialized, codex_initialized(), None),
            2 => (
                ProbeRequestKind::AccountBefore,
                json!({"id":1,"method":"account/read","params":{"refreshToken":false}}),
                Some(1),
            ),
            3 => (
                ProbeRequestKind::Configuration,
                json!({"id":2,"method":"config/read","params":{"includeLayers":false,"cwd":self.cwd}}),
                Some(2),
            ),
            4 => (
                ProbeRequestKind::AccountAfter,
                json!({"id":3,"method":"account/read","params":{"refreshToken":false}}),
                Some(3),
            ),
            _ => return Err(ConnectionError::InvalidResponse),
        };
        let mut bytes = serde_json::to_vec(&frame).map_err(|_| ConnectionError::InvalidResponse)?;
        bytes.push(b'\n');
        self.expected = expected;
        if expected.is_none() {
            self.next += 1;
        }
        Ok(Some(ProbeFrame { kind, bytes }))
    }
    pub fn accept_stdout(
        &mut self,
        bytes: &[u8],
    ) -> Result<Vec<ProbeResponseKind>, ConnectionError> {
        let result = self.accept_inner(bytes);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    pub fn accept_stderr(&mut self, count: usize) -> Result<(), ConnectionError> {
        self.bytes = self.bytes.saturating_add(count);
        if self.failed || self.bytes > MAX_PROBE_OUTPUT_BYTES {
            self.failed = true;
            return Err(ConnectionError::OutputLimit);
        }
        Ok(())
    }
    fn accept_inner(&mut self, bytes: &[u8]) -> Result<Vec<ProbeResponseKind>, ConnectionError> {
        self.accept_stderr(bytes.len())?;
        let frames = self
            .decoder
            .push(bytes)
            .map_err(|_| ConnectionError::InvalidResponse)?;
        let expected = self.expected;
        let mut response = None;
        for mut bytes in frames {
            self.messages += 1;
            if self.messages > MAX_MESSAGES {
                bytes.fill(0);
                return Err(ConnectionError::OutputLimit);
            }
            let parsed = serde_json::from_slice(&bytes);
            bytes.fill(0);
            match classify_message(
                parsed.map_err(|_| ConnectionError::InvalidResponse)?,
                expected,
                response.is_some(),
                false,
            )? {
                StatusMessage::Response(value) => response = Some(value),
                StatusMessage::AccountUpdated(mode) => self.reported_auth_modes.push(mode),
                StatusMessage::Notification => {}
                StatusMessage::ServerRequest(_) => return Err(ConnectionError::RequestRejected),
            }
        }
        let Some(value) = response else {
            return Ok(vec![]);
        };
        let kind = match expected {
            Some(0) => {
                if !value.is_object()
                    || ["userAgent", "platformFamily", "platformOs", "codexHome"]
                        .into_iter()
                        .any(|key| !value[key].is_string())
                {
                    return Err(ConnectionError::InvalidResponse);
                }
                ProbeResponseKind::InitializeCompatible
            }
            Some(1) => {
                let mut observation = blank(
                    ProviderKind::Codex,
                    true,
                    Some(self.runtime_version.clone()),
                );
                apply_report(&mut observation, &value)?;
                self.account = Some(value);
                ProbeResponseKind::AccountBefore
            }
            Some(2) => {
                summarize_configuration(&value).map_err(|_| ConnectionError::InvalidResponse)?;
                self.config = Some(value);
                ProbeResponseKind::Configuration
            }
            Some(3) => {
                if self.account.as_ref() != Some(&value) {
                    return Err(ConnectionError::InvalidResponse);
                }
                ProbeResponseKind::AccountAfter
            }
            _ => return Err(ConnectionError::ResponseMismatch),
        };
        self.expected = None;
        self.next += 1;
        Ok(vec![kind])
    }
    pub fn responses_complete(&self) -> bool {
        !self.failed && self.next == 5 && self.expected.is_none()
    }
    /// Call only after valid managed-runner terminal/EOF. Framing and account
    /// notifications remain checked through the final stdout byte.
    pub fn finish(self) -> Result<CodexProbeFacts, ConnectionError> {
        if !self.responses_complete() {
            return Err(ConnectionError::StreamClosed);
        }
        self.decoder
            .finish()
            .map_err(|_| ConnectionError::InvalidResponse)?;
        let account = self.account.ok_or(ConnectionError::InvalidResponse)?;
        if account["account"]["type"] == "chatgpt"
            && self
                .reported_auth_modes
                .iter()
                .any(|m| m.as_deref() != Some("chatgpt"))
        {
            return Err(ConnectionError::InvalidResponse);
        }
        let mut observation = blank(ProviderKind::Codex, true, Some(self.runtime_version));
        apply_report(&mut observation, &account)?;
        Ok(CodexProbeFacts {
            authentication: observation.authentication,
            auth_mode: observation.auth_mode,
            account_fingerprint: observation.account_fingerprint,
            account_reports_equal: true,
            configuration: summarize_configuration(
                &self.config.ok_or(ConnectionError::InvalidResponse)?,
            )
            .map_err(|_| ConnectionError::InvalidResponse)?,
            model_requests_sent: 0,
            credential_precedence_verified: false,
            execution_eligible: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn protocol() -> CodexProbeProtocol {
        CodexProbeProtocol::new(Path::new("/managed/repo"), "fixture", "0.153.4").unwrap()
    }
    fn initialized() -> Value {
        json!({"userAgent":"fixture","platformFamily":"unix","platformOs":"macos","codexHome":"PRIVATE-HOME"})
    }
    fn account() -> Value {
        json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"probe@example.test","planType":"pro","token":"RAW-PRIVATE-SECRET"}})
    }
    fn respond(p: &mut CodexProbeProtocol, id: u64, result: Value) {
        let line = format!("{}\n", json!({"id":id,"result":result}));
        for byte in line.as_bytes() {
            p.accept_stdout(&[*byte]).unwrap();
        }
    }
    #[test]
    fn fixed_frames_fragmented_responses_and_allowlisted_facts_do_not_grant_qualification() {
        let mut p = protocol();
        let mut outbound = vec![];
        outbound.push(p.next_frame().unwrap().unwrap());
        respond(&mut p, 0, initialized());
        outbound.push(p.next_frame().unwrap().unwrap());
        outbound.push(p.next_frame().unwrap().unwrap());
        respond(&mut p, 1, account());
        outbound.push(p.next_frame().unwrap().unwrap());
        respond(
            &mut p,
            2,
            json!({"config":{"sandbox_mode":"read-only","approval_policy":"on-request","mcp_servers":{"private":{"command":"RAW-PRIVATE-SECRET"}}}}),
        );
        outbound.push(p.next_frame().unwrap().unwrap());
        respond(&mut p, 3, account());
        assert!(p.next_frame().unwrap().is_none());
        let methods = outbound
            .iter()
            .map(|f| serde_json::from_slice::<Value>(f.bytes()).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            methods
                .iter()
                .map(|v| v["method"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "initialize",
                "initialized",
                "account/read",
                "config/read",
                "account/read"
            ]
        );
        assert_eq!(methods[2]["params"], json!({"refreshToken":false}));
        assert_eq!(
            methods[3]["params"],
            json!({"includeLayers":false,"cwd":"/managed/repo"})
        );
        assert_eq!(methods[4]["params"], json!({"refreshToken":false}));
        let facts = p.finish().unwrap();
        assert_eq!(facts.model_requests_sent, 0);
        assert!(!facts.execution_eligible && !facts.credential_precedence_verified);
        let encoded = serde_json::to_string(&facts).unwrap();
        for secret in ["RAW-PRIVATE-SECRET", "PRIVATE-HOME", "probe@example.test"] {
            assert!(!encoded.contains(secret));
        }
    }
    #[test]
    fn requests_wrong_responses_bounds_and_late_partial_frames_fail_closed() {
        for bytes in [
            br#"{"id":0,"result":{},"error":{}}"#.as_slice(),
            br#"{"id":9,"result":{}}"#,
            br#"{"id":8,"method":"account/chatgptAuthTokens/refresh","params":{}}"#,
            br#"{"method":"tool/approve","id":"ask"}"#,
        ] {
            let mut p = protocol();
            p.next_frame().unwrap();
            let mut line = bytes.to_vec();
            line.push(b'\n');
            assert!(p.accept_stdout(&line).is_err());
            assert!(p.next_frame().is_err());
        }
        let mut p = protocol();
        assert!(p.accept_stderr(MAX_PROBE_OUTPUT_BYTES + 1).is_err());
        assert!(p.next_frame().is_err());
        let mut p = protocol();
        p.next_frame().unwrap();
        p.accept_stdout(b"{\"id\":0").unwrap();
        assert!(p.finish().is_err());
    }
    #[test]
    fn changed_account_and_contradictory_late_notification_reject_completed_sequence() {
        for mode in 0..2 {
            let mut p = protocol();
            p.next_frame().unwrap();
            respond(&mut p, 0, initialized());
            p.next_frame().unwrap();
            p.next_frame().unwrap();
            respond(&mut p, 1, account());
            p.next_frame().unwrap();
            respond(&mut p, 2, json!({"config":{}}));
            p.next_frame().unwrap();
            if mode == 0 {
                let mut changed = account();
                changed["account"]["email"] = json!("other@example.test");
                let bytes = format!("{}\n", json!({"id":3,"result":changed}));
                assert!(p.accept_stdout(bytes.as_bytes()).is_err());
            } else {
                respond(&mut p, 3, account());
                p.accept_stdout(
                    b"{\"method\":\"account/updated\",\"params\":{\"authMode\":\"apiKey\"}}\n",
                )
                .unwrap();
            }
            assert!(p.finish().is_err());
        }
    }
}
