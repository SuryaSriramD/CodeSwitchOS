//! New-session input correlation only. Neither these native UUIDs nor a replay
//! establish exact account, confinement, provider delivery or permission to send.
use super::{
    invalid, BootstrapObservation, InitialFrameParts, NativeInitialFrame, OrdinaryRuntimeIdentity,
    OrdinaryRuntimeOwner,
};
use crate::{runner::CommandSpec, ProviderKind};
use serde_json::{json, Value};
use std::io;
use uuid::Uuid;

/// Immutable native input with fresh identities. No Clone/Serde/from-UUID path.
/// Binding a launch only freezes protocol correlation; it does not qualify it.
pub struct ClaudeTurnInput {
    session: String,
    message: String,
    prompt: String,
    model: Option<String>,
    effort: Option<String>,
}
impl ClaudeTurnInput {
    pub fn new(prompt: String, model: Option<String>, effort: Option<String>) -> io::Result<Self> {
        if prompt.trim().is_empty()
            || prompt.len() > 128 * 1024
            || prompt.contains('\0')
            || [&model, &effort]
                .into_iter()
                .flatten()
                .any(|v| v.is_empty() || v.len() > 256 || v.chars().any(char::is_control))
        {
            return Err(invalid("Original bounded Claude input is unavailable"));
        }
        Ok(Self {
            session: Uuid::new_v4().to_string(),
            message: Uuid::new_v4().to_string(),
            prompt,
            model,
            effort,
        })
    }
    pub fn prompt(&self) -> &str {
        &self.prompt
    }
    pub fn settings(&self) -> Value {
        json!([self.model, self.effort])
    }
    pub fn retained_bytes(&self) -> io::Result<usize> {
        Ok(serde_json::to_vec(&json!([
            self.session,
            self.message,
            self.prompt,
            self.model,
            self.effort
        ]))
        .map_err(invalid)?
        .len())
    }
    /// Called before measuring/freezing the exact launch. Never resume/adopt a
    /// caller-selected session, or silently override existing model settings.
    pub fn bind_launch(&self, spec: &mut CommandSpec) -> io::Result<()> {
        if spec
            .args
            .iter()
            .any(|arg| arg.to_str().is_none_or(reserved_argument))
        {
            return Err(invalid(
                "Claude new-session launch already has identity/settings arguments",
            ));
        }
        spec.args
            .extend(["--session-id".into(), self.session.clone().into()]);
        for (flag, value) in [("--model", &self.model), ("--effort", &self.effort)] {
            if let Some(value) = value {
                spec.args.extend([flag.into(), value.into()]);
            }
        }
        self.validate_launch(spec)
    }
    pub fn validate_launch(&self, spec: &CommandSpec) -> io::Result<()> {
        if capture_launch(spec)
            .as_ref()
            .is_none_or(|v| !self.matches(v))
        {
            return Err(invalid(
                "Claude launch differs from the original native session/input",
            ));
        }
        Ok(())
    }
    fn matches(&self, launch: &ClaudeLaunch) -> bool {
        self.session == launch.session && self.model == launch.model && self.effort == launch.effort
    }
}
fn reserved_argument(arg: &str) -> bool {
    matches!(
        arg.split('=').next().unwrap_or(arg),
        "--session-id"
            | "--resume"
            | "--continue"
            | "--fork-session"
            | "--model"
            | "--effort"
            | "-r"
            | "-c"
            | "--"
    )
}
pub(super) struct ClaudeLaunch {
    session: String,
    model: Option<String>,
    effort: Option<String>,
}
pub(super) fn capture_launch(spec: &CommandSpec) -> Option<ClaudeLaunch> {
    let mut session = None;
    let mut model = None;
    let mut effort = None;
    let mut args = spec.args.iter();
    while let Some(arg) = args.next() {
        let arg = arg.to_str()?;
        let slot = match arg {
            "--session-id" => &mut session,
            "--model" => &mut model,
            "--effort" => &mut effort,
            _ if reserved_argument(arg) => return None,
            _ => continue,
        };
        if slot.is_some() {
            return None;
        }
        let value = args.next()?.to_str()?;
        if value.is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
            return None;
        }
        *slot = Some(value.to_owned());
    }
    let session = session?;
    let id = Uuid::parse_str(&session).ok()?;
    if id.is_nil() || id.to_string() != session {
        return None;
    }
    Some(ClaudeLaunch {
        session,
        model,
        effort,
    })
}

impl OrdinaryRuntimeOwner {
    /// Builds an inert first-frame token from this actual new-session process.
    /// Claude's current bootstrap remains exact-account UNAVAILABLE. The
    /// coordinator MUST refuse admission until independent genuine evidence can
    /// satisfy that requirement; constructing this token never supplies it.
    pub fn begin_claude_input(
        &mut self,
        identity: &OrdinaryRuntimeIdentity,
        input: ClaudeTurnInput,
    ) -> io::Result<()> {
        self.verify_original(identity)?;
        if self.first_input.claimed
            || self.thread_started
            || self.metadata.is_some()
            || !matches!(
                self.observation,
                Some(BootstrapObservation::ClaudeExactAccountUnavailable { .. })
            )
        {
            return Err(invalid("Original Claude new-session setup is unavailable"));
        }
        self.thread_started = true; // A failed or lost handoff cannot mint again.
        let launch = self
            .claude_launch
            .as_ref()
            .ok_or_else(|| invalid("Original Claude launch binding is unavailable"))?;
        if !input.matches(launch) {
            return Err(invalid("Original Claude launch identity/settings changed"));
        }
        let mut bytes = serde_json::to_vec(&claude_user_message(
            &input.session,
            &input.message,
            &input.prompt,
        ))
        .map_err(invalid)?;
        bytes.push(b'\n');
        if bytes.len() > 1024 * 1024 {
            return Err(invalid("Initial Claude frame exceeds its bound"));
        }
        self.prepared_frame = Some(NativeInitialFrame {
            original: self.identity.clone(),
            parts: InitialFrameParts {
                provider: ProviderKind::Claude,
                bytes,
                native_session: input.session,
            },
        });
        Ok(())
    }
    /// Correlation against the exact original frame and actual owned cursor,
    /// never a supplied `fully_written` flag. A replay is not settlement.
    pub fn observe_claude_input_replay(
        &self,
        identity: &OrdinaryRuntimeIdentity,
        frame: &NativeInitialFrame,
        value: &Value,
    ) -> io::Result<bool> {
        self.verify_original(identity)?;
        if !frame.original.same_original(identity)
            || frame.parts.provider != ProviderKind::Claude
            || self.first_input.frame != frame.parts.bytes
        {
            return Err(invalid(
                "Claude replay belongs to a different original frame",
            ));
        }
        let sent: Value = serde_json::from_slice(frame.bytes()).map_err(invalid)?;
        exact_claude_input_replay(
            value,
            sent["uuid"]
                .as_str()
                .ok_or_else(|| invalid("Missing original input UUID"))?,
            frame.native_session(),
            sent["message"]["content"]
                .as_str()
                .ok_or_else(|| invalid("Missing original input content"))?,
            self.first_input_complete(),
        )
    }
}
/// Pure protocol encoding shared with the separately authorized legacy loop.
/// Supplied IDs here are data only and cannot construct a NativeInitialFrame.
pub fn claude_user_message(session_id: &str, input_id: &str, prompt: &str) -> Value {
    json!({"type":"user","session_id":session_id,"uuid":input_id,"message":{"role":"user","content":prompt}})
}
/// Pinned 2.1.283 normalization: one text block equals a string. No joining,
/// trimming or foreign/partial input acknowledgment. This pure parser grants nothing.
pub fn exact_claude_input_replay(
    value: &Value,
    input_id: &str,
    session_id: &str,
    prompt: &str,
    fully_written: bool,
) -> io::Result<bool> {
    if value["uuid"] != input_id {
        return Ok(false);
    }
    if !fully_written {
        return Err(invalid(
            "Claude acknowledged input before its frame was fully written",
        ));
    }
    if value["session_id"] != session_id {
        return Err(invalid(
            "Claude input acknowledgment has a different or missing session",
        ));
    }
    if value["type"] != "user"
        || value["message"]["role"] != "user"
        || value["isReplay"] != true
        || !value["parent_tool_use_id"].is_null()
    {
        return Err(invalid(
            "Claude input acknowledgment does not match its original message",
        ));
    }
    let exact = match &value["message"]["content"] {
        Value::String(text) => text == prompt,
        Value::Array(blocks) if blocks.len() == 1 && blocks[0].is_object() => {
            blocks[0]["type"] == "text" && blocks[0]["text"].as_str() == Some(prompt)
        }
        _ => false,
    };
    if !exact {
        return Err(invalid("Claude acknowledged different input"));
    }
    Ok(true)
}
#[cfg(test)]
#[path = "ordinary_claude_input_tests.rs"]
mod tests;
