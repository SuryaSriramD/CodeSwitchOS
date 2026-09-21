use super::*;
use crate::{ClaudeAdapter, EventBody, NativeAdapter};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};

/// Claude structured CLI profile. Public CLI/SDK documentation establishes
/// user-message streaming and exact replay; control-protocol approvals and
/// interrupts remain unsupported here until the installed CLI is qualified.
#[derive(Debug)]
pub struct ClaudeSession {
    profile: SessionProfile,
    native_session: String,
    resumed: bool,
    initialized: bool,
    fenced: bool,
    active: Option<TurnIntent>,
    echoed: bool,
    used_actions: BTreeSet<String>,
    used_dispatches: BTreeSet<String>,
    core_identity: Option<(String, u64)>,
    used_messages: BTreeSet<String>,
    event_digests: BTreeMap<String, String>,
}

impl ClaudeSession {
    pub fn new(
        profile: SessionProfile,
        native_session: String,
        resumed: bool,
    ) -> Result<Self, SessionError> {
        if profile.provider != ProviderKind::Claude || !uuid(&native_session) {
            return Err(SessionError::UnsupportedProfile);
        }
        Ok(Self {
            profile,
            native_session,
            resumed,
            initialized: false,
            fenced: false,
            active: None,
            echoed: false,
            used_actions: BTreeSet::new(),
            used_dispatches: BTreeSet::new(),
            core_identity: None,
            used_messages: BTreeSet::new(),
            event_digests: BTreeMap::new(),
        })
    }
    /// Fixed reviewed argument vocabulary, never arbitrary caller CLI flags.
    /// `--bare` is excluded because its auth path requires API credentials.
    /// This restricts CLI behavior; it is not a qualified filesystem sandbox.
    pub fn arguments(&self) -> Vec<String> {
        [
            "--print",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--include-partial-messages",
            "--replay-user-messages",
            "--permission-mode",
            "dontAsk",
            "--tools",
            "Read,Glob,Grep",
            "--allowedTools",
            "Read,Glob,Grep",
            "--safe-mode",
            "--disable-slash-commands",
            "--no-chrome",
            "--setting-sources",
            "",
            "--strict-mcp-config",
            "--mcp-config",
            "{\"mcpServers\":{}}",
            "--model",
            &self.profile.model,
            if self.resumed {
                "--resume"
            } else {
                "--session-id"
            },
            &self.native_session,
        ]
        .into_iter()
        .map(str::to_owned)
        .collect()
    }
    pub fn native_session_id(&self) -> &str {
        &self.native_session
    }
    pub fn active_binding(&self) -> Option<&TurnBinding> {
        self.active.as_ref().map(|a| &a.binding)
    }
    pub fn fence(&mut self) {
        self.fenced = true;
    }
    /// No unverified stdio control frame is invented. Caller stops the actual
    /// bound runner, retains its writer, and reconciles effects.
    pub fn request_runner_stop(&mut self, binding: &TurnBinding) -> Result<(), SessionError> {
        self.healthy()?;
        if self.active.as_ref().map(|a| &a.binding) != Some(binding) {
            return Err(SessionError::BindingMismatch);
        }
        self.fence();
        Ok(())
    }
    fn healthy(&self) -> Result<(), SessionError> {
        if self.fenced {
            Err(SessionError::Fenced)
        } else {
            Ok(())
        }
    }
    pub fn start_turn(&mut self, intent: TurnIntent) -> Result<OutboundFrame, SessionError> {
        self.healthy()?;
        if self.active.is_some() {
            return Err(SessionError::InvalidState);
        }
        if intent.profile_digest != self.profile.digest() {
            return Err(SessionError::BindingMismatch);
        }
        let core = (
            intent.binding.core_instance.clone(),
            intent.binding.core_generation,
        );
        if self
            .core_identity
            .as_ref()
            .is_some_and(|previous| previous != &core)
        {
            return Err(SessionError::BindingMismatch);
        }
        if self.used_actions.len() >= MAX_SESSION_TURNS {
            return Err(SessionError::LimitExceeded);
        }
        if self.used_actions.contains(&intent.binding.action_id)
            || self.used_dispatches.contains(&intent.binding.dispatch_id)
            || self.used_messages.contains(&intent.client_message_id)
        {
            return Err(SessionError::RequestIdentity);
        }
        let frame = OutboundFrame::turn(
            &intent,
            json!({
            "type":"user","uuid":intent.client_message_id,"session_id":self.native_session,
            "parent_tool_use_id":null,"message":{"role":"user","content":intent.input}}),
        )?;
        self.used_actions.insert(intent.binding.action_id.clone());
        self.used_dispatches
            .insert(intent.binding.dispatch_id.clone());
        self.core_identity = Some(core);
        self.used_messages.insert(intent.client_message_id.clone());
        self.active = Some(intent);
        self.echoed = false;
        Ok(frame)
    }
    pub fn receive(&mut self, bytes: &[u8]) -> Result<Vec<SessionEvent>, SessionError> {
        self.healthy()?;
        let result = self.receive_inner(bytes);
        if result.is_err() {
            self.fence();
        }
        result
    }
    fn receive_inner(&mut self, bytes: &[u8]) -> Result<Vec<SessionEvent>, SessionError> {
        let v = parse(bytes)?;
        let kind = id(&v, "type")?;
        if kind == "control_request" || kind == "control_response" {
            // The core must stop an unsupported request; never synthesize allow.
            self.fence();
            return Ok(vec![SessionEvent::Unsupported {
                event_type: kind,
                request_id: None,
            }]);
        }
        if id(&v, "session_id")? != self.native_session {
            return Err(SessionError::BindingMismatch);
        }
        if let Some(raw_id) = v.get("uuid") {
            let event_id = raw_id
                .as_str()
                .filter(|s| uuid(s))
                .ok_or(SessionError::InvalidInput)?
                .to_owned();
            let digest = hash(&serde_json::to_vec(&v).expect("parsed JSON"));
            if let Some(previous) = self.event_digests.get(&event_id) {
                return if previous == &digest {
                    Ok(Vec::new())
                } else {
                    Err(SessionError::RequestIdentity)
                };
            }
            if self.event_digests.len() >= 8192 {
                return Err(SessionError::LimitExceeded);
            }
            self.event_digests.insert(event_id, digest);
        }
        let a = self.active.as_ref().ok_or(SessionError::InvalidState)?;
        if kind == "system" && v["subtype"] == "init" {
            if self.initialized
                || v["claude_code_version"] != self.profile.runtime_version
                || v["model"] != self.profile.model
                || v["cwd"] != json!(self.profile.cwd)
                || v["permissionMode"] != "dontAsk"
            {
                return Err(SessionError::BindingMismatch);
            }
            self.initialized = true;
            return Ok(vec![SessionEvent::SessionOpened {
                native_session_id: self.native_session.clone(),
                resumed: self.resumed,
            }]);
        }
        if !self.initialized {
            return Err(SessionError::InvalidState);
        }
        if kind == "user" && v["isReplay"] == true {
            let text = match &v["message"]["content"] {
                Value::String(text) => text.clone(),
                Value::Array(blocks) if blocks.len() == 1 && blocks[0]["type"] == "text" => blocks
                    [0]["text"]
                    .as_str()
                    .ok_or(SessionError::InvalidInput)?
                    .to_owned(),
                _ => return Err(SessionError::BindingMismatch),
            };
            if v["uuid"] != a.client_message_id
                || !v["parent_tool_use_id"].is_null()
                || hash(text.as_bytes()) != a.input_digest
                || self.echoed
            {
                return Err(SessionError::BindingMismatch);
            }
            self.echoed = true;
            return Ok(vec![SessionEvent::InputEchoed {
                binding: a.binding.clone(),
                input_digest: a.input_digest.clone(),
            }]);
        }
        let events = ClaudeAdapter.normalize(bytes)?;
        // Unsolicited root user input could trigger another inference path. A tool
        // result is an observed event; an unadmitted peer prompt is not accepted.
        if kind == "user"
            && v["parent_tool_use_id"].is_null()
            && events
                .iter()
                .any(|e| matches!(e.body, EventBody::InputObserved { .. }))
        {
            return Err(SessionError::BindingMismatch);
        }
        let completed = events
            .iter()
            .any(|e| matches!(e.body, EventBody::TurnCompleted { .. }));
        if completed && !v["parent_tool_use_id"].is_null() {
            return Err(SessionError::BindingMismatch);
        }
        let binding = a.binding.clone();
        let output = events
            .into_iter()
            .map(|event| SessionEvent::Observed {
                binding: binding.clone(),
                event,
            })
            .collect();
        if completed {
            self.active = None;
        }
        Ok(output)
    }
}
