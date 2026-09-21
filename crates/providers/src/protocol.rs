//! Provider JSON is untrusted input. These are transient, normalized events;
//! callers must apply the core redaction policy before durable persistence.
//! Unknown events retain their names, never an unchecked raw payload.
use crate::ProviderKind;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const MAX_FRAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum RequestId {
    Number(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnStatus {
    Completed,
    Failed,
    Interrupted,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemPhase {
    Started,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum EventBody {
    SessionStarted,
    TurnStarted,
    MessageStarted,
    TextDelta {
        text: String,
    },
    MessageCompleted {
        text: String,
    },
    InputObserved {
        text: String,
    },
    ToolObserved {
        tool: String,
        phase: ItemPhase,
        status: Option<String>,
    },
    ApprovalRequested {
        request_id: RequestId,
        operation: String,
        reason: Option<String>,
    },
    PermissionDenied {
        operation: Option<String>,
    },
    TurnCompleted {
        status: TurnStatus,
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
    },
    RpcResponse {
        request_id: RequestId,
        succeeded: bool,
    },
    Failure {
        code: String,
    },
    Unsupported {
        event_type: String,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedEvent {
    pub provider: ProviderKind,
    pub native_session_id: Option<String>,
    pub native_turn_id: Option<String>,
    pub native_item_id: Option<String>,
    pub native_event_id: Option<String>,
    pub parent_tool_use_id: Option<String>,
    /// Native context coverage is partial until the exact runtime profile is qualified.
    pub coverage: String,
    pub body: EventBody,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("provider frame exceeds the size limit")]
    OversizedFrame,
    #[error("provider frame is not a valid JSON object")]
    InvalidFrame,
    #[error("provider frame has a missing or invalid required field: {0}")]
    MissingField(&'static str),
}

pub trait NativeAdapter {
    fn provider(&self) -> ProviderKind;
    fn normalize(&self, line: &[u8]) -> Result<Vec<NormalizedEvent>, ProtocolError>;
    /// No runtime is admitted by this bootstrap adapter implementation.
    fn native_execution_enabled(&self) -> bool {
        false
    }
}

#[derive(Debug, Default)]
pub struct ClaudeAdapter;
#[derive(Debug, Default)]
pub struct CodexAdapter;

fn parse(line: &[u8]) -> Result<Value, ProtocolError> {
    if line.len() > MAX_FRAME_BYTES {
        return Err(ProtocolError::OversizedFrame);
    }
    let value: Value = serde_json::from_slice(line).map_err(|_| ProtocolError::InvalidFrame)?;
    if !value.is_object() {
        return Err(ProtocolError::InvalidFrame);
    }
    Ok(value)
}

fn string(value: &Value, key: &str) -> Option<String> {
    value.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn required(value: &Value, key: &'static str) -> Result<String, ProtocolError> {
    string(value, key)
        .filter(|s| !s.is_empty())
        .ok_or(ProtocolError::MissingField(key))
}

fn text_field(value: &Value, key: &'static str) -> Result<String, ProtocolError> {
    string(value, key).ok_or(ProtocolError::MissingField(key))
}

fn request_id(value: &Value) -> Result<RequestId, ProtocolError> {
    serde_json::from_value(value.clone()).map_err(|_| ProtocolError::MissingField("id"))
}

fn envelope(provider: ProviderKind, value: &Value) -> NormalizedEvent {
    NormalizedEvent {
        provider,
        native_session_id: string(value, "session_id").or_else(|| string(value, "threadId")),
        native_turn_id: string(value, "turnId"),
        native_item_id: string(value, "itemId"),
        native_event_id: string(value, "uuid"),
        parent_tool_use_id: string(value, "parent_tool_use_id"),
        coverage: "partial".into(),
        body: EventBody::Unsupported {
            event_type: "unknown".into(),
        },
    }
}

impl NativeAdapter for ClaudeAdapter {
    fn provider(&self) -> ProviderKind {
        ProviderKind::Claude
    }

    fn normalize(&self, line: &[u8]) -> Result<Vec<NormalizedEvent>, ProtocolError> {
        let value = parse(line)?;
        let kind = required(&value, "type")?;
        let mut event = envelope(self.provider(), &value);
        event.body = match kind.as_str() {
            "system" if value["subtype"] == "init" => {
                event.native_session_id = Some(required(&value, "session_id")?);
                EventBody::SessionStarted
            }
            "system" if value["subtype"] == "permission_denied" => EventBody::PermissionDenied {
                operation: string(&value, "tool_name"),
            },
            "stream_event" => {
                let delta = &value["event"]["delta"];
                if delta["type"] == "text_delta" {
                    EventBody::TextDelta {
                        text: text_field(delta, "text")?,
                    }
                } else {
                    // Thinking and opaque tool-input deltas are intentionally not treated as text.
                    EventBody::Unsupported {
                        event_type: format!(
                            "stream_event/{}",
                            value["event"]["type"].as_str().unwrap_or("unknown")
                        ),
                    }
                }
            }
            "assistant" | "user" => {
                if kind == "user" {
                    if let Some(text) = value["message"]["content"].as_str() {
                        event.body = EventBody::InputObserved {
                            text: text.to_owned(),
                        };
                        return Ok(vec![event]);
                    }
                }
                let content = value["message"]["content"]
                    .as_array()
                    .ok_or(ProtocolError::MissingField("message.content"))?;
                event.native_item_id = string(&value["message"], "id");
                let mut result = Vec::new();
                for block in content {
                    let mut entry = event.clone();
                    entry.body = match block["type"].as_str() {
                        Some("text") if kind == "assistant" => EventBody::MessageCompleted {
                            text: text_field(block, "text")?,
                        },
                        Some("text") => EventBody::InputObserved {
                            text: text_field(block, "text")?,
                        },
                        Some("tool_use") => {
                            entry.native_item_id = Some(required(block, "id")?);
                            EventBody::ToolObserved {
                                tool: required(block, "name")?,
                                phase: ItemPhase::Started,
                                status: None,
                            }
                        }
                        Some("tool_result") => {
                            entry.native_item_id = Some(required(block, "tool_use_id")?);
                            EventBody::ToolObserved {
                                tool: "toolResult".into(),
                                phase: ItemPhase::Completed,
                                status: Some(
                                    if block["is_error"] == true {
                                        "failed"
                                    } else {
                                        "completed"
                                    }
                                    .into(),
                                ),
                            }
                        }
                        _ => continue,
                    };
                    result.push(entry);
                }
                return Ok(result);
            }
            "result" => EventBody::TurnCompleted {
                status: if value["is_error"]
                    .as_bool()
                    .ok_or(ProtocolError::MissingField("is_error"))?
                {
                    TurnStatus::Failed
                } else if value["subtype"] == "success" {
                    TurnStatus::Completed
                } else {
                    TurnStatus::Unknown
                },
                input_tokens: value["usage"]["input_tokens"].as_u64(),
                output_tokens: value["usage"]["output_tokens"].as_u64(),
            },
            _ => EventBody::Unsupported { event_type: kind },
        };
        Ok(vec![event])
    }
}

impl NativeAdapter for CodexAdapter {
    fn provider(&self) -> ProviderKind {
        ProviderKind::Codex
    }

    fn normalize(&self, line: &[u8]) -> Result<Vec<NormalizedEvent>, ProtocolError> {
        let value = parse(line)?;
        if value.get("method").is_none() && value.get("id").is_some() {
            if value.get("result").is_none() == value.get("error").is_none() {
                return Err(ProtocolError::InvalidFrame);
            }
            let mut event = envelope(self.provider(), &Value::Null);
            event.body = EventBody::RpcResponse {
                request_id: request_id(&value["id"])?,
                succeeded: value.get("error").is_none(),
            };
            return Ok(vec![event]);
        }
        let method = required(&value, "method")?;
        let params = &value["params"];
        let mut event = envelope(self.provider(), params);
        event.body = match method.as_str() {
            "thread/started" => {
                event.native_session_id = Some(required(&params["thread"], "id")?);
                EventBody::SessionStarted
            }
            "turn/started" => {
                event.native_session_id = Some(required(params, "threadId")?);
                event.native_turn_id = Some(required(&params["turn"], "id")?);
                EventBody::TurnStarted
            }
            "item/agentMessage/delta" => {
                event.native_session_id = Some(required(params, "threadId")?);
                event.native_turn_id = Some(required(params, "turnId")?);
                event.native_item_id = Some(required(params, "itemId")?);
                EventBody::TextDelta {
                    text: text_field(params, "delta")?,
                }
            }
            "item/started" | "item/completed" => {
                event.native_session_id = Some(required(params, "threadId")?);
                event.native_turn_id = Some(required(params, "turnId")?);
                let item = &params["item"];
                event.native_item_id = Some(required(item, "id")?);
                let item_kind = required(item, "type")?;
                if item_kind == "agentMessage" && method == "item/started" {
                    EventBody::MessageStarted
                } else if item_kind == "agentMessage" && method == "item/completed" {
                    EventBody::MessageCompleted {
                        text: text_field(item, "text")?,
                    }
                } else if matches!(
                    item_kind.as_str(),
                    "commandExecution"
                        | "fileChange"
                        | "mcpToolCall"
                        | "dynamicToolCall"
                        | "collabAgentToolCall"
                        | "webSearch"
                ) {
                    EventBody::ToolObserved {
                        tool: item_kind,
                        phase: if method == "item/started" {
                            ItemPhase::Started
                        } else {
                            ItemPhase::Completed
                        },
                        status: string(item, "status"),
                    }
                } else {
                    EventBody::Unsupported {
                        event_type: format!("{method}/{item_kind}"),
                    }
                }
            }
            "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval" => {
                event.native_session_id = Some(required(params, "threadId")?);
                event.native_turn_id = Some(required(params, "turnId")?);
                event.native_item_id = Some(required(params, "itemId")?);
                EventBody::ApprovalRequested {
                    request_id: request_id(&value["id"])?,
                    operation: method,
                    reason: string(params, "reason"),
                }
            }
            "turn/completed" => {
                event.native_session_id = Some(required(params, "threadId")?);
                event.native_turn_id = Some(required(&params["turn"], "id")?);
                let status = match required(&params["turn"], "status")?.as_str() {
                    "completed" => TurnStatus::Completed,
                    "failed" => TurnStatus::Failed,
                    "interrupted" => TurnStatus::Interrupted,
                    _ => TurnStatus::Unknown,
                };
                EventBody::TurnCompleted {
                    status,
                    input_tokens: None,
                    output_tokens: None,
                }
            }
            "error" => EventBody::Failure {
                code: "providerError".into(),
            },
            _ => EventBody::Unsupported { event_type: method },
        };
        Ok(vec![event])
    }
}

/// Safe handshake frames only. No thread, turn, auth or history operation is built.
/// Suppress only the pinned connection-scoped startup status; unexpected
/// notifications remain subject to each caller's existing strict handling.
pub fn codex_initialize(request_id: u64, app_version: &str) -> Value {
    serde_json::json!({"id": request_id, "method": "initialize", "params": {
        "clientInfo": {"name": "codeswitchos", "title": "CodeSwitchOS", "version": app_version},
        "capabilities": {"experimentalApi": false,
            "optOutNotificationMethods": ["remoteControl/status/changed"]}
    }})
}

pub fn codex_initialized() -> Value {
    serde_json::json!({"method": "initialized", "params": {}})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_fixture_preserves_child_parent_and_result_is_not_validation() {
        let events: Vec<_> = include_str!("../tests/fixtures/claude-2.1.232.jsonl")
            .lines()
            .flat_map(|line| ClaudeAdapter.normalize(line.as_bytes()).unwrap())
            .collect();
        assert!(matches!(events[0].body, EventBody::SessionStarted));
        assert!(events
            .iter()
            .any(|e| e.parent_tool_use_id.as_deref() == Some("agent-1")));
        assert!(matches!(
            events.last().unwrap().body,
            EventBody::TurnCompleted {
                status: TurnStatus::Completed,
                ..
            }
        ));
        assert!(events.iter().all(|e| e.coverage == "partial"));
    }

    #[test]
    fn codex_fixture_preserves_approval_identity_and_interruption() {
        let events: Vec<_> = include_str!("../tests/fixtures/codex-0.153.4.jsonl")
            .lines()
            .flat_map(|line| CodexAdapter.normalize(line.as_bytes()).unwrap())
            .collect();
        let approval = events
            .iter()
            .find(|e| matches!(e.body, EventBody::ApprovalRequested { .. }))
            .unwrap();
        assert_eq!(approval.native_item_id.as_deref(), Some("command-1"));
        assert!(matches!(
            &approval.body,
            EventBody::ApprovalRequested {
                request_id: RequestId::Number(41),
                ..
            }
        ));
        assert!(matches!(
            events.last().unwrap().body,
            EventBody::TurnCompleted {
                status: TurnStatus::Interrupted,
                ..
            }
        ));
    }

    #[test]
    fn malformed_and_oversized_input_never_becomes_an_event() {
        for adapter in [
            &ClaudeAdapter as &dyn NativeAdapter,
            &CodexAdapter as &dyn NativeAdapter,
        ] {
            for value in [b"not json".as_slice(), b"[]", b"{}"] {
                assert!(adapter.normalize(value).is_err());
            }
            assert_eq!(
                adapter.normalize(&vec![b' '; MAX_FRAME_BYTES + 1]),
                Err(ProtocolError::OversizedFrame)
            );
            assert!(!adapter.native_execution_enabled());
        }
        assert!(CodexAdapter
            .normalize(br#"{"method":"item/agentMessage/delta","params":{"delta":"text"}}"#)
            .is_err());
        assert!(CodexAdapter
            .normalize(br#"{"id":1,"error":{},"result":{}}"#)
            .is_err());
    }

    #[test]
    fn unknown_messages_and_responses_do_not_retain_credentials() {
        let unknown = CodexAdapter
            .normalize(br#"{"method":"future/event","params":{"token":"secret"}}"#)
            .unwrap();
        assert!(!serde_json::to_string(&unknown).unwrap().contains("secret"));
        let response = CodexAdapter
            .normalize(br#"{"id":1,"result":{"accessToken":"secret"}}"#)
            .unwrap();
        assert!(!serde_json::to_string(&response).unwrap().contains("secret"));
        let thinking = ClaudeAdapter.normalize(br#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"hidden"}]}}"#).unwrap();
        assert!(thinking.is_empty());
    }

    #[test]
    fn unknown_completion_status_is_not_success_and_handshake_has_no_inference() {
        let events = CodexAdapter.normalize(br#"{"method":"turn/completed","params":{"threadId":"thread-1","turn":{"id":"turn-1","status":"future"}}}"#).unwrap();
        assert!(matches!(
            events[0].body,
            EventBody::TurnCompleted {
                status: TurnStatus::Unknown,
                ..
            }
        ));
        assert_eq!(codex_initialize(0, "0.1.0")["method"], "initialize");
        assert_eq!(codex_initialized()["method"], "initialized");
    }

    #[test]
    fn child_input_empty_text_and_malformed_result_have_distinct_meanings() {
        let input = ClaudeAdapter.normalize(br#"{"type":"user","parent_tool_use_id":"agent-1","message":{"content":"Review the contract"}}"#).unwrap();
        assert!(
            matches!(&input[0].body, EventBody::InputObserved { text } if text == "Review the contract")
        );
        assert_eq!(input[0].parent_tool_use_id.as_deref(), Some("agent-1"));
        let empty = CodexAdapter.normalize(br#"{"method":"item/agentMessage/delta","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","delta":""}}"#).unwrap();
        assert!(matches!(&empty[0].body, EventBody::TextDelta { text } if text.is_empty()));
        assert_eq!(
            ClaudeAdapter.normalize(br#"{"type":"result","subtype":"success","is_error":"false"}"#),
            Err(ProtocolError::MissingField("is_error"))
        );
    }
    #[test]
    fn genuine_agent_message_start_is_typed_and_spoofed_method_remains_unsupported() {
        let actual = CodexAdapter.normalize(br#"{"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"id":"item","type":"agentMessage"}}}"#).unwrap();
        assert!(matches!(actual[0].body, EventBody::MessageStarted));
        assert_eq!(actual[0].native_session_id.as_deref(), Some("thread"));
        assert_eq!(actual[0].native_turn_id.as_deref(), Some("turn"));
        assert_eq!(actual[0].native_item_id.as_deref(), Some("item"));
        let spoof = CodexAdapter.normalize(br#"{"method":"item/started/agentMessage","params":{"threadId":"thread","turnId":"turn","itemId":"item"}}"#).unwrap();
        assert!(
            matches!(&spoof[0].body, EventBody::Unsupported { event_type } if event_type == "item/started/agentMessage")
        );
        for missing in ["threadId", "turnId"] {
            let mut frame = serde_json::json!({"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"id":"item","type":"agentMessage"}}});
            frame["params"].as_object_mut().unwrap().remove(missing);
            assert!(CodexAdapter
                .normalize(&serde_json::to_vec(&frame).unwrap())
                .is_err());
        }
        assert!(CodexAdapter.normalize(br#"{"method":"item/started","params":{"threadId":"thread","turnId":"turn","item":{"type":"agentMessage"}}}"#).is_err());
    }
}
