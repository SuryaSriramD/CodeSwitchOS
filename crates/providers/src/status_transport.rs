//! Private allowlisted status protocol; no arbitrary RPC or model methods are exported.
use super::{
    status_protocol::{classify_message, StatusMessage},
    ConnectionError,
};
use crate::runner::{CapturedOutput, CommandSpec, NativeRunner};
use crate::{codex_initialize, codex_initialized, JsonLineDecoder, ProviderKind};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    env,
    ffi::OsString,
    path::PathBuf,
    thread,
    time::{Duration, Instant},
};

const MAX_STATUS_BYTES: usize = 128 * 1024;
const MAX_MESSAGES: usize = 128;

pub(super) fn status_spec(provider: ProviderKind, executable: PathBuf) -> CommandSpec {
    // Explicit status-only environment. The provider owns all credential access;
    // this code never opens its settings/token files. Project settings are not
    // loaded from the selected repository because the status cwd is `/`.
    let allowed = [
        "HOME",
        "PATH",
        "USER",
        "LOGNAME",
        "TMPDIR",
        "LANG",
        "LC_ALL",
        "CODEX_HOME",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "OPENAI_API_KEY",
        "OPENAI_BASE_URL",
        "OPENAI_ORG_ID",
        "OPENAI_PROJECT_ID",
        "CLAUDE_CONFIG_DIR",
        "ANTHROPIC_API_KEY",
        "ANTHROPIC_AUTH_TOKEN",
        "ANTHROPIC_BASE_URL",
        "CLAUDE_CODE_OAUTH_TOKEN",
        "CLAUDE_CODE_USE_BEDROCK",
        "CLAUDE_CODE_USE_VERTEX",
        "CLAUDE_CODE_USE_FOUNDRY",
        "AWS_PROFILE",
        "AWS_REGION",
        "AWS_DEFAULT_REGION",
        "AWS_ACCESS_KEY_ID",
        "AWS_SECRET_ACCESS_KEY",
        "AWS_SESSION_TOKEN",
        "AWS_BEARER_TOKEN_BEDROCK",
        "AWS_SHARED_CREDENTIALS_FILE",
        "AWS_CONFIG_FILE",
        "GOOGLE_APPLICATION_CREDENTIALS",
        "ANTHROPIC_VERTEX_PROJECT_ID",
        "CLOUD_ML_REGION",
    ];
    let environment: BTreeMap<OsString, OsString> = allowed
        .into_iter()
        .filter(|name| match provider {
            ProviderKind::Codex => {
                !name.starts_with("ANTHROPIC_")
                    && !name.starts_with("CLAUDE_")
                    && !matches!(*name, "GOOGLE_APPLICATION_CREDENTIALS" | "CLOUD_ML_REGION")
            }
            ProviderKind::Claude => !name.starts_with("CODEX_") && !name.starts_with("OPENAI_"),
        })
        .filter_map(|name| env::var_os(name).map(|value| (name.into(), value)))
        .collect();
    let args = match provider {
        ProviderKind::Claude => vec!["auth".into(), "status".into(), "--json".into()],
        ProviderKind::Codex => vec![
            "app-server".into(),
            "--stdio".into(),
            "-c".into(),
            "analytics.enabled=false".into(),
        ],
    };
    CommandSpec {
        program: executable,
        args,
        cwd: "/".into(),
        environment,
        max_output_bytes: MAX_STATUS_BYTES,
    }
}

pub(super) fn read_status(
    provider: ProviderKind,
    spec: &CommandSpec,
    timeout: Duration,
) -> Result<Value, ConnectionError> {
    match provider {
        ProviderKind::Claude => {
            let mut result = NativeRunner::spawn(spec)
                .map_err(|_| ConnectionError::StartFailed)?
                .wait(timeout)
                .map_err(|_| ConnectionError::CleanupFailed)?;
            // No raw stderr participates in an error message or account result.
            result.output.stderr.fill(0);
            if result.timed_out {
                result.output.stdout.fill(0);
                return Err(ConnectionError::TimedOut);
            }
            if result.output.discarded_bytes > 0 || !result.output.capture_complete {
                result.output.stdout.fill(0);
                return Err(ConnectionError::OutputLimit);
            }
            let value: Result<Value, _> = serde_json::from_slice(&result.output.stdout);
            result.output.stdout.fill(0);
            let value = value.map_err(|_| ConnectionError::InvalidResponse)?;
            let logged_in = value["loggedIn"]
                .as_bool()
                .ok_or(ConnectionError::InvalidResponse)?;
            match (result.status.code(), logged_in) {
                (Some(0), true) | (Some(1), false) => Ok(value),
                _ => Err(ConnectionError::StatusFailed),
            }
        }
        ProviderKind::Codex => {
            let mut rpc = StatusRpc::start(spec, timeout)?;
            let initialized = rpc.request(codex_initialize(0, env!("CARGO_PKG_VERSION")), 0)?;
            if !initialized.is_object()
                || ["userAgent", "platformFamily", "platformOs", "codexHome"]
                    .into_iter()
                    .any(|key| !initialized[key].is_string())
            {
                return Err(ConnectionError::InvalidResponse);
            }
            rpc.send(&codex_initialized())?;
            let report = rpc.request(
                json!({"id":1,"method":"account/read","params":{"refreshToken":false}}),
                1,
            )?;
            rpc.finish(&report)?;
            Ok(report)
        }
    }
}

/// Fixed, zero-inference inspection sequence. Never opens a thread or executes
/// a provider-requested tool. Config values remain private to the allowlisting
/// parser; callers must not persist or render the raw result.
pub(super) fn read_codex_inspection(
    spec: &CommandSpec,
    timeout: Duration,
) -> Result<(Value, Value), ConnectionError> {
    let mut rpc = StatusRpc::start(spec, timeout)?;
    let initialized = rpc.request(codex_initialize(0, env!("CARGO_PKG_VERSION")), 0)?;
    if !initialized.is_object()
        || ["userAgent", "platformFamily", "platformOs", "codexHome"]
            .into_iter()
            .any(|key| !initialized[key].is_string())
    {
        return Err(ConnectionError::InvalidResponse);
    }
    rpc.send(&codex_initialized())?;
    let account = rpc.request(
        json!({"id":1,"method":"account/read","params":{"refreshToken":false}}),
        1,
    )?;
    let config = rpc.request(
        json!({"id":2,"method":"config/read","params":{"includeLayers":false,"cwd":spec.cwd}}),
        2,
    )?;
    // Re-observe after configuration read. Different identities/auth modes make
    // the sequence unusable; this still is not proof of future credentials.
    let final_account = rpc.request(
        json!({"id":3,"method":"account/read","params":{"refreshToken":false}}),
        3,
    )?;
    if account != final_account {
        return Err(ConnectionError::InvalidResponse);
    }
    rpc.finish(&account)?;
    Ok((account, config))
}

struct StatusRpc {
    runner: Option<NativeRunner>,
    decoder: JsonLineDecoder,
    deadline: Instant,
    bytes: usize,
    messages: usize,
    reported_auth_modes: Vec<Option<String>>,
}

impl StatusRpc {
    fn start(spec: &CommandSpec, timeout: Duration) -> Result<Self, ConnectionError> {
        Ok(Self {
            runner: Some(
                NativeRunner::spawn_private_stdio(spec)
                    .map_err(|_| ConnectionError::StartFailed)?,
            ),
            decoder: JsonLineDecoder::default(),
            deadline: Instant::now() + timeout,
            bytes: 0,
            messages: 0,
            reported_auth_modes: Vec::new(),
        })
    }

    fn send(&mut self, value: &Value) -> Result<(), ConnectionError> {
        let remaining = self.deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(ConnectionError::TimedOut);
        }
        let mut bytes = serde_json::to_vec(value).map_err(|_| ConnectionError::InvalidResponse)?;
        bytes.push(b'\n');
        self.runner
            .as_mut()
            .ok_or(ConnectionError::StreamClosed)?
            .write_private_stdin(&bytes, remaining.min(Duration::from_secs(1)))
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::TimedOut {
                    ConnectionError::TimedOut
                } else {
                    ConnectionError::StreamClosed
                }
            })
    }

    fn request(&mut self, request: Value, expected: u64) -> Result<Value, ConnectionError> {
        self.send(&request)?;
        loop {
            if Instant::now() >= self.deadline {
                return Err(ConnectionError::TimedOut);
            }
            let runner = self.runner.as_mut().ok_or(ConnectionError::StreamClosed)?;
            let exited = runner
                .poll()
                .map_err(|_| ConnectionError::StreamClosed)?
                .is_some();
            let output = runner.take_private_output();
            let closed = runner.stdout_closed();
            if let Some(response) = self.accept_output(output, Some(expected), true)? {
                return Ok(response);
            }
            if exited || closed {
                std::mem::take(&mut self.decoder)
                    .finish()
                    .map_err(|_| ConnectionError::InvalidResponse)?;
                return Err(ConnectionError::StreamClosed);
            }
            thread::sleep(Duration::from_millis(3));
        }
    }

    fn accept_output(
        &mut self,
        mut output: CapturedOutput,
        expected: Option<u64>,
        can_reply: bool,
    ) -> Result<Option<Value>, ConnectionError> {
        self.bytes = self
            .bytes
            .saturating_add(output.stdout.len())
            .saturating_add(output.stderr.len());
        output.stderr.fill(0);
        if output.discarded_bytes > 0 || self.bytes > MAX_STATUS_BYTES {
            output.stdout.fill(0);
            return Err(ConnectionError::OutputLimit);
        }
        let frames = self
            .decoder
            .push(&output.stdout)
            .map_err(|_| ConnectionError::InvalidResponse);
        output.stdout.fill(0);
        let mut response = None;
        for mut frame in frames? {
            self.messages += 1;
            if self.messages > MAX_MESSAGES {
                frame.fill(0);
                return Err(ConnectionError::OutputLimit);
            }
            let message: Result<Value, _> = serde_json::from_slice(&frame);
            frame.fill(0);
            let message = message.map_err(|_| ConnectionError::InvalidResponse)?;
            match classify_message(message, expected, response.is_some(), can_reply)? {
                StatusMessage::Response(value) => response = Some(value),
                StatusMessage::ServerRequest(id) => self.send(&json!({"id":id,"error":{"code":-32601,"message":"Status observer does not execute server requests."}}))?,
                StatusMessage::AccountUpdated(mode) => self.reported_auth_modes.push(mode),
                StatusMessage::Notification => {},
            }
        }
        Ok(response)
    }

    fn finish(mut self, report: &Value) -> Result<(), ConnectionError> {
        self.runner
            .as_mut()
            .ok_or(ConnectionError::CleanupFailed)?
            .close_private_stdin();
        let deadline = self.deadline.min(Instant::now() + Duration::from_secs(1));
        loop {
            let runner = self.runner.as_mut().ok_or(ConnectionError::CleanupFailed)?;
            let exited = runner
                .poll()
                .map_err(|_| ConnectionError::CleanupFailed)?
                .is_some();
            let output = runner.take_private_output();
            self.accept_output(output, None, false)?;
            if exited {
                break;
            }
            if Instant::now() >= deadline {
                return Err(ConnectionError::CleanupFailed);
            }
            thread::sleep(Duration::from_millis(3));
        }
        let outcome = self
            .runner
            .take()
            .ok_or(ConnectionError::CleanupFailed)?
            .wait(Duration::from_millis(100))
            .map_err(|_| ConnectionError::CleanupFailed)?;
        let complete =
            outcome.status.success() && !outcome.timed_out && outcome.output.capture_complete;
        self.accept_output(outcome.output, None, false)?;
        self.decoder
            .finish()
            .map_err(|_| ConnectionError::InvalidResponse)?;
        if !complete {
            return Err(ConnectionError::CleanupFailed);
        }
        // A contradictory account update (including external-token auth) invalidates
        // a subscription observation rather than silently choosing one identity.
        if report["account"]["type"] == "chatgpt"
            && self
                .reported_auth_modes
                .iter()
                .any(|mode| mode.as_deref() != Some("chatgpt"))
        {
            return Err(ConnectionError::InvalidResponse);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    const INITIALIZED: &str = r#"{"id":0,"result":{"userAgent":"fixture","platformFamily":"unix","platformOs":"macos","codexHome":"/fixture/codex"}}"#;
    const ACCOUNT: &str = r#"{"id":1,"result":{"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":"fixture-user@example.test","planType":"pro","unexpectedToken":"secret-fixture"}}}"#;

    fn quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
    fn emit(value: &str) -> String {
        format!("printf '%s\\n' {}\n", quote(value))
    }

    struct FixtureProcess {
        directory: tempfile::TempDir,
        spec: CommandSpec,
        provider: ProviderKind,
    }

    impl FixtureProcess {
        fn new(provider: ProviderKind, body: &str) -> Self {
            let directory = tempfile::tempdir().unwrap();
            let program = directory.path().join("fixture-runtime");
            fs::write(
                &program,
                format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$TRANSCRIPT.args\"\n{body}\n"),
            )
            .unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let mut spec = status_spec(provider, program.clone());
            // Invoke the system shell explicitly. Assessing a newly created
            // executable script on macOS can stall many parallel test children;
            // the protocol and captured provider arguments remain identical.
            spec.program = "/bin/sh".into();
            spec.args.insert(0, program.into_os_string());
            // Tests never inherit actual credential/configuration environment.
            spec.environment.clear();
            spec.environment.insert(
                "TRANSCRIPT".into(),
                directory.path().join("outbound.jsonl").into_os_string(),
            );
            Self {
                directory,
                spec,
                provider,
            }
        }

        fn args(&self) -> Vec<String> {
            fs::read_to_string(self.directory.path().join("outbound.jsonl.args"))
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn outbound(&self) -> Vec<Value> {
            fs::read_to_string(self.directory.path().join("outbound.jsonl"))
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect()
        }

        fn check(&self) -> Result<Value, ConnectionError> {
            read_status(self.provider, &self.spec, Duration::from_secs(2))
        }
    }

    fn read_frame() -> &'static str {
        "IFS= read -r frame || exit 10\nprintf '%s\\n' \"$frame\" >> \"$TRANSCRIPT\"\n"
    }

    fn codex_script(before_response: &str, response: &str, after_eof: &str) -> String {
        format!("{}{}{}{}{}{}while IFS= read -r frame; do printf '%s\\n' \"$frame\" >> \"$TRANSCRIPT\"; done\n{after_eof}\n",
            read_frame(), emit(INITIALIZED), read_frame(), read_frame(), before_response, emit(response))
    }

    fn inspection_script(config: &str, final_account: &str, after_eof: &str) -> String {
        format!("{}{}{}{}{}{}{}{}{}while IFS= read -r frame; do printf '%s\\n' \"$frame\" >> \"$TRANSCRIPT\"; done\n{after_eof}\n",
            read_frame(), emit(INITIALIZED), read_frame(), read_frame(), emit(ACCOUNT),
            read_frame(), emit(config), read_frame(), emit(final_account))
    }

    #[test]
    fn inspection_uses_only_fixed_non_inference_methods_and_no_refresh() {
        let config = r#"{"id":2,"result":{"config":{"sandbox_mode":"read-only","unknown_secret":"secret-fixture"},"origins":{}}}"#;
        let final_account = ACCOUNT.replacen("\"id\":1", "\"id\":3", 1);
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &inspection_script(config, &final_account, ""),
        );
        let result = read_codex_inspection(&fixture.spec, Duration::from_secs(2)).unwrap();
        assert_eq!(result.0["account"]["type"], "chatgpt");
        assert_eq!(result.1["config"]["sandbox_mode"], "read-only");
        let requests = fixture.outbound();
        let methods: Vec<_> = requests
            .iter()
            .map(|v| v["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods,
            [
                "initialize",
                "initialized",
                "account/read",
                "config/read",
                "account/read"
            ]
        );
        assert_eq!(requests[2]["params"], json!({"refreshToken":false}));
        assert_eq!(
            requests[3]["params"],
            json!({"includeLayers":false,"cwd":"/"})
        );
        assert_eq!(requests[4]["params"], json!({"refreshToken":false}));
    }

    #[test]
    fn inspection_rejects_identity_drift_wrong_ids_errors_and_trailing_auth_change() {
        let config = r#"{"id":2,"result":{"config":{}}}"#;
        let final_account = ACCOUNT.replacen("\"id\":1", "\"id\":3", 1);
        let drift = final_account.replace("fixture-user", "different-user");
        for (config, account, trailing, expected) in [
            (config, drift.as_str(), "", ConnectionError::InvalidResponse),
            (r#"{"id":91,"result":{"config":{}}}"#, final_account.as_str(), "", ConnectionError::ResponseMismatch),
            (r#"{"id":2,"error":{"code":-1,"message":"secret-fixture"}}"#, final_account.as_str(), "", ConnectionError::RequestRejected),
            (config, final_account.as_str(), "printf '%s\\n' '{\"method\":\"account/updated\",\"params\":{\"authMode\":\"apikey\"}}'", ConnectionError::InvalidResponse),
        ] {
            let fixture = FixtureProcess::new(ProviderKind::Codex,
                &inspection_script(config, account, trailing));
            let error = read_codex_inspection(&fixture.spec, Duration::from_secs(2)).unwrap_err();
            assert_eq!(error, expected);
            assert!(!error.to_string().contains("secret-fixture"));
        }
    }

    #[test]
    fn claude_checks_exact_status_arguments_and_accepts_documented_signed_out_exit() {
        for logged_in in [true, false] {
            let report = json!({"loggedIn":logged_in,"authMethod":if logged_in {"claude.ai"} else {"none"},"apiProvider":"firstParty","email":"fixture-user@example.test","subscriptionType":"max"});
            let fixture = FixtureProcess::new(
                ProviderKind::Claude,
                &format!(
                    "{}exit {}",
                    emit(&report.to_string()),
                    if logged_in { 0 } else { 1 }
                ),
            );
            assert_eq!(fixture.check().unwrap(), report);
            assert_eq!(fixture.args(), ["auth", "status", "--json"]);
        }
    }

    #[test]
    fn claude_rejects_malformed_and_inconsistent_exit_status_without_leaking_output() {
        for (report, exit_code, expected) in [
            (r#"{"loggedIn":true}"#, 1, ConnectionError::StatusFailed),
            (r#"{"loggedIn":false}"#, 0, ConnectionError::StatusFailed),
            (r#"{"loggedIn":true}"#, 2, ConnectionError::StatusFailed),
            (
                "secret-fixture: not JSON",
                0,
                ConnectionError::InvalidResponse,
            ),
        ] {
            let fixture = FixtureProcess::new(
                ProviderKind::Claude,
                &format!(
                    "printf 'secret-fixture\\n' >&2\n{}exit {exit_code}",
                    emit(report)
                ),
            );
            let error = fixture.check().unwrap_err();
            assert_eq!(error, expected);
            assert!(!error.to_string().contains("secret-fixture"));
        }
    }

    #[test]
    fn codex_status_protocol_has_only_three_allowlisted_methods_and_refuses_server_requests() {
        let mut extras =
            emit(r#"{"method":"future/statusNotification","params":{"token":"secret-fixture"}}"#);
        for (id, method) in [
            (41, "item/commandExecution/requestApproval"),
            (42, "account/chatgptAuthTokens/refresh"),
            (43, "future/arbitraryTool"),
        ] {
            extras.push_str(&emit(
                &json!({"id":id,"method":method,"params":{"secret":"secret-fixture"}}).to_string(),
            ));
            extras.push_str(read_frame());
        }
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &codex_script(&extras, ACCOUNT, "exit 0"),
        );
        let report = fixture.check().unwrap();
        assert_eq!(report["account"]["type"], "chatgpt");
        assert_eq!(
            fixture.args(),
            ["app-server", "--stdio", "-c", "analytics.enabled=false"]
        );
        let outbound = fixture.outbound();
        assert_eq!(outbound.len(), 6);
        let methods: Vec<_> = outbound
            .iter()
            .filter_map(|message| message["method"].as_str())
            .collect();
        assert_eq!(methods, ["initialize", "initialized", "account/read"]);
        assert_eq!(
            outbound[0]["params"]["capabilities"]["experimentalApi"],
            false
        );
        assert_eq!(outbound[2]["params"], json!({"refreshToken":false}));
        for (index, id) in [41, 42, 43].into_iter().enumerate() {
            assert_eq!(outbound[index + 3]["id"], id);
            assert_eq!(outbound[index + 3]["error"]["code"], -32601);
            assert!(outbound[index + 3].get("result").is_none());
        }
        assert!(!serde_json::to_string(&outbound)
            .unwrap()
            .contains("secret-fixture"));
    }

    #[test]
    fn mismatched_duplicate_and_late_responses_are_not_accepted_as_current_status() {
        for (response, after_eof) in [
            (
                ACCOUNT.replace("\"id\":1", "\"id\":9"),
                "exit 0".to_string(),
            ),
            (
                ACCOUNT.replace("\"id\":1", "\"id\":\"1\""),
                "exit 0".to_string(),
            ),
            (format!("{ACCOUNT}\n{ACCOUNT}"), "exit 0".to_string()),
            (ACCOUNT.to_string(), format!("{}exit 0", emit(ACCOUNT))),
        ] {
            let fixture = FixtureProcess::new(
                ProviderKind::Codex,
                &codex_script("", &response, &after_eof),
            );
            assert_eq!(
                fixture.check().unwrap_err(),
                ConnectionError::ResponseMismatch
            );
        }
    }

    #[test]
    fn malformed_result_tail_and_truncated_eof_fail_even_after_matching_response() {
        for tail in [
            "printf '{partial'",
            "printf 'not-json\\n'",
            "printf '[]\\n'",
        ] {
            let fixture =
                FixtureProcess::new(ProviderKind::Codex, &codex_script("", ACCOUNT, tail));
            assert_eq!(
                fixture.check().unwrap_err(),
                ConnectionError::InvalidResponse
            );
        }
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &format!("{}printf '{{partial'", read_frame()),
        );
        assert_eq!(
            fixture.check().unwrap_err(),
            ConnectionError::InvalidResponse
        );
        let fixture = FixtureProcess::new(ProviderKind::Codex, &format!("{}exit 0", read_frame()));
        assert_eq!(fixture.check().unwrap_err(), ConnectionError::StreamClosed);
    }

    #[test]
    fn rpc_failures_have_fixed_diagnostics_and_never_echo_provider_errors() {
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &codex_script(
                "",
                r#"{"id":1,"error":{"code":-1,"message":"secret-fixture user@example.test"}}"#,
                "exit 0",
            ),
        );
        let error = fixture.check().unwrap_err();
        assert_eq!(error, ConnectionError::RequestRejected);
        assert!(
            !error.to_string().contains("secret-fixture")
                && !error.to_string().contains("example.test")
        );
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &codex_script("", r#"{"id":1,"result":{},"error":{}}"#, "exit 0"),
        );
        assert_eq!(
            fixture.check().unwrap_err(),
            ConnectionError::InvalidResponse
        );
    }

    #[test]
    fn timeouts_and_nonterminating_status_processes_cannot_produce_observations() {
        for provider in [ProviderKind::Claude, ProviderKind::Codex] {
            let fixture = FixtureProcess::new(provider, "sleep 2");
            let start = Instant::now();
            assert_eq!(
                read_status(provider, &fixture.spec, Duration::from_millis(60)).unwrap_err(),
                ConnectionError::TimedOut
            );
            assert!(start.elapsed() < Duration::from_secs(2));
        }
        let fixture =
            FixtureProcess::new(ProviderKind::Codex, &codex_script("", ACCOUNT, "sleep 2"));
        assert_eq!(fixture.check().unwrap_err(), ConnectionError::CleanupFailed);
    }

    #[test]
    fn raw_bytes_and_notification_floods_are_bounded() {
        for provider in [ProviderKind::Claude, ProviderKind::Codex] {
            let fixture =
                FixtureProcess::new(provider, "dd if=/dev/zero bs=1024 count=256 2>/dev/null");
            assert_eq!(fixture.check().unwrap_err(), ConnectionError::OutputLimit);
        }
        let flood =
            emit(r#"{"method":"future/notification","params":{}}"#).repeat(MAX_MESSAGES + 1);
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &format!("{}{}sleep 1", read_frame(), flood),
        );
        assert_eq!(fixture.check().unwrap_err(), ConnectionError::OutputLimit);
    }

    #[test]
    fn contradictory_or_external_auth_notifications_invalidate_subscription_status() {
        for mode in [json!("apikey"), json!("chatgptAuthTokens"), Value::Null] {
            let notification =
                emit(&json!({"method":"account/updated","params":{"authMode":mode}}).to_string());
            let fixture = FixtureProcess::new(
                ProviderKind::Codex,
                &codex_script(&notification, ACCOUNT, "exit 0"),
            );
            assert_eq!(
                fixture.check().unwrap_err(),
                ConnectionError::InvalidResponse
            );
        }
        let notification = emit(r#"{"method":"account/updated","params":{"authMode":"chatgpt"}}"#);
        let fixture = FixtureProcess::new(
            ProviderKind::Codex,
            &codex_script(&notification, ACCOUNT, "exit 0"),
        );
        assert!(fixture.check().is_ok());
    }
}
