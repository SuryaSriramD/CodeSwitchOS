//! Pinned Codex input observations. These values grant no answer, approval or
//! restored request ownership; the optional reply path retains a live session.
use super::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(super) const MAX_REQUEST_BYTES: usize = 32 * 1024;
pub(super) const MAX_REQUESTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputQuestionOption {
    pub label: String,
    pub description: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InputQuestion {
    pub id: String,
    pub header: String,
    pub question: String,
    #[serde(default)]
    pub is_other: bool,
    #[serde(default)]
    pub is_secret: bool,
    pub options: Option<Vec<InputQuestionOption>>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInputRequest {
    binding: TurnBinding,
    request_id: RequestId,
    native_session_id: String,
    native_turn_id: String,
    item_id: String,
    request_digest: String,
    is_blocking: bool,
    auto_resolution_ms: Option<u64>,
    questions: Vec<InputQuestion>,
}
impl SessionInputRequest {
    pub fn binding(&self) -> &TurnBinding {
        &self.binding
    }
    pub fn request_id(&self) -> &RequestId {
        &self.request_id
    }
    pub fn native_session_id(&self) -> &str {
        &self.native_session_id
    }
    pub fn native_turn_id(&self) -> &str {
        &self.native_turn_id
    }
    pub fn item_id(&self) -> &str {
        &self.item_id
    }
    pub fn request_digest(&self) -> &str {
        &self.request_digest
    }
    pub fn is_blocking(&self) -> bool {
        self.is_blocking
    }
    pub fn auto_resolution_ms(&self) -> Option<u64> {
        self.auto_resolution_ms
    }
    pub fn questions(&self) -> &[InputQuestion] {
        &self.questions
    }

    pub(super) fn observed(
        value: &Value,
        binding: TurnBinding,
        request_id: RequestId,
    ) -> Result<Self, SessionError> {
        let fail = || SessionError::InvalidInput;
        let envelope = value.as_object().ok_or_else(fail)?;
        if envelope
            .keys()
            .any(|k| !matches!(k.as_str(), "id" | "method" | "params" | "jsonrpc"))
            || envelope.get("jsonrpc").is_some_and(|v| v != "2.0")
        {
            return Err(fail());
        }
        let p = value["params"].as_object().ok_or_else(fail)?;
        if p.keys().any(|k| {
            !matches!(
                k.as_str(),
                "threadId" | "turnId" | "itemId" | "questions" | "isBlocking" | "autoResolutionMs"
            )
        }) {
            return Err(fail());
        }
        let text = |k: &str| -> Result<String, SessionError> {
            let s = p.get(k).and_then(Value::as_str).ok_or_else(fail)?;
            if !identifier(s) {
                return Err(fail());
            }
            Ok(s.into())
        };
        let raw = p
            .get("questions")
            .and_then(Value::as_array)
            .ok_or_else(fail)?;
        if raw.is_empty() || raw.len() > 3 {
            return Err(SessionError::LimitExceeded);
        }
        // The aggregate frame was bounded before this clone/deserialization.
        let questions: Vec<InputQuestion> =
            serde_json::from_value(Value::Array(raw.clone())).map_err(|_| fail())?;
        validate_questions(&questions)?;
        let is_blocking = match p.get("isBlocking") {
            None => true,
            Some(Value::Bool(v)) => *v,
            _ => return Err(fail()),
        };
        let auto_resolution_ms = match p.get("autoResolutionMs") {
            None | Some(Value::Null) => None,
            Some(v) => Some(v.as_u64().ok_or_else(fail)?),
        };
        Ok(Self {
            binding,
            request_id,
            native_session_id: text("threadId")?,
            native_turn_id: text("turnId")?,
            item_id: text("itemId")?,
            request_digest: hash(
                &serde_json::to_vec(&("codex-input-request-v1", value)).map_err(|_| fail())?,
            ),
            is_blocking,
            auto_resolution_ms,
            questions,
        })
    }
}
/// Inert safe-data validation, also usable after redaction by the trusted core.
pub fn validate_input_questions(questions: &[InputQuestion]) -> Result<(), SessionError> {
    validate_questions(questions)
}
fn validate_questions(questions: &[InputQuestion]) -> Result<(), SessionError> {
    let text = |s: &str, max: usize| !s.is_empty() && s.len() <= max && !s.contains('\0');
    let mut ids = BTreeSet::new();
    if questions.is_empty() || questions.len() > 3 {
        return Err(SessionError::LimitExceeded);
    }
    for q in questions {
        if !identifier(&q.id)
            || !ids.insert(&q.id)
            || !text(&q.header, 256)
            || !text(&q.question, 2048)
        {
            return Err(SessionError::InvalidInput);
        }
        if let Some(options) = &q.options {
            if options.is_empty() || options.len() > 8 {
                return Err(SessionError::LimitExceeded);
            }
            if options
                .iter()
                .any(|o| !text(&o.label, 256) || !text(&o.description, 1024))
            {
                return Err(SessionError::InvalidInput);
            }
        }
    }
    Ok(())
}
