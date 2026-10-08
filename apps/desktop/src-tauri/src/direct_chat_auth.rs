//! Retained, nonblocking sign-in through the official Claude Code runtime.
//!
//! Claude owns OAuth, credentials and browser callbacks. Only lifecycle state is
//! returned to the renderer; even its short-lived authorization URL stays native.
use super::{provider, run_child, Result, Tools};
use codeswitch_providers::runner::{NativeRunner, ProcessStream};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::State;
use uuid::Uuid;

const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MAX_OUTPUT: usize = 64 * 1024;
const MAX_ATTEMPTS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeLoginPhase {
    Idle,
    Starting,
    Waiting,
    Completed,
    Failed,
    Cancelled,
}
impl ClaudeLoginPhase {
    fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Waiting)
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeLoginStatus {
    pub id: Option<String>,
    pub phase: ClaudeLoginPhase,
    pub message: String,
    pub can_open_browser: bool,
    pub can_submit_code: bool,
}
impl Default for ClaudeLoginStatus {
    fn default() -> Self {
        Self {
            id: None,
            phase: ClaudeLoginPhase::Idle,
            message: "Sign in with your Claude subscription.".into(),
            can_open_browser: false,
            can_submit_code: false,
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeLoginStartRequest {
    pub command_id: String,
    #[serde(default)]
    pub reauthenticate: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeLoginStatusRequest {
    pub command_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeLoginRequest {
    pub id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaudeLoginCodeRequest {
    pub id: String,
    pub code: String,
}

struct Attempt {
    status: ClaudeLoginStatus,
    // Frozen with every original command, including aliases of an active attempt.
    reauthenticate: bool,
    stop: Arc<AtomicBool>,
    // Never serialized, logged or persisted.
    browser_url: Option<String>,
    code: Option<zeroize::Zeroizing<String>>,
}
#[derive(Default)]
struct Inner {
    current: Option<String>,
    attempts: BTreeMap<String, Attempt>,
    commands: BTreeMap<String, String>,
}
pub struct ClaudeLoginBroker {
    inner: Mutex<Inner>,
    closing: AtomicBool,
    activity: Arc<crate::native_activity::NativeActivity>,
}
#[cfg(test)]
impl Default for ClaudeLoginBroker {
    fn default() -> Self {
        Self::with_activity(crate::native_activity::NativeActivity::new())
    }
}
impl ClaudeLoginBroker {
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
        // Give the owned login process its cancellation/reaping boundary before
        // Tauri exits. Never wait indefinitely for account inspection or cache
        // locks during application shutdown.
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if self.status().is_ok_and(|status| !status.phase.active()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn status(&self) -> Result<ClaudeLoginStatus> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in status is unavailable")?;
        Ok(inner
            .current
            .as_ref()
            .and_then(|id| inner.attempts.get(id))
            .map(|a| a.status.clone())
            .unwrap_or_default())
    }
    fn original_status(&self, request: ClaudeLoginStatusRequest) -> Result<ClaudeLoginStatus> {
        valid_id(&request.command_id)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in status is unavailable")?;
        // Observation only: a missing retained command cannot admit or alias a
        // new login, including after app restart or a lost start response.
        let attempt = inner.commands.get(&request.command_id)
            .and_then(|id| inner.attempts.get(id))
            .ok_or("The original Claude sign-in request is no longer available. Its outcome is unconfirmed.")?;
        Ok(attempt.status.clone())
    }
    fn start(
        self: &Arc<Self>,
        request: ClaudeLoginStartRequest,
        tools: Tools,
        chat: Option<Arc<super::DirectChatBroker>>,
    ) -> Result<ClaudeLoginStatus> {
        valid_id(&request.command_id)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in is unavailable")?;
        if self.closing.load(Ordering::Acquire) {
            return Err("The app is closing. Reopen it before signing in.".into());
        }
        if let Some(id) = inner.commands.get(&request.command_id) {
            let attempt = &inner.attempts[id];
            if attempt.reauthenticate != request.reauthenticate {
                return Err("The original Claude sign-in request used a different authentication mode. Recover that request without changing it.".into());
            }
            return Ok(attempt.status.clone());
        }
        if inner.commands.len() >= MAX_ATTEMPTS {
            return Err("Too many sign-in attempts. Reopen the app before trying again.".into());
        }
        if let Some(id) = inner.current.clone() {
            if let Some(attempt) = inner.attempts.get(&id).filter(|a| a.status.phase.active()) {
                if attempt.reauthenticate != request.reauthenticate {
                    return Err("Another Claude sign-in mode is already active. Finish or cancel the original attempt before starting a different mode.".into());
                }
                let status = attempt.status.clone();
                inner.commands.insert(request.command_id, id);
                return Ok(status);
            }
        }
        let reauthenticate = request.reauthenticate;
        let original = Uuid::new_v4();
        let mut activity = self
            .activity
            .admit(crate::native_activity::Family::ClaudeLogin, original)?;
        let id = original.to_string();
        let status = ClaudeLoginStatus {
            id: Some(id.clone()),
            phase: ClaudeLoginPhase::Starting,
            message: "Opening Claude sign-in in your browser…".into(),
            can_open_browser: false,
            can_submit_code: false,
        };
        let stop = Arc::new(AtomicBool::new(false));
        inner.commands.insert(request.command_id, id.clone());
        inner.current = Some(id.clone());
        inner.attempts.insert(
            id.clone(),
            Attempt {
                status: status.clone(),
                reauthenticate,
                stop: Arc::clone(&stop),
                browser_url: None,
                code: None,
            },
        );
        drop(inner);
        // Original admission precedes native spawn and survives outer reply loss.
        activity.begin()?;
        let broker = Arc::clone(self);
        let thread_id = id.clone();
        if std::thread::Builder::new().name("claude-sign-in".into()).spawn(move || {
            // Final consumption retains the complete original admission ticket.
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| broker.run(&thread_id, &tools, &stop, LOGIN_TIMEOUT, reauthenticate)));
            let mut result = outcome.unwrap_or_else(|_| Err("Claude sign-in was interrupted. Try signing in again.".into()));
            // A cancellation can race credential persistence, so invalidate even
            // unsuccessful attempts before the next ordinary status inspection.
            if let Some(chat) = chat {
                if chat.invalidate_provider(provider::ChatProvider::Claude).is_err() && result.is_ok() {
                    result = Err("Claude signed in, but the connection could not refresh. Refresh the connection or reopen the app.".into());
                }
            }
            match result {
                Ok(()) => broker.finish(&thread_id, ClaudeLoginPhase::Completed, "Claude is connected. You can start chatting."),
                Err(_) if stop.load(Ordering::Acquire) => broker.finish(&thread_id, ClaudeLoginPhase::Cancelled, "Sign-in cancelled. You can try again when ready."),
                Err(error) => broker.finish(&thread_id, ClaudeLoginPhase::Failed, &error),
            }
            let _ = activity.scope_returned();
        }).is_err() {
            self.finish(&id, ClaudeLoginPhase::Failed, "Could not start Claude sign-in. Try again.");
            return self.status();
        }
        Ok(status)
    }
    fn finish(&self, id: &str, phase: ClaudeLoginPhase, message: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(attempt) = inner.attempts.get_mut(id) {
                // Cancel and final publication share this lock. In particular,
                // cancellation during account/cache reconciliation cannot become
                // a successful new sign-in merely because old credentials remain.
                let cancelled = attempt.stop.load(Ordering::Acquire);
                attempt.status.phase = if cancelled {
                    ClaudeLoginPhase::Cancelled
                } else {
                    phase
                };
                attempt.status.message = if cancelled {
                    "Sign-in cancelled. You can try again when ready.".into()
                } else {
                    message.into()
                };
                attempt.status.can_open_browser = false;
                attempt.status.can_submit_code = false;
                attempt.browser_url = None;
                attempt.code = None;
            }
        }
    }
    fn waiting(&self, id: &str, url: Option<String>) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(attempt) = inner
                .attempts
                .get_mut(id)
                .filter(|a| !a.stop.load(Ordering::Acquire))
            {
                attempt.status.phase = ClaudeLoginPhase::Waiting;
                attempt.status.message =
                    "Finish signing in in your browser. This will update automatically.".into();
                if let Some(url) = url {
                    attempt.browser_url = Some(url);
                }
                attempt.status.can_open_browser = attempt.browser_url.is_some();
            }
        }
    }
    fn cancel(&self, request: ClaudeLoginRequest) -> Result<ClaudeLoginStatus> {
        valid_id(&request.id)?;
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in is unavailable")?;
        let attempt = inner
            .attempts
            .get_mut(&request.id)
            .ok_or("This sign-in attempt is no longer available")?;
        if attempt.status.phase.active() {
            attempt.stop.store(true, Ordering::Release);
            attempt.status.message = "Cancelling sign-in…".into();
            attempt.status.can_open_browser = false;
            attempt.status.can_submit_code = false;
            attempt.browser_url = None;
            attempt.code = None;
        }
        Ok(attempt.status.clone())
    }
    fn code_prompt(&self, id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(attempt) = inner
                .attempts
                .get_mut(id)
                .filter(|a| a.status.phase.active() && !a.stop.load(Ordering::Acquire))
            {
                attempt.status.can_submit_code = true;
            }
        }
    }
    fn submit_code(&self, mut request: ClaudeLoginCodeRequest) -> Result<ClaudeLoginStatus> {
        let code = zeroize::Zeroizing::new(std::mem::take(&mut request.code));
        valid_id(&request.id)?;
        let code = code.trim();
        let Some((authorization, state)) = code.split_once('#') else {
            return Err("Paste the complete code from Claude, including the # separator.".into());
        };
        if code.len() > 8192
            || authorization.is_empty()
            || state.is_empty()
            || state.contains('#')
            || !code.bytes().all(|byte| byte.is_ascii_graphic())
        {
            return Err(
                "Paste the complete code from Claude without extra lines or spaces.".into(),
            );
        }
        let mut inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in is unavailable")?;
        let attempt = inner
            .attempts
            .get_mut(&request.id)
            .filter(|a| {
                a.status.phase.active()
                    && !a.stop.load(Ordering::Acquire)
                    && a.status.can_submit_code
            })
            .ok_or("This sign-in is not waiting for a code. Start signing in again if needed.")?;
        if attempt.code.is_some() {
            return Err(
                "The previous code is still being submitted. Wait for Claude to respond.".into(),
            );
        }
        attempt.code = Some(zeroize::Zeroizing::new(format!("{code}\n")));
        attempt.status.can_submit_code = false;
        attempt.status.message = "Completing Claude sign-in…".into();
        Ok(attempt.status.clone())
    }
    fn browser_snapshot(&self, id: &str) -> Result<(String, bool)> {
        valid_id(id)?;
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in is unavailable")?;
        let attempt = inner
            .attempts
            .get(id)
            .filter(|a| {
                a.status.phase == ClaudeLoginPhase::Waiting && !a.stop.load(Ordering::Acquire)
            })
            .ok_or("Start a new sign-in before reopening the browser")?;
        Ok((
            attempt
                .browser_url
                .clone()
                .ok_or("Claude has not provided its sign-in page yet. Try again shortly.")?,
            attempt.reauthenticate,
        ))
    }
    fn dispatch_browser<T>(
        &self,
        id: &str,
        reauthenticate: bool,
        url: &str,
        dispatch: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let inner = self
            .inner
            .lock()
            .map_err(|_| "Claude sign-in is unavailable")?;
        let attempt = inner
            .attempts
            .get(id)
            .ok_or("This sign-in attempt is no longer available")?;
        if self.closing.load(Ordering::Acquire)
            || attempt.status.phase != ClaudeLoginPhase::Waiting
            || attempt.stop.load(Ordering::Acquire)
            || attempt.reauthenticate != reauthenticate
            || attempt.browser_url.as_deref() != Some(url)
        {
            return Err("The original sign-in page is no longer available.".into());
        }
        // Keep only process creation inside the final admission boundary. A
        // cancelled, completed or replaced page must not launch from a stale
        // snapshot; waiting for the browser process happens after this unlocks.
        dispatch()
    }
    fn open_browser(&self, request: ClaudeLoginRequest) -> Result<()> {
        let (url, reauthenticate) = self.browser_snapshot(&request.id)?;
        if !approved_auth_url(&url) {
            return Err(
                "Claude returned an unsupported sign-in address. Use its official app to sign in."
                    .into(),
            );
        }
        let tools = Tools::discover();
        let mut spec = provider::command_spec(
            &tools,
            PathBuf::from("/usr/bin/open"),
            &tools.home,
            vec![url.clone().into()],
        );
        spec.max_output_bytes = 1024;
        let runner = self.dispatch_browser(&request.id, reauthenticate, &url, || {
            NativeRunner::spawn(&spec).map_err(|_| {
                "Could not open your browser. Check the default browser setting and try again."
                    .into()
            })
        })?;
        let outcome = runner.wait(Duration::from_secs(8)).map_err(|_| {
            "Could not open your browser. Check the default browser setting and try again."
        })?;
        if !outcome.status.success() || outcome.timed_out {
            return Err(
                "Could not open your browser. Check the default browser setting and try again."
                    .into(),
            );
        }
        Ok(())
    }
    fn run(
        &self,
        id: &str,
        tools: &Tools,
        stop: &AtomicBool,
        timeout: Duration,
        reauthenticate: bool,
    ) -> Result<()> {
        let program = provider::ChatProvider::Claude
            .program(tools)
            .ok_or("Install the official Claude Code runtime, then try Sign in again.")?;
        let version = run_child(
            tools,
            &program,
            &tools.home,
            &["--version".into()],
            Duration::from_secs(8),
            4096,
            stop,
            |_| Ok(()),
        )
        .map_err(|_| "Could not start Claude Code. Check its installation and try again.")?;
        if stop.load(Ordering::Acquire) {
            return Err("Sign-in cancelled".into());
        }
        if version.code != Some(0)
            || version.uncertain
            || String::from_utf8_lossy(&version.stdout).trim()
                != format!("{} (Claude Code)", provider::ChatProvider::Claude.version())
        {
            return Err(format!("This connection supports Claude Code {}. Install that runtime version, then try again.", provider::ChatProvider::Claude.version()));
        }
        if !reauthenticate && provider::claude_account_with_stop(tools, &program, stop).is_ok() {
            return Ok(());
        }
        if stop.load(Ordering::Acquire) {
            return Err("Sign-in cancelled".into());
        }
        let mut spec = provider::command_spec(
            tools,
            program.clone(),
            &tools.home,
            vec!["auth".into(), "login".into(), "--claudeai".into()],
        );
        spec.max_output_bytes = MAX_OUTPUT;
        let mut child = NativeRunner::spawn_duplex(&spec)
            .map_err(|_| "Could not start Claude sign-in. Check its installation and try again.")?;
        self.waiting(id, None);
        let deadline = Instant::now() + timeout;
        let mut output = LoginOutput::default();
        let mut input: Option<(zeroize::Zeroizing<String>, usize)> = None;
        loop {
            if stop.load(Ordering::Acquire) {
                let _ = child.stop_with_stream(Duration::from_millis(100), &mut |_| Ok(()));
                return Err("Sign-in cancelled".into());
            }
            if Instant::now() >= deadline {
                let _ = child.stop_with_stream(Duration::from_millis(100), &mut |_| Ok(()));
                return Err(
                    "Claude sign-in timed out. Start again and finish signing in in the browser."
                        .into(),
                );
            }
            if input.is_none() {
                if let Ok(mut inner) = self.inner.lock() {
                    input = inner
                        .attempts
                        .get_mut(id)
                        .and_then(|attempt| attempt.code.take())
                        .map(|code| (code, 0));
                }
            }
            if let Some((code, offset)) = &mut input {
                match child.try_write_stdin(&code.as_bytes()[*offset..]) {
                    Ok(0) => {
                        return Err(
                            "Claude closed the sign-in input. Start signing in again.".into()
                        )
                    }
                    Ok(count) => {
                        *offset += count;
                        if *offset == code.len() {
                            input = None;
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) => {}
                    Err(_) => {
                        return Err(
                            "Claude could not receive the sign-in code. Start signing in again."
                                .into(),
                        )
                    }
                }
            }
            let exited = child
                .poll()
                .map_err(|_| "Claude sign-in was interrupted. Try signing in again.")?;
            for chunk in child.take_stream_chunks() {
                if let Some(url) = output.push(chunk.stream, &chunk.bytes)? {
                    self.waiting(id, Some(url));
                }
                if output.take_code_prompt() {
                    self.code_prompt(id);
                }
            }
            if exited.is_some() {
                let outcome = child
                    .finish_exited_with_stream(&mut |chunk| {
                        // Output is bounded and classified; never forward credentials or URLs.
                        output
                            .push(chunk.stream, &chunk.bytes)
                            .map(|_| ())
                            .map_err(std::io::Error::other)
                    })
                    .map_err(|_| "Claude sign-in was interrupted. Try signing in again.")?;
                if stop.load(Ordering::Acquire) {
                    return Err("Sign-in cancelled".into());
                }
                // Old credentials can remain usable after a failed explicit
                // re-authentication. They do not make the new login successful.
                if reauthenticate && !outcome.status.success() {
                    return Err(output.failure());
                }
                // Exit alone is not evidence of authentication. Verify the official
                // runtime's account mode rather than trusting its printed message.
                if provider::claude_account_with_stop(tools, &program, stop).is_ok() {
                    return Ok(());
                }
                if stop.load(Ordering::Acquire) {
                    return Err("Sign-in cancelled".into());
                }
                if !outcome.status.success() {
                    return Err(output.failure());
                }
                return Err("Claude finished sign-in but a Claude subscription is not connected. Try again with your Claude account.".into());
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }
}
fn valid_id(value: &str) -> Result<()> {
    let id = Uuid::parse_str(value).map_err(|_| "A valid sign-in request identity is required")?;
    if id.is_nil() || id.to_string() != value {
        return Err("A valid sign-in request identity is required".into());
    }
    Ok(())
}
fn approved_auth_url(value: &str) -> bool {
    if value.len() > 8192 {
        return false;
    }
    let Ok(url) = tauri::Url::parse(value) else {
        return false;
    };
    url.scheme() == "https"
        && matches!(
            (url.host_str(), url.path()),
            (Some("claude.com"), "/cai/oauth/authorize") | (Some("claude.ai"), "/oauth/authorize")
        )
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && url
            .query_pairs()
            .any(|(key, value)| key == "response_type" && value == "code")
}
/// Strip CSI styling and OSC hyperlinks without ever treating an invisible
/// hyperlink target as a browser address. Incomplete sequences stay hidden
/// until their terminator arrives in a later bounded read.
fn plain_terminal_text(bytes: &[u8]) -> String {
    let mut result = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != 0x1b {
            if bytes[index] >= 0x20 || matches!(bytes[index], b'\n' | b'\r' | b'\t') {
                result.push(bytes[index]);
            }
            index += 1;
            continue;
        }
        index += 1;
        match bytes.get(index) {
            Some(b'[') => {
                index += 1;
                while index < bytes.len() && !(0x40..=0x7e).contains(&bytes[index]) {
                    index += 1;
                }
                index += usize::from(index < bytes.len());
            }
            Some(b']') => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == 0x07 {
                        index += 1;
                        break;
                    }
                    if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'\\') {
                        index += 2;
                        break;
                    }
                    index += 1;
                }
            }
            Some(_) => index += 1,
            None => break,
        }
    }
    String::from_utf8_lossy(&result).into_owned()
}
#[derive(Default)]
struct LoginOutput {
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    found_url: bool,
    prompt_count: usize,
    code_prompt: bool,
}
impl LoginOutput {
    fn push(&mut self, stream: ProcessStream, bytes: &[u8]) -> Result<Option<String>> {
        if self.stdout.len() + self.stderr.len() + bytes.len() > MAX_OUTPUT {
            return Err("Claude sign-in returned too much output. Try again using the official Claude Code app.".into());
        }
        let buffer = if stream == ProcessStream::Stdout {
            &mut self.stdout
        } else {
            &mut self.stderr
        };
        buffer.extend_from_slice(bytes);
        let text = plain_terminal_text(buffer);
        let prompt_count = [&self.stdout, &self.stderr]
            .iter()
            .map(|bytes| {
                let text = plain_terminal_text(bytes);
                text.matches("Paste code here if prompted").count()
                    + text.matches("Invalid code.").count()
            })
            .sum::<usize>();
        if prompt_count > self.prompt_count {
            self.code_prompt = true;
            self.prompt_count = prompt_count;
        }
        if self.found_url {
            return Ok(None);
        }
        for (offset, _) in text.match_indices("https://") {
            let candidate = &text[offset..];
            // Wait for an actual delimiter, so a URL split across reads cannot
            // expose a truncated OAuth state/challenge to the browser.
            let Some(end) = candidate.find(|c: char| {
                c.is_whitespace() || matches!(c, '\u{1b}' | '"' | '\'' | '<' | '>')
            }) else {
                continue;
            };
            let candidate = &candidate[..end];
            if approved_auth_url(candidate) {
                self.found_url = true;
                return Ok(Some(candidate.into()));
            }
        }
        Ok(None)
    }
    fn take_code_prompt(&mut self) -> bool {
        std::mem::take(&mut self.code_prompt)
    }
    fn failure(&self) -> String {
        let text = format!(
            "{} {}",
            String::from_utf8_lossy(&self.stdout),
            String::from_utf8_lossy(&self.stderr)
        )
        .to_lowercase();
        if [
            "econn",
            "enotfound",
            "fetch failed",
            "network",
            "certificate",
            "timed out",
        ]
        .iter()
        .any(|needle| text.contains(needle))
        {
            "Claude could not reach its sign-in service. Check your internet connection or proxy settings, then try again.".into()
        } else {
            "Claude sign-in did not complete. Try again and finish the browser steps, or run `claude auth login --claudeai` in your terminal.".into()
        }
    }
}
impl Drop for LoginOutput {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.stdout.zeroize();
        self.stderr.zeroize();
    }
}

#[tauri::command]
pub fn get_claude_login_status(
    state: State<'_, Arc<ClaudeLoginBroker>>,
    request: Option<ClaudeLoginStatusRequest>,
) -> Result<ClaudeLoginStatus> {
    match request {
        Some(request) => state.original_status(request),
        None => state.status(),
    }
}
#[tauri::command]
pub fn start_claude_login(
    state: State<'_, Arc<ClaudeLoginBroker>>,
    chat: State<'_, Arc<super::DirectChatBroker>>,
    request: ClaudeLoginStartRequest,
) -> Result<ClaudeLoginStatus> {
    state
        .inner()
        .start(request, Tools::discover(), Some(Arc::clone(chat.inner())))
}
#[tauri::command]
pub fn cancel_claude_login(
    state: State<'_, Arc<ClaudeLoginBroker>>,
    request: ClaudeLoginRequest,
) -> Result<ClaudeLoginStatus> {
    state.cancel(request)
}
#[tauri::command]
pub fn submit_claude_login_code(
    state: State<'_, Arc<ClaudeLoginBroker>>,
    request: ClaudeLoginCodeRequest,
) -> Result<ClaudeLoginStatus> {
    state.submit_code(request)
}
#[tauri::command]
pub async fn open_claude_login_browser(
    state: State<'_, Arc<ClaudeLoginBroker>>,
    request: ClaudeLoginRequest,
) -> Result<()> {
    let broker = Arc::clone(state.inner());
    tauri::async_runtime::spawn_blocking(move || broker.open_browser(request))
        .await
        .map_err(|_| "Opening the sign-in browser was interrupted")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};
    struct Fixture {
        _root: tempfile::TempDir,
        tools: Tools,
    }
    impl Fixture {
        fn new(body: &str) -> Self {
            let root = tempfile::tempdir().unwrap();
            let home = root.path().to_path_buf();
            fs::create_dir_all(home.join(".local/bin")).unwrap();
            let executable = home.join(".local/bin/claude");
            let script = format!(
                r##"#!/bin/sh
if [ "$1" = "--version" ]; then echo '{version} (Claude Code)'; exit; fi
if [ "$1 $2" = 'auth status' ]; then
  if [ -f "$HOME/signed-in" ]; then echo '{{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"fixture@example.invalid","orgId":"test"}}'; else echo '{{"loggedIn":false}}'; exit 1; fi
  exit
fi
if [ "$1 $2 $3" != 'auth login --claudeai' ]; then exit 23; fi
{body}
"##,
                version = provider::ChatProvider::Claude.version()
            );
            fs::write(&executable, script).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
            Self {
                _root: root,
                tools: Tools {
                    codex: None,
                    git: None,
                    home,
                    path: "/usr/bin:/bin".into(),
                    timeout: Duration::from_secs(5),
                },
            }
        }
    }
    fn wait(
        broker: &ClaudeLoginBroker,
        predicate: impl Fn(&ClaudeLoginStatus) -> bool,
    ) -> ClaudeLoginStatus {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let status = broker.status().unwrap();
            if predicate(&status) {
                return status;
            }
            assert!(Instant::now() < deadline, "last status: {status:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    fn start(
        broker: &Arc<ClaudeLoginBroker>,
        fixture: &Fixture,
        command_id: &str,
    ) -> ClaudeLoginStatus {
        broker
            .start(
                ClaudeLoginStartRequest {
                    command_id: command_id.into(),
                    reauthenticate: false,
                },
                fixture.tools.clone(),
                None,
            )
            .unwrap()
    }
    fn start_mode(
        broker: &Arc<ClaudeLoginBroker>,
        fixture: &Fixture,
        command: &str,
        reauthenticate: bool,
    ) -> Result<ClaudeLoginStatus> {
        broker.start(
            ClaudeLoginStartRequest {
                command_id: command.into(),
                reauthenticate,
            },
            fixture.tools.clone(),
            None,
        )
    }
    fn launch_count(fixture: &Fixture) -> usize {
        fs::read_to_string(fixture.tools.home.join("launches"))
            .unwrap()
            .lines()
            .count()
    }
    #[test]
    fn omitted_reauthentication_flag_preserves_default_contract() {
        let command = Uuid::new_v4().to_string();
        let parse = |value| serde_json::from_value::<ClaudeLoginStartRequest>(value);
        assert!(
            !parse(serde_json::json!({"commandId":command}))
                .unwrap()
                .reauthenticate
        );
        assert!(
            parse(serde_json::json!({"commandId":command,"reauthenticate":true}))
                .unwrap()
                .reauthenticate
        );
        assert!(parse(serde_json::json!({"commandId":command,"reauthenticate":"true"})).is_err());
        assert!(parse(serde_json::json!({"commandId":command,"reauthenticate":null})).is_err());
    }
    #[test]
    fn signed_in_explicit_reauthentication_runs_login_once_and_retains_mode() {
        let fixture = Fixture::new("echo launched >> \"$HOME/launches\"\necho 'https://claude.ai/oauth/authorize?response_type=code&state=fixture'\nwhile [ ! -f \"$HOME/release-login\" ]; do sleep 0.01; done\nexit 0");
        fs::write(fixture.tools.home.join("signed-in"), "").unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        let command = Uuid::new_v4().to_string();
        let original = start_mode(&broker, &fixture, &command, true).unwrap();
        wait(&broker, |s| s.can_open_browser);
        assert_eq!(
            start_mode(&broker, &fixture, &command, true).unwrap().id,
            original.id
        );
        assert!(start_mode(&broker, &fixture, &command, false).is_err());
        assert!(start_mode(&broker, &fixture, &Uuid::new_v4().to_string(), false).is_err());
        assert_eq!(launch_count(&fixture), 1);
        fs::write(fixture.tools.home.join("release-login"), "").unwrap();
        let completed = wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
        assert_eq!(completed.id, original.id);
        assert_eq!(
            start_mode(&broker, &fixture, &command, true).unwrap().phase,
            ClaudeLoginPhase::Completed
        );
        assert!(start_mode(&broker, &fixture, &command, false).is_err());
        assert_eq!(launch_count(&fixture), 1);
    }
    #[test]
    fn active_default_login_rejects_different_mode_without_alias_or_cancellation() {
        let fixture = Fixture::new("echo launched >> \"$HOME/launches\"\necho 'https://claude.ai/oauth/authorize?response_type=code&state=fixture'\nwhile :; do sleep 1; done");
        let broker = Arc::new(ClaudeLoginBroker::default());
        let command = Uuid::new_v4().to_string();
        let rejected = Uuid::new_v4().to_string();
        let original = start(&broker, &fixture, &command);
        wait(&broker, |s| s.can_open_browser);
        assert!(start_mode(&broker, &fixture, &command, true).is_err());
        assert!(start_mode(&broker, &fixture, &rejected, true).is_err());
        {
            let inner = broker.inner.lock().unwrap();
            assert!(!inner.commands.contains_key(&rejected));
            assert!(!inner.attempts[original.id.as_ref().unwrap()]
                .stop
                .load(Ordering::Acquire));
        }
        assert_eq!(launch_count(&fixture), 1);
        broker
            .cancel(ClaudeLoginRequest {
                id: original.id.unwrap(),
            })
            .unwrap();
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Cancelled);
    }
    #[test]
    fn failed_explicit_reauthentication_is_not_success_when_old_account_remains() {
        let fixture = Fixture::new("echo launched >> \"$HOME/launches\"\nexit 1");
        fs::write(fixture.tools.home.join("signed-in"), "").unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        let command = Uuid::new_v4().to_string();
        start_mode(&broker, &fixture, &command, true).unwrap();
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Failed);
        assert_eq!(
            start_mode(&broker, &fixture, &command, true).unwrap().phase,
            ClaudeLoginPhase::Failed
        );
        assert!(fixture.tools.home.join("signed-in").exists());
        assert_eq!(launch_count(&fixture), 1);
    }
    #[test]
    fn cancelled_explicit_reauthentication_retains_original_and_old_account() {
        let fixture = Fixture::new("echo launched >> \"$HOME/launches\"\necho 'https://claude.ai/oauth/authorize?response_type=code&state=fixture'\nwhile :; do sleep 1; done");
        fs::write(fixture.tools.home.join("signed-in"), "").unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        let command = Uuid::new_v4().to_string();
        let original = start_mode(&broker, &fixture, &command, true).unwrap();
        wait(&broker, |s| s.can_open_browser);
        broker
            .cancel(ClaudeLoginRequest {
                id: original.id.clone().unwrap(),
            })
            .unwrap();
        let cancelled = wait(&broker, |s| s.phase == ClaudeLoginPhase::Cancelled);
        assert_eq!(cancelled.id, original.id);
        assert_eq!(
            start_mode(&broker, &fixture, &command, true).unwrap().phase,
            ClaudeLoginPhase::Cancelled
        );
        assert!(fixture.tools.home.join("signed-in").exists());
        assert_eq!(launch_count(&fixture), 1);
    }
    #[test]
    fn cancellation_before_final_publication_cannot_become_completed() {
        let broker = ClaudeLoginBroker::default();
        let id = Uuid::new_v4().to_string();
        {
            let mut inner = broker.inner.lock().unwrap();
            inner.current = Some(id.clone());
            inner.attempts.insert(
                id.clone(),
                Attempt {
                    status: ClaudeLoginStatus {
                        id: Some(id.clone()),
                        phase: ClaudeLoginPhase::Waiting,
                        message: "Reconciling".into(),
                        can_open_browser: false,
                        can_submit_code: false,
                    },
                    reauthenticate: true,
                    stop: Arc::new(AtomicBool::new(false)),
                    browser_url: None,
                    code: None,
                },
            );
        }
        broker
            .cancel(ClaudeLoginRequest { id: id.clone() })
            .unwrap();
        broker.finish(&id, ClaudeLoginPhase::Completed, "Connected");
        assert_eq!(broker.status().unwrap().phase, ClaudeLoginPhase::Cancelled);
    }

    #[test]
    fn browser_dispatch_rechecks_original_after_captured_page_is_revoked() {
        use std::sync::mpsc;
        for change in ["cancel", "finish", "url", "mode", "shutdown", "unchanged"] {
            let broker = Arc::new(ClaudeLoginBroker::default());
            let id = Uuid::new_v4().to_string();
            broker.inner.lock().unwrap().attempts.insert(
                id.clone(),
                Attempt {
                    status: ClaudeLoginStatus {
                        id: Some(id.clone()),
                        phase: ClaudeLoginPhase::Waiting,
                        message: "waiting".into(),
                        can_open_browser: true,
                        can_submit_code: false,
                    },
                    reauthenticate: true,
                    stop: Arc::new(AtomicBool::new(false)),
                    browser_url: Some(
                        "https://claude.ai/oauth/authorize?response_type=code&state=original"
                            .into(),
                    ),
                    code: None,
                },
            );
            let (captured_tx, captured_rx) = mpsc::channel();
            let (resume_tx, resume_rx) = mpsc::channel();
            let called = Arc::new(AtomicBool::new(false));
            let worker_broker = Arc::clone(&broker);
            let worker_called = Arc::clone(&called);
            let worker_id = id.clone();
            let worker = std::thread::spawn(move || {
                let (url, mode) = worker_broker.browser_snapshot(&worker_id).unwrap();
                captured_tx.send(()).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(5)).unwrap();
                worker_broker.dispatch_browser(&worker_id, mode, &url, || {
                    assert!(
                        worker_broker.inner.try_lock().is_err(),
                        "creation must hold the final dispatch gate"
                    );
                    worker_called.store(true, Ordering::Release);
                    Ok(())
                })
            });
            captured_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            match change {
                "cancel" => {
                    broker
                        .cancel(ClaudeLoginRequest { id: id.clone() })
                        .unwrap();
                }
                "finish" => broker.finish(&id, ClaudeLoginPhase::Completed, "connected"),
                "url" => {
                    broker
                        .inner
                        .lock()
                        .unwrap()
                        .attempts
                        .get_mut(&id)
                        .unwrap()
                        .browser_url = Some(
                        "https://claude.ai/oauth/authorize?response_type=code&state=replaced"
                            .into(),
                    )
                }
                "mode" => {
                    broker
                        .inner
                        .lock()
                        .unwrap()
                        .attempts
                        .get_mut(&id)
                        .unwrap()
                        .reauthenticate = false
                }
                "shutdown" => broker.shutdown(),
                _ => {}
            }
            resume_tx.send(()).unwrap();
            let result = worker.join().unwrap();
            assert_eq!(result.is_ok(), change == "unchanged", "{change}");
            assert_eq!(
                called.load(Ordering::Acquire),
                change == "unchanged",
                "{change}"
            );
            // The process-wait phase may run only after the guard is released.
            assert!(broker.inner.try_lock().is_ok());
        }
    }

    #[test]
    fn original_status_is_read_only_and_survives_a_new_current_attempt() {
        let fixture =
            Fixture::new("echo launched >> \"$HOME/launches\"\ntouch \"$HOME/signed-in\"\nexit 0");
        let broker = Arc::new(ClaudeLoginBroker::default());
        let original_command = Uuid::new_v4().to_string();
        let original = start(&broker, &fixture, &original_command);
        assert_eq!(
            broker
                .original_status(ClaudeLoginStatusRequest {
                    command_id: original_command.clone()
                })
                .unwrap()
                .id,
            original.id
        );
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
        let new_command = Uuid::new_v4().to_string();
        let current = start_mode(&broker, &fixture, &new_command, true).unwrap();
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
        assert_ne!(original.id, current.id);
        assert_eq!(broker.status().unwrap().id, current.id);
        let historical = broker
            .original_status(ClaudeLoginStatusRequest {
                command_id: original_command.clone(),
            })
            .unwrap();
        assert_eq!(historical.id, original.id);
        assert_eq!(historical.phase, ClaudeLoginPhase::Completed);
        let missing = Uuid::new_v4().to_string();
        for command_id in [&missing, "invalid", "00000000-0000-0000-0000-000000000000"] {
            assert!(broker
                .original_status(ClaudeLoginStatusRequest {
                    command_id: command_id.into()
                })
                .is_err());
        }
        let inner = broker.inner.lock().unwrap();
        assert_eq!(inner.commands.len(), 2);
        assert_eq!(inner.attempts.len(), 2);
        assert!(!inner.commands.contains_key(&missing));
        assert_eq!(inner.current, current.id);
        assert_eq!(launch_count(&fixture), 2);
        drop(inner);
        // Process-local history cannot be reconstructed by a read after restart.
        assert!(ClaudeLoginBroker::default()
            .original_status(ClaudeLoginStatusRequest {
                command_id: original_command
            })
            .is_err());
    }

    #[test]
    fn auth_url_is_bounded_and_origin_scoped() {
        assert!(approved_auth_url(
            "https://claude.com/cai/oauth/authorize?response_type=code&state=fixture"
        ));
        assert!(!approved_auth_url(
            "https://platform.claude.com/oauth/authorize?response_type=code&state=fixture"
        ));
        assert!(approved_auth_url(
            "https://claude.ai/oauth/authorize?response_type=code"
        ));
        for url in [
            "http://claude.ai/oauth/authorize?response_type=code",
            "https://claude.ai.evil.test/oauth/authorize?response_type=code",
            "https://user@claude.ai/oauth/authorize?response_type=code",
            "https://claude.ai:444/oauth/authorize?response_type=code",
            "https://claude.ai/oauth/authorize?response_type=token",
            "https://claude.ai/other?response_type=code",
            "https://claude.ai/oauth/authorize?response_type=code#token",
        ] {
            assert!(!approved_auth_url(url), "{url}");
        }
    }
    #[test]
    fn fragmented_url_waits_for_delimiter_and_raw_output_is_never_serialized() {
        let mut output = LoginOutput::default();
        assert!(output
            .push(
                ProcessStream::Stderr,
                b"Open https://claude.ai/oauth/authorize?response_type=code&state=part"
            )
            .unwrap()
            .is_none());
        let url = output
            .push(
                ProcessStream::Stderr,
                b"two\nsecret-token-should-not-escape",
            )
            .unwrap()
            .unwrap();
        assert!(url.ends_with("state=parttwo"));
        assert!(!output.failure().contains("secret-token"));
        assert!(output
            .push(ProcessStream::Stdout, &vec![b'x'; MAX_OUTPUT])
            .is_err());
    }
    #[test]
    fn official_login_reconciles_actual_account_and_retains_request_identity() {
        let fixture = Fixture::new("touch \"$HOME/signed-in\"\nexit 0");
        let broker = Arc::new(ClaudeLoginBroker::default());
        let command = Uuid::new_v4().to_string();
        let first = start(&broker, &fixture, &command);
        let completed = wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
        assert_eq!(first.id, completed.id);
        assert_eq!(
            start(&broker, &fixture, &command).phase,
            ClaudeLoginPhase::Completed
        );
        assert!(!completed.can_open_browser);
    }
    #[test]
    fn success_text_and_exit_zero_do_not_claim_authenticated() {
        let fixture = Fixture::new("echo 'Success! token=do-not-expose'\nexit 0");
        let broker = Arc::new(ClaudeLoginBroker::default());
        start(&broker, &fixture, &Uuid::new_v4().to_string());
        let status = wait(&broker, |s| s.phase == ClaudeLoginPhase::Failed);
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("do-not-expose"));
    }
    #[test]
    fn duplicate_start_joins_owned_attempt_cancel_stops_and_retries_require_new_identity() {
        let fixture = Fixture::new("echo 'https://claude.ai/oauth/authorize?response_type=code&state=private-state'\necho launched >> \"$HOME/launches\"\nwhile :; do sleep 1; done");
        let broker = Arc::new(ClaudeLoginBroker::default());
        let one = Uuid::new_v4().to_string();
        let two = Uuid::new_v4().to_string();
        let first = start(&broker, &fixture, &one);
        wait(&broker, |s| s.can_open_browser);
        assert_eq!(first.id, start(&broker, &fixture, &two).id);
        assert!(!serde_json::to_string(&broker.status().unwrap())
            .unwrap()
            .contains("private-state"));
        broker
            .cancel(ClaudeLoginRequest {
                id: first.id.unwrap(),
            })
            .unwrap();
        let cancelled = wait(&broker, |s| s.phase == ClaudeLoginPhase::Cancelled);
        assert!(!cancelled.can_open_browser);
        assert_eq!(
            broker
                .original_status(ClaudeLoginStatusRequest {
                    command_id: two.clone()
                })
                .unwrap()
                .id,
            cancelled.id
        );
        assert_eq!(
            start(&broker, &fixture, &two).phase,
            ClaudeLoginPhase::Cancelled
        );
        assert_eq!(
            fs::read_to_string(fixture.tools.home.join("launches"))
                .unwrap()
                .lines()
                .count(),
            1
        );
    }
    #[test]
    fn shutdown_cancels_pending_login_and_prevents_new_launches() {
        let fixture = Fixture::new("while :; do sleep 1; done");
        let broker = Arc::new(ClaudeLoginBroker::default());
        start(&broker, &fixture, &Uuid::new_v4().to_string());
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Waiting);
        broker.shutdown();
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Cancelled);
        assert!(broker
            .start(
                ClaudeLoginStartRequest {
                    command_id: Uuid::new_v4().to_string(),
                    reauthenticate: false,
                },
                fixture.tools.clone(),
                None
            )
            .is_err());
    }
    #[test]
    fn terminal_styling_and_hidden_hyperlinks_do_not_change_browser_destination() {
        let mut output = LoginOutput::default();
        let text = b"\x1b]8;;https://evil.test/\x07\x1b[32mhttps://claude.com/cai/oauth/authorize?response_type=code&state=fixture\x1b[0m\x1b]8;;\x07\nPaste code here if prompted > ";
        let url = output.push(ProcessStream::Stdout, text).unwrap().unwrap();
        assert!(url.starts_with("https://claude.com/cai/oauth/authorize?"));
        assert!(output.take_code_prompt());
        assert!(!output.take_code_prompt());
        assert!(!url.contains("evil"));
    }
    #[test]
    fn browser_fallback_code_is_sent_to_official_stdin_without_serialization() {
        let fixture = Fixture::new("printf 'Paste code here if prompted > '\nIFS= read -r code\nif [ \"$code\" != 'private-code#private-state' ]; then exit 30; fi\ntouch \"$HOME/signed-in\"\nexit 0");
        let broker = Arc::new(ClaudeLoginBroker::default());
        let started = start(&broker, &fixture, &Uuid::new_v4().to_string());
        wait(&broker, |s| s.can_submit_code);
        let id = started.id.unwrap();
        for code in [
            "missing-state",
            "#state",
            "code#",
            "code#state#extra",
            "code\n#state",
        ] {
            assert!(broker
                .submit_code(ClaudeLoginCodeRequest {
                    id: id.clone(),
                    code: code.into()
                })
                .is_err());
        }
        let status = broker
            .submit_code(ClaudeLoginCodeRequest {
                id,
                code: "private-code#private-state".into(),
            })
            .unwrap();
        assert!(!status.can_submit_code);
        assert!(!serde_json::to_string(&status)
            .unwrap()
            .contains("private-code"));
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
    }
    #[test]
    fn login_timeout_reaps_process_and_preserves_actionable_state() {
        let fixture = Fixture::new("while :; do sleep 1; done");
        let broker = ClaudeLoginBroker::default();
        let error = broker
            .run(
                &Uuid::new_v4().to_string(),
                &fixture.tools,
                &AtomicBool::new(false),
                Duration::from_millis(60),
                false,
            )
            .unwrap_err();
        assert!(error.contains("timed out"));
    }
    #[test]
    fn already_authenticated_account_does_not_start_a_second_login() {
        let fixture = Fixture::new("echo launched > \"$HOME/should-not-launch\"\nexit 1");
        fs::write(fixture.tools.home.join("signed-in"), "").unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        start(&broker, &fixture, &Uuid::new_v4().to_string());
        wait(&broker, |s| s.phase == ClaudeLoginPhase::Completed);
        assert!(!fixture.tools.home.join("should-not-launch").exists());
    }
    #[test]
    fn invalid_provider_output_is_classified_without_revealing_credentials() {
        let mut output = LoginOutput::default();
        output
            .push(
                ProcessStream::Stderr,
                b"network error token=private-secret https://evil.test\n",
            )
            .unwrap();
        assert!(output.failure().contains("internet"));
        assert!(!output.failure().contains("private-secret"));
        assert!(!output.found_url);
    }
    #[test]
    fn shutdown_cancels_an_in_flight_official_account_probe() {
        let fixture = Fixture::new("exit 1");
        let program = fixture.tools.home.join(".local/bin/claude");
        let script = fs::read_to_string(&program).unwrap().replace(
            "if [ \"$1 $2\" = 'auth status' ]; then",
            "if [ \"$1 $2\" = 'auth status' ]; then\n  echo \"$$\" > \"$HOME/status-pid\"\n  while :; do sleep 1; done",
        );
        fs::write(&program, script).unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        start(&broker, &fixture, &Uuid::new_v4().to_string());
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid_file = fixture.tools.home.join("status-pid");
        while !pid_file.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(10));
        }
        let pid: i32 = fs::read_to_string(pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        let shutdown_start = Instant::now();
        broker.shutdown();
        assert!(shutdown_start.elapsed() < Duration::from_secs(2));
        assert_eq!(broker.status().unwrap().phase, ClaudeLoginPhase::Cancelled);
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "owned status process must be reaped"
        );
    }
    #[test]
    fn unsupported_runtime_is_actionable_and_never_opens_browser() {
        let fixture = Fixture::new("exit 0");
        // An unsupported version is independent of any host-wide installation.
        fs::write(
            fixture.tools.home.join(".local/bin/claude"),
            "#!/bin/sh\necho '0.0.0 (Claude Code)'\n",
        )
        .unwrap();
        let broker = Arc::new(ClaudeLoginBroker::default());
        start(&broker, &fixture, &Uuid::new_v4().to_string());
        let failed = wait(&broker, |s| s.phase == ClaudeLoginPhase::Failed);
        assert!(failed
            .message
            .contains(provider::ChatProvider::Claude.version()));
        assert!(!failed.can_open_browser);
    }
}

#[cfg(test)]
mod native_activity_boundary_tests {
    use super::*;
    #[test]
    fn closed_app_epoch_refuses_sign_in_before_original_or_process_creation() {
        let activity = crate::native_activity::NativeActivity::new();
        let broker = Arc::new(ClaudeLoginBroker::with_activity(Arc::clone(&activity)));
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
                ClaudeLoginStartRequest {
                    command_id: Uuid::new_v4().to_string(),
                    reauthenticate: false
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
