//! Shared strict status-message classifier. Raw values remain private to observers.
use super::ConnectionError;
use crate::RequestId;
use serde_json::Value;
pub(super) enum StatusMessage {
    Response(Value),
    ServerRequest(RequestId),
    AccountUpdated(Option<String>),
    Notification,
}
pub(super) fn classify_message(
    message: Value,
    expected: Option<u64>,
    already_responded: bool,
    can_reply: bool,
) -> Result<StatusMessage, ConnectionError> {
    if !message.is_object() {
        return Err(ConnectionError::InvalidResponse);
    }
    if let Some(version) = message.get("jsonrpc") {
        if version != "2.0" {
            return Err(ConnectionError::InvalidResponse);
        }
    }
    if let Some(method) = message.get("method") {
        let method = method
            .as_str()
            .filter(|value| !value.is_empty() && value.len() <= 256)
            .ok_or(ConnectionError::InvalidResponse)?;
        if message.get("result").is_some() || message.get("error").is_some() {
            return Err(ConnectionError::InvalidResponse);
        }
        if let Some(id) = message.get("id") {
            // Refuse all requests, including token refresh, approvals,
            // tool invocation and user elicitation. No provider text
            // can cause this observer to perform an action.
            let id: RequestId =
                serde_json::from_value(id.clone()).map_err(|_| ConnectionError::InvalidResponse)?;
            if matches!(&id, RequestId::Text(id) if id.is_empty() || id.len() > 128) || !can_reply {
                return Err(ConnectionError::RequestRejected);
            }
            return Ok(StatusMessage::ServerRequest(id));
        } else if method == "account/updated" {
            let mode = message
                .get("params")
                .and_then(|params| params.get("authMode"))
                .ok_or(ConnectionError::InvalidResponse)?;
            if !mode.is_null() && !mode.is_string() {
                return Err(ConnectionError::InvalidResponse);
            }
            return Ok(StatusMessage::AccountUpdated(
                mode.as_str().map(str::to_owned),
            ));
        }
        return Ok(StatusMessage::Notification); // Not account identity evidence.
    }
    if expected.is_none()
        || message.get("id").and_then(Value::as_u64) != expected
        || already_responded
    {
        return Err(ConnectionError::ResponseMismatch);
    }
    if message.get("result").is_some() == message.get("error").is_some() {
        return Err(ConnectionError::InvalidResponse);
    }
    if message.get("error").is_some() {
        return Err(ConnectionError::RequestRejected);
    }
    Ok(StatusMessage::Response(message["result"].clone()))
}
