//! Bounded, retained App Server sign-in for the pinned Codex runtime.
//!
//! This is an in-memory login lifecycle, not a durable restart receipt. Codex
//! owns OAuth, callback handling and credential persistence. No thread, turn,
//! tool, history-import, token-supply or logout RPC exists in this client.
use super::{provider, run_child, Result, Tools};
use codeswitch_providers::{
    runner::{NativeRunner, OutputChunk, ProcessStream},
    JsonLineDecoder,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::State;
use uuid::Uuid;

const MAX_ATTEMPTS: usize = 128;
const MAX_OUTPUT: usize = 64 * 1024;
const MAX_FRAMES: usize = 256;
const MAX_EARLY_COMPLETIONS: usize = 8;
const RPC_TIMEOUT: Duration = Duration::from_secs(15);
const CANCEL_TIMEOUT: Duration = Duration::from_secs(1);
const CLEANUP_GRACE: Duration = Duration::from_millis(100);
const PROTOCOL_ERROR: &str = "Codex sign-in returned an unsupported or inconsistent response.";
const TRANSPORT_ERROR: &str = "Codex sign-in transport could not be confirmed.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexLoginFlow {
    Browser,
    DeviceCode,
}
impl CodexLoginFlow {
    fn wire_type(self) -> &'static str {
        match self {
            Self::Browser => "chatgpt",
            Self::DeviceCode => "chatgptDeviceCode",
        }
    }
    fn timeout(self) -> Duration {
        Duration::from_secs(match self {
            Self::Browser => 10 * 60,
            Self::DeviceCode => 15 * 60,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CodexLoginPhase {
    Idle,
    Starting,
    Waiting,
    Cancelling,
    Reconciling,
    Completed,
    Failed,
    Cancelled,
    Unconfirmed,
}
impl CodexLoginPhase {
    fn active(self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Waiting | Self::Cancelling | Self::Reconciling
        )
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexLoginStatus {
    pub id: Option<String>,
    pub flow: Option<CodexLoginFlow>,
    pub phase: CodexLoginPhase,
    pub message: String,
    pub can_open_browser: bool,
    pub device_code: Option<String>,
}
impl Default for CodexLoginStatus {
    fn default() -> Self {
        Self {
            id: None,
            flow: None,
            phase: CodexLoginPhase::Idle,
            message: "Sign in to Codex with your ChatGPT account.".into(),
            can_open_browser: false,
            device_code: None,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexLoginStartRequest {
    pub command_id: String,
    pub flow: CodexLoginFlow,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexLoginRequest {
    pub id: String,
}
struct Attempt {
    status: CodexLoginStatus,
    stop: Arc<AtomicBool>,
    // OAuth URLs never cross IPC, enter application history, or get logged.
    browser_url: Option<zeroize::Zeroizing<String>>,
}
#[derive(Default)]
struct Inner {
    current: Option<String>,
    attempts: BTreeMap<String, Attempt>,
}
pub struct CodexLoginBroker {
    inner: Mutex<Inner>,
    closing: AtomicBool,
    activity: Arc<crate::native_activity::NativeActivity>,
}
#[cfg(test)]
impl Default for CodexLoginBroker {
    fn default() -> Self {
        Self::with_activity(crate::native_activity::NativeActivity::new())
    }
}

impl CodexLoginBroker {
    pub(crate) fn with_activity(activity: Arc<crate::native_activity::NativeActivity>) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            closing: AtomicBool::new(false),
            activity,
        }
    }
    pub fn shutdown(&self) {
        self.closing.store(true, Ordering::Release);
        if let Ok(inner) = self.inner.lock() {
            for attempt in inner.attempts.values() {
                attempt.stop.store(true, Ordering::Release);
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.status().is_ok_and(|s| !s.phase.active()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn status(&self) -> Result<CodexLoginStatus> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Codex sign-in status is unavailable")?;
        Ok(inner
            .current
            .as_ref()
            .and_then(|id| inner.attempts.get(id))
            .map(|a| a.status.clone())
            .unwrap_or_default())
    }
    fn start(
        self: &Arc<Self>,
        request: CodexLoginStartRequest,
        tools: Tools,
        chat: Option<Arc<super::DirectChatBroker>>,
    ) -> Result<CodexLoginStatus> {
        valid_id(&request.command_id)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Codex sign-in is unavailable")?;
        if self.closing.load(Ordering::Acquire) {
            return Err("The app is closing.".into());
        }
        if let Some(attempt) = inner.attempts.get(&request.command_id) {
            if attempt.status.flow != Some(request.flow) {
                return Err("This sign-in request belongs to another login method.".into());
            }
            return Ok(attempt.status.clone());
        }
        if inner
            .current
            .as_ref()
            .and_then(|id| inner.attempts.get(id))
            .is_some_and(|a| {
                a.status.phase.active() || a.status.phase == CodexLoginPhase::Unconfirmed
            })
        {
            return Err(
                "Inspect the original Codex sign-in attempt before starting another.".into(),
            );
        }
        if inner.attempts.len() >= MAX_ATTEMPTS {
            return Err("This app session has reached its sign-in attempt limit.".into());
        }
        let id = request.command_id;
        let mut activity = self.activity.admit(
            crate::native_activity::Family::CodexLogin,
            Uuid::parse_str(&id).map_err(|_| "Original sign-in identity is unavailable")?,
        )?;
        let status = CodexLoginStatus {
            id: Some(id.clone()),
            flow: Some(request.flow),
            phase: CodexLoginPhase::Starting,
            message: "Preparing Codex sign-in…".into(),
            can_open_browser: false,
            device_code: None,
        };
        let stop = Arc::new(AtomicBool::new(false));
        inner.current = Some(id.clone());
        inner.attempts.insert(
            id.clone(),
            Attempt {
                status: status.clone(),
                stop: Arc::clone(&stop),
                browser_url: None,
            },
        );
        drop(inner);
        // Original admission precedes native spawn and survives outer reply loss.
        activity.begin()?;
        let broker = Arc::clone(self);
        let thread_id = id.clone();
        let worker_chat = chat.clone();
        if std::thread::Builder::new().name("codex-sign-in".into()).spawn(move || {
            // Final consumption retains the complete original admission ticket.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                broker.run(&thread_id, request.flow, &tools, &stop, request.flow.timeout())));
            let mut result = outcome.unwrap_or_else(|_| End::unconfirmed("Codex sign-in was interrupted. Its original outcome is unconfirmed."));
            // Persistence may win a cancellation race. Never retain stale signed-
            // out state after any terminal path, including protocol failure.
            if let Some(chat) = worker_chat {
                if chat.invalidate_provider(provider::ChatProvider::Codex).is_err() {
                    result = End::unconfirmed("Codex connection refresh is unconfirmed. Refresh the connection before continuing.");
                }
            }
            broker.finish(&thread_id, result);
            let _ = activity.scope_returned();
        }).is_err() {
            let result = if chat.is_some_and(|chat| chat.invalidate_provider(provider::ChatProvider::Codex).is_err()) {
                End::unconfirmed("Codex connection refresh is unconfirmed.")
            } else { End::failed("Could not start the Codex sign-in worker.") };
            self.finish(&id, result);
            return self.status();
        }
        Ok(status)
    }
    fn finish(&self, id: &str, mut end: End) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(a) = inner.attempts.get_mut(id) {
                if a.stop.load(Ordering::Acquire) && end.phase == CodexLoginPhase::Completed {
                    end = End::cancelled();
                }
                a.status.phase = end.phase;
                a.status.message = end.message;
                a.status.can_open_browser = false;
                clear_code(&mut a.status.device_code);
                a.browser_url = None;
            }
        }
    }
    fn progress(
        &self,
        id: &str,
        phase: CodexLoginPhase,
        message: &str,
        login: Option<&LoginStart>,
    ) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(a) = inner
                .attempts
                .get_mut(id)
                .filter(|a| a.status.phase.active())
            {
                // Cancellation hides secrets immediately and cannot be undone
                // by a late start response.
                if a.stop.load(Ordering::Acquire) && phase == CodexLoginPhase::Waiting {
                    return;
                }
                a.status.phase = phase;
                a.status.message = message.into();
                a.status.can_open_browser = false;
                clear_code(&mut a.status.device_code);
                a.browser_url = None;
                if let Some(login) = login {
                    a.browser_url = Some(zeroize::Zeroizing::new(login.url.clone()));
                    a.status.device_code = login.code.clone();
                    a.status.can_open_browser = true;
                }
            }
        }
    }
    fn cancel(&self, request: CodexLoginRequest) -> Result<CodexLoginStatus> {
        valid_id(&request.id)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Codex sign-in is unavailable")?;
        let a = inner
            .attempts
            .get_mut(&request.id)
            .ok_or("This sign-in attempt is unavailable")?;
        if a.status.phase.active() {
            a.stop.store(true, Ordering::Release);
            a.status.phase = CodexLoginPhase::Cancelling;
            a.status.message = "Stopping the original sign-in and checking its outcome…".into();
            a.status.can_open_browser = false;
            clear_code(&mut a.status.device_code);
            a.browser_url = None;
        }
        Ok(a.status.clone())
    }
    fn browser_snapshot(&self, id: &str) -> Result<(String, CodexLoginFlow)> {
        valid_id(id)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Codex sign-in is unavailable")?;
        let a = inner
            .attempts
            .get(id)
            .filter(|a| {
                a.status.phase == CodexLoginPhase::Waiting && !a.stop.load(Ordering::Acquire)
            })
            .ok_or("This sign-in is not waiting for the browser")?;
        Ok((
            a.browser_url
                .as_ref()
                .ok_or("Codex has not provided a sign-in page")?
                .to_string(),
            a.status.flow.ok_or(PROTOCOL_ERROR)?,
        ))
    }
    fn dispatch_browser<T>(
        &self,
        id: &str,
        flow: CodexLoginFlow,
        url: &str,
        dispatch: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Codex sign-in is unavailable")?;
        let a = inner
            .attempts
            .get(id)
            .ok_or("This sign-in attempt is unavailable")?;
        if self.closing.load(Ordering::Acquire)
            || a.status.phase != CodexLoginPhase::Waiting
            || a.stop.load(Ordering::Acquire)
            || a.status.flow != Some(flow)
            || a.browser_url.as_ref().map(|value| value.as_str()) != Some(url)
        {
            return Err("The original sign-in page is no longer available.".into());
        }
        // Only process creation is inside this short dispatch boundary. Cancel
        // and terminal publication cannot revoke a page before admission and
        // still let its stale snapshot launch. Process waiting is outside it.
        dispatch()
    }
    fn open_browser(&self, request: CodexLoginRequest) -> Result<()> {
        let (url, flow) = self.browser_snapshot(&request.id)?;
        if !approved_auth_url(&url, flow) {
            return Err("Codex returned an unsupported sign-in address.".into());
        }
        let tools = Tools::discover();
        let mut spec = provider::command_spec(
            &tools,
            PathBuf::from("/usr/bin/open"),
            &tools.home,
            vec![url.clone().into()],
        );
        spec.max_output_bytes = 1024;
        let runner = self.dispatch_browser(&request.id, flow, &url, || {
            NativeRunner::spawn(&spec).map_err(|_| "Could not open the sign-in browser.".into())
        })?;
        let result = runner
            .wait(Duration::from_secs(8))
            .map_err(|_| "Could not open the sign-in browser.")?;
        if !result.status.success() || result.timed_out {
            return Err("Could not open the sign-in browser.".into());
        }
        Ok(())
    }
    fn run(
        &self,
        id: &str,
        flow: CodexLoginFlow,
        tools: &Tools,
        stop: &AtomicBool,
        timeout: Duration,
    ) -> End {
        let Some(program) = provider::ChatProvider::Codex.program(tools) else {
            return End::failed("Install the supported Codex runtime before signing in.");
        };
        let version = run_child(
            tools,
            &program,
            &tools.home,
            &["--version".into()],
            Duration::from_secs(8),
            4096,
            stop,
            |_| Ok(()),
        );
        if stop.load(Ordering::Acquire) {
            return End::cancelled();
        }
        if !version.is_ok_and(|v| {
            v.code == Some(0)
                && !v.uncertain
                && String::from_utf8_lossy(&v.stdout).trim()
                    == format!("codex-cli {}", provider::ChatProvider::Codex.version())
        }) {
            return End::failed("The supported Codex runtime version could not be verified.");
        }
        let mut wire = match Wire::spawn(tools, &program) {
            Ok(w) => w,
            Err(_) => return End::failed("Could not start Codex sign-in."),
        };
        let deadline = Instant::now() + timeout;
        let mut login: Option<LoginStart> = None;
        let mut already_connected = false;
        let mut cancel_ack = false;
        let operation: Result<()> = (|| {
            wire.initialize(stop)?;
            let initial = account_state(&wire.rpc(
                2,
                "account/read",
                json!({"refreshToken":false}),
                Instant::now() + RPC_TIMEOUT,
                stop,
            )?)?;
            if initial == AccountState::Chatgpt {
                already_connected = true;
                return Ok(());
            }
            if initial != AccountState::SignedOut {
                return Err("Codex is using another authentication mode. Change it in the official runtime first.".into());
            }
            if stop.load(Ordering::Acquire) {
                return Ok(());
            }
            let response = wire.rpc(
                3,
                "account/login/start",
                json!({"type":flow.wire_type()}),
                Instant::now() + RPC_TIMEOUT,
                stop,
            )?;
            login = Some(LoginStart::parse(response, flow)?);
            self.progress(id, CodexLoginPhase::Waiting, match flow {
                CodexLoginFlow::Browser => "Open the browser to finish Codex sign-in.",
                CodexLoginFlow::DeviceCode => "Open the verification page and enter this code. Continue only if you started this sign-in.",
            }, login.as_ref());
            loop {
                let original = login.as_ref().expect("retained login");
                if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                    // Cancellation may race completion/persistence. This reply
                    // is only a cancellation acknowledgement, never logout.
                    let reply = wire.rpc(
                        4,
                        "account/login/cancel",
                        json!({"loginId":original.id}),
                        Instant::now() + CANCEL_TIMEOUT,
                        &AtomicBool::new(false),
                    )?;
                    if !matches!(
                        reply.get("status").and_then(Value::as_str),
                        Some("canceled" | "notFound")
                    ) {
                        return Err(PROTOCOL_ERROR.into());
                    }
                    cancel_ack = true;
                    return Ok(());
                }
                if wire.protocol.completions.contains_key(&original.id) {
                    return Ok(());
                }
                if wire.pump()? {
                    return Err(TRANSPORT_ERROR.into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })();
        let submitted = wire.start_submitted;
        let (protocol, cleanup) = wire.close();
        if !cleanup {
            return End::unconfirmed("Codex sign-in cleanup could not be confirmed. The original attempt will not be replayed.");
        }
        if !submitted && !already_connected {
            return if stop.load(Ordering::Acquire) {
                End::cancelled()
            } else {
                End::failed(
                    operation
                        .as_ref()
                        .err()
                        .map(String::as_str)
                        .unwrap_or("Codex sign-in did not start."),
                )
            };
        }
        self.progress(
            id,
            CodexLoginPhase::Reconciling,
            "Checking the current Codex account…",
            None,
        );
        // A new App Server reads persisted auth independently of the old
        // completion-before-cache-reload ordering. It never starts login.
        let current = probe_account(tools, &program, &self.closing);
        if operation.is_err() || protocol.error.is_some() || current.is_err() {
            return End::unconfirmed("The original Codex sign-in outcome is unconfirmed. Refresh the connection; this attempt will not be replayed.");
        }
        if stop.load(Ordering::Acquire) {
            return End::cancelled();
        }
        if already_connected
            || login
                .as_ref()
                .and_then(|l| protocol.completions.get(&l.id))
                .copied()
                == Some(true)
        {
            return if current == Ok(AccountState::Chatgpt) {
                End {
                    phase: CodexLoginPhase::Completed,
                    message: "Codex is connected. Refreshing account and model choices.".into(),
                }
            } else {
                End::unconfirmed(
                    "Codex reported completion, but a ChatGPT account could not be confirmed.",
                )
            };
        }
        if cancel_ack {
            return End::failed("Codex sign-in reached its time limit and was stopped. Refresh the connection before trying again.");
        }
        if login
            .as_ref()
            .and_then(|l| protocol.completions.get(&l.id))
            .copied()
            == Some(false)
        {
            return End::failed(
                "Codex sign-in did not complete. Refresh the connection before trying again.",
            );
        }
        End::unconfirmed("The original Codex sign-in outcome is unconfirmed.")
    }
}
struct End {
    phase: CodexLoginPhase,
    message: String,
}
impl End {
    fn failed(message: &str) -> Self {
        Self {
            phase: CodexLoginPhase::Failed,
            message: message.into(),
        }
    }
    fn unconfirmed(message: &str) -> Self {
        Self {
            phase: CodexLoginPhase::Unconfirmed,
            message: message.into(),
        }
    }
    fn cancelled() -> Self {
        Self { phase: CodexLoginPhase::Cancelled,
        message: "The original sign-in was stopped. This does not sign out Codex; refresh to check the current connection.".into() }
    }
}
fn clear_code(code: &mut Option<String>) {
    use zeroize::Zeroize;
    if let Some(c) = code {
        c.zeroize();
    }
    *code = None;
}
fn valid_id(value: &str) -> Result<()> {
    let id = Uuid::parse_str(value).map_err(|_| "A valid sign-in identity is required")?;
    if id.is_nil() || id.to_string() != value {
        return Err("A valid sign-in identity is required".into());
    }
    Ok(())
}
fn approved_auth_url(value: &str, flow: CodexLoginFlow) -> bool {
    if value.len() > 8192 || value.chars().any(char::is_whitespace) || value.contains('\\') {
        return false;
    }
    let Ok(url) = tauri::Url::parse(value) else {
        return false;
    };
    if url.scheme() != "https"
        || url.host_str() != Some("auth.openai.com")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    match flow {
        CodexLoginFlow::Browser => {
            url.path() == "/oauth/authorize"
                && url
                    .query_pairs()
                    .filter(|(k, _)| k == "response_type")
                    .map(|(_, v)| v)
                    .collect::<Vec<_>>()
                    == ["code"]
        }
        CodexLoginFlow::DeviceCode => url.path() == "/codex/device" && url.query().is_none(),
    }
}
struct LoginStart {
    id: String,
    url: String,
    code: Option<String>,
}
impl LoginStart {
    fn parse(value: Value, flow: CodexLoginFlow) -> Result<Self> {
        if value.get("type").and_then(Value::as_str) != Some(flow.wire_type()) {
            return Err(PROTOCOL_ERROR.into());
        }
        let id = value
            .get("loginId")
            .and_then(Value::as_str)
            .ok_or(PROTOCOL_ERROR)?;
        valid_id(id).map_err(|_| PROTOCOL_ERROR)?;
        let url = value
            .get(if flow == CodexLoginFlow::Browser {
                "authUrl"
            } else {
                "verificationUrl"
            })
            .and_then(Value::as_str)
            .filter(|url| approved_auth_url(url, flow))
            .ok_or(PROTOCOL_ERROR)?;
        let code = if flow == CodexLoginFlow::DeviceCode {
            Some(
                value
                    .get("userCode")
                    .and_then(Value::as_str)
                    .filter(|c| {
                        (1..=128).contains(&c.len())
                            && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    })
                    .ok_or(PROTOCOL_ERROR)?
                    .into(),
            )
        } else {
            None
        };
        Ok(Self {
            id: id.into(),
            url: url.into(),
            code,
        })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AccountState {
    SignedOut,
    Chatgpt,
    Other,
}
fn account_state(value: &Value) -> Result<AccountState> {
    if !value
        .get("requiresOpenaiAuth")
        .is_some_and(Value::is_boolean)
    {
        return Err(PROTOCOL_ERROR.into());
    }
    match value.get("account") {
        Some(Value::Null) => Ok(AccountState::SignedOut),
        Some(a) if a.get("type").and_then(Value::as_str) == Some("chatgpt") => {
            let email_valid = a.get("email").is_some_and(|email| {
                email.is_null()
                    || email.as_str().is_some_and(|value| {
                        value.len() <= 512 && !value.chars().any(char::is_control)
                    })
            });
            let plan_valid = matches!(
                a.get("planType").and_then(Value::as_str),
                Some(
                    "free"
                        | "go"
                        | "plus"
                        | "pro"
                        | "prolite"
                        | "team"
                        | "self_serve_business_prolite"
                        | "self_serve_business_usage_based"
                        | "business"
                        | "ent26"
                        | "enterprise_cbp_automation"
                        | "enterprise_cbp_usage_based"
                        | "enterprise"
                        | "edu"
                        | "edu_plus"
                        | "edu_pro"
                        | "unknown"
                )
            );
            if !email_valid || !plan_valid {
                return Err(PROTOCOL_ERROR.into());
            }
            // Identity fields are validated and discarded. This is evidence of
            // the managed authentication mode, not a stable account binding.
            Ok(AccountState::Chatgpt)
        }
        Some(a) if a.get("type").and_then(Value::as_str).is_some() => Ok(AccountState::Other),
        _ => Err(PROTOCOL_ERROR.into()),
    }
}

#[derive(Default)]
struct Protocol {
    decoder: JsonLineDecoder,
    bytes: usize,
    frames: usize,
    sent: BTreeSet<u64>,
    received: BTreeSet<u64>,
    responses: BTreeMap<u64, Value>,
    completions: BTreeMap<String, bool>,
    error: Option<&'static str>,
}
impl Protocol {
    fn fail<T>(&mut self, error: &'static str) -> Result<T> {
        self.error.get_or_insert(error);
        Err(error.into())
    }
    fn push(&mut self, chunk: OutputChunk) -> Result<()> {
        self.bytes = self.bytes.saturating_add(chunk.bytes.len());
        if self.bytes > MAX_OUTPUT {
            return self.fail("Codex sign-in exceeded its output limit.");
        }
        if self.error.is_some() {
            return Err(PROTOCOL_ERROR.into());
        }
        if chunk.stream != ProcessStream::Stdout {
            return Ok(());
        }
        let frames = match self.decoder.push(&chunk.bytes) {
            Ok(v) => v,
            Err(_) => return self.fail(PROTOCOL_ERROR),
        };
        for frame in frames {
            self.frames += 1;
            if self.frames > MAX_FRAMES {
                return self.fail(PROTOCOL_ERROR);
            }
            let v: Value = match serde_json::from_slice(&frame) {
                Ok(v) => v,
                Err(_) => return self.fail(PROTOCOL_ERROR),
            };
            if self.observe(v).is_err() {
                return self.fail(PROTOCOL_ERROR);
            }
        }
        Ok(())
    }
    fn observe(&mut self, value: Value) -> Result<()> {
        if let Some(method) = value.get("method") {
            // A server request cannot cause a response, tool invocation or any
            // new action from this authentication-only client.
            if value.get("id").is_some() {
                return Err(PROTOCOL_ERROR.into());
            }
            match method.as_str() {
                Some("account/login/completed") => {
                    let p = value.get("params").ok_or(PROTOCOL_ERROR)?;
                    let success = p
                        .get("success")
                        .and_then(Value::as_bool)
                        .ok_or(PROTOCOL_ERROR)?;
                    let Some(id) = p.get("loginId").filter(|v| !v.is_null()) else {
                        return Ok(());
                    };
                    let id = id.as_str().ok_or(PROTOCOL_ERROR)?;
                    valid_id(id).map_err(|_| PROTOCOL_ERROR)?;
                    if let Some(old) = self.completions.get(id) {
                        if *old != success {
                            return Err(PROTOCOL_ERROR.into());
                        }
                    } else {
                        if self.completions.len() >= MAX_EARLY_COMPLETIONS {
                            return Err(PROTOCOL_ERROR.into());
                        }
                        self.completions.insert(id.into(), success);
                    }
                    Ok(())
                }
                Some(
                    "account/updated"
                    | "account/rateLimits/updated"
                    | "remoteControl/status/changed",
                ) => Ok(()),
                _ => Err(PROTOCOL_ERROR.into()),
            }
        } else {
            let id = value
                .get("id")
                .and_then(Value::as_u64)
                .ok_or(PROTOCOL_ERROR)?;
            if !self.sent.contains(&id) || !self.received.insert(id) {
                return Err(PROTOCOL_ERROR.into());
            }
            if value.get("error").is_some() || !value.get("result").is_some_and(Value::is_object) {
                return Err(PROTOCOL_ERROR.into());
            }
            self.responses.insert(id, value["result"].clone());
            Ok(())
        }
    }
}
struct Wire {
    runner: Option<NativeRunner>,
    protocol: Protocol,
    start_submitted: bool,
}
impl Wire {
    fn spawn(tools: &Tools, program: &Path) -> Result<Self> {
        // Same configuration and cleared environment as qualified model
        // discovery. These switches are configuration, not containment claims.
        let args = [
            "app-server",
            "--stdio",
            "-c",
            "analytics.enabled=false",
            "-c",
            "model_provider=\"openai\"",
            "-c",
            "mcp_servers={}",
            "-c",
            "features.multi_agent=false",
        ]
        .map(Into::into)
        .to_vec();
        let mut spec = provider::command_spec(tools, program.to_path_buf(), &tools.home, args);
        spec.max_output_bytes = MAX_OUTPUT;
        let runner = NativeRunner::spawn_duplex(&spec).map_err(|_| TRANSPORT_ERROR)?;
        Ok(Self {
            runner: Some(runner),
            protocol: Protocol::default(),
            start_submitted: false,
        })
    }
    fn initialize(&mut self, stop: &AtomicBool) -> Result<()> {
        self.rpc(
            1,
            "initialize",
            json!({"clientInfo":{"name":"codeswitchos","version":"0.1.0"},
            "capabilities":{"experimentalApi":true}}),
            Instant::now() + RPC_TIMEOUT,
            stop,
        )?;
        self.send(
            json!({"method":"initialized"}),
            Instant::now() + RPC_TIMEOUT,
            stop,
        )
    }
    fn send(&mut self, value: Value, deadline: Instant, stop: &AtomicBool) -> Result<()> {
        let id = value.get("id").and_then(Value::as_u64);
        let is_start = value.get("method").and_then(Value::as_str) == Some("account/login/start");
        let mut bytes = serde_json::to_vec(&value).map_err(|_| PROTOCOL_ERROR)?;
        bytes.push(b'\n');
        let mut offset = 0;
        while offset < bytes.len() {
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Err(TRANSPORT_ERROR.into());
            }
            match self
                .runner
                .as_mut()
                .ok_or(TRANSPORT_ERROR)?
                .try_write_stdin(&bytes[offset..])
            {
                Ok(0) => return Err(TRANSPORT_ERROR.into()),
                Ok(n) => {
                    if is_start {
                        self.start_submitted = true;
                    }
                    offset += n;
                    if offset == bytes.len() {
                        if let Some(id) = id {
                            self.protocol.sent.insert(id);
                        }
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(_) => return Err(TRANSPORT_ERROR.into()),
            }
            if self.pump()? {
                return Err(TRANSPORT_ERROR.into());
            }
            if offset < bytes.len() {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }
    fn rpc(
        &mut self,
        id: u64,
        method: &str,
        params: Value,
        deadline: Instant,
        stop: &AtomicBool,
    ) -> Result<Value> {
        self.send(
            json!({"id":id,"method":method,"params":params}),
            deadline,
            stop,
        )?;
        loop {
            if let Some(response) = self.protocol.responses.remove(&id) {
                return Ok(response);
            }
            if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
                return Err(TRANSPORT_ERROR.into());
            }
            if self.pump()? && !self.protocol.responses.contains_key(&id) {
                return Err(TRANSPORT_ERROR.into());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn pump(&mut self) -> Result<bool> {
        let runner = self.runner.as_mut().ok_or(TRANSPORT_ERROR)?;
        let exited = runner.poll().map_err(|_| TRANSPORT_ERROR)?.is_some();
        for chunk in runner.take_stream_chunks() {
            self.protocol.push(chunk)?;
        }
        Ok(exited)
    }
    fn close(mut self) -> (Protocol, bool) {
        let result = self
            .runner
            .take()
            .expect("owned runner")
            .stop_with_stream(CLEANUP_GRACE, &mut |chunk| {
                self.protocol.push(chunk).map_err(std::io::Error::other)
            });
        let complete = result.is_ok_and(|r| r.stream.is_some_and(|s| s.complete));
        let frames_complete = std::mem::take(&mut self.protocol.decoder).finish().is_ok();
        if !frames_complete {
            self.protocol.error.get_or_insert(PROTOCOL_ERROR);
        }
        (self.protocol, complete && frames_complete)
    }
}
fn probe_account(tools: &Tools, program: &Path, closing: &AtomicBool) -> Result<AccountState> {
    let mut wire = Wire::spawn(tools, program)?;
    let result = (|| {
        wire.initialize(closing)?;
        account_state(&wire.rpc(
            2,
            "account/read",
            json!({"refreshToken":false}),
            Instant::now() + RPC_TIMEOUT,
            closing,
        )?)
    })();
    let (protocol, complete) = wire.close();
    if !complete || protocol.error.is_some() {
        return Err(TRANSPORT_ERROR.into());
    }
    result
}

#[tauri::command]
pub fn get_codex_login_status(state: State<'_, Arc<CodexLoginBroker>>) -> Result<CodexLoginStatus> {
    state.status()
}
#[tauri::command]
pub fn start_codex_login(
    state: State<'_, Arc<CodexLoginBroker>>,
    chat: State<'_, Arc<super::DirectChatBroker>>,
    request: CodexLoginStartRequest,
) -> Result<CodexLoginStatus> {
    state
        .inner()
        .start(request, Tools::discover(), Some(Arc::clone(chat.inner())))
}
#[tauri::command]
pub fn cancel_codex_login(
    state: State<'_, Arc<CodexLoginBroker>>,
    request: CodexLoginRequest,
) -> Result<CodexLoginStatus> {
    state.cancel(request)
}
#[tauri::command]
pub async fn open_codex_login_browser(
    state: State<'_, Arc<CodexLoginBroker>>,
    request: CodexLoginRequest,
) -> Result<()> {
    let broker = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || broker.open_browser(request))
        .await
        .map_err(|_| "Opening the sign-in browser was interrupted")?
}

#[cfg(test)]
#[path = "direct_chat_codex_auth_tests.rs"]
mod tests;

#[cfg(test)]
mod native_activity_boundary_tests {
    use super::*;
    #[test]
    fn closed_app_epoch_refuses_sign_in_before_original_or_process_creation() {
        let activity = crate::native_activity::NativeActivity::new();
        let broker = Arc::new(CodexLoginBroker::with_activity(Arc::clone(&activity)));
        let collection = activity.collect().unwrap();
        let root = tempfile::tempdir().unwrap();
        let tools = Tools {
            codex: None,
            git: None,
            home: root.path().to_path_buf(),
            path: std::ffi::OsString::new(),
            timeout: Duration::from_millis(10),
        };
        assert!(broker
            .start(
                CodexLoginStartRequest {
                    command_id: Uuid::new_v4().to_string(),
                    flow: CodexLoginFlow::Browser
                },
                tools,
                None
            )
            .is_err());
        assert!(broker.inner.lock().unwrap().attempts.is_empty());
        assert!(collection.observe().unwrap().entries().is_empty());
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }
}
