//! Fixed new-session setup. Calling this requires independently qualified
//! non-inference thread/start and lifetime coordinator-tool containment. Flags
//! and these protocol observations alone cannot establish either property.
use super::{invalid, InitialFrameParts, MetadataProtocol};
use serde_json::{json, Value};
use std::{collections::BTreeSet, io, path::Path};

/// Native input content only, never a permit or a qualified tool catalogue.
/// The desktop supplies its immutable prepared prompt and native declarations.
pub struct CodexTurnInput {
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub coordinator_tools: Value,
}
impl CodexTurnInput {
    pub fn retained_bytes(&self) -> io::Result<usize> {
        Ok(serde_json::to_vec(&json!([
            self.prompt,
            self.model,
            self.effort,
            self.coordinator_tools
        ]))
        .map_err(invalid)?
        .len())
    }
}
pub(super) struct CodexThread {
    root: String,
    input: CodexTurnInput,
    frame: Option<InitialFrameParts>,
}
impl CodexThread {
    pub(super) fn new(root: &Path, input: CodexTurnInput) -> io::Result<Self> {
        if input.prompt.trim().is_empty()
            || input.prompt.len() > 128 * 1024
            || input.prompt.contains('\0')
            || input.retained_bytes()? > 256 * 1024
            || [&input.model, &input.effort]
                .into_iter()
                .flatten()
                .any(|s| s.is_empty() || s.len() > 256 || s.chars().any(char::is_control))
        {
            return Err(invalid("Original bounded turn input is unavailable"));
        }
        let tools = input
            .coordinator_tools
            .as_array()
            .filter(|v| v.len() <= 64)
            .ok_or_else(|| invalid("Native coordinator tool declarations are unavailable"))?;
        let mut names = BTreeSet::new();
        for tool in tools {
            let name = tool["name"]
                .as_str()
                .filter(|s| {
                    !s.is_empty()
                        && s.len() <= 128
                        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                })
                .ok_or_else(|| invalid("Invalid native coordinator tool declaration"))?;
            if tool["type"] != "function" || !tool["inputSchema"].is_object() || !names.insert(name)
            {
                return Err(invalid("Ambiguous native coordinator tool declaration"));
            }
        }
        Ok(Self {
            root: root
                .to_str()
                .filter(|_| root.is_absolute())
                .ok_or_else(|| invalid("Original working directory is unavailable"))?
                .into(),
            input,
            frame: None,
        })
    }
}
impl MetadataProtocol for CodexThread {
    fn input(&self) -> Option<Value> {
        if self.frame.is_some() {
            return None;
        }
        let mut params = json!({"cwd":self.root,"modelProvider":"openai","approvalPolicy":"on-request","approvalsReviewer":"user","sandbox":"read-only","config":{"sandbox_workspace_write.network_access":false},"dynamicTools":self.input.coordinator_tools});
        if let Some(model) = &self.input.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.input.effort {
            params["config"]["model_reasoning_effort"] = json!(effort);
        }
        Some(json!({"id":3,"method":"thread/start","params":params}))
    }
    fn written(&mut self) -> bool {
        true
    }
    fn response(&mut self, value: Value) -> io::Result<()> {
        if value.as_object().is_none_or(|v| v.len() != 2)
            || value["id"] != 3
            || self.frame.is_some()
        {
            return Err(invalid("Uncorrelated original new-thread reply"));
        }
        let id = value
            .pointer("/result/thread/id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 512 && !s.chars().any(char::is_control))
            .ok_or_else(|| invalid("Original native thread identity is unavailable"))?;
        for (key, requested) in [
            ("model", &self.input.model),
            ("reasoningEffort", &self.input.effort),
        ] {
            if requested
                .as_ref()
                .is_some_and(|s| value["result"][key].as_str() != Some(s))
            {
                return Err(invalid("Original native thread settings changed"));
            }
        }
        let mut params = json!({"threadId":id,"cwd":self.root,"approvalPolicy":"on-request","approvalsReviewer":"user","sandboxPolicy":{"type":"readOnly","networkAccess":false},"input":[{"type":"text","text":self.input.prompt}]});
        if let Some(model) = &self.input.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.input.effort {
            params["effort"] = json!(effort);
        }
        let mut bytes = serde_json::to_vec(&json!({"id":4,"method":"turn/start","params":params}))
            .map_err(invalid)?;
        bytes.push(b'\n');
        if bytes.len() > 1024 * 1024 {
            return Err(invalid("Initial provider frame exceeds its bound"));
        }
        self.frame = Some(InitialFrameParts {
            provider: crate::ProviderKind::Codex,
            bytes,
            native_session: id.into(),
        });
        Ok(())
    }
    fn observation(&self) -> io::Result<Option<super::BootstrapObservation>> {
        Ok(None)
    }
    fn initial_frame(&mut self) -> Option<InitialFrameParts> {
        self.frame.take()
    }
}
