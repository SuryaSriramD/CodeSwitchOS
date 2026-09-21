//! Pinned to the 0.153.4 experimental App Server schemas: ThreadStartParams,
//! ThreadResumeParams, TurnStartParams and ActivePermissionProfile. Profile
//! identifiers and parent echoes never describe the resolved access boundary.
use super::{SessionError, Value};
use serde::Serialize;

/// Expected native profile provenance, not resolved permissions or authority.
/// Only named profiles are selected; the two restricted built-ins are also
/// accepted as expected parents. Unrestricted built-ins are not supported.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexPermissionProfileRef {
    id: String,
    extends: Option<String>,
}

impl CodexPermissionProfileRef {
    pub fn new(id: String, extends: Option<String>) -> Result<Self, SessionError> {
        if !profile_name(&id)
            || extends.as_ref().is_some_and(|parent| {
                parent == &id
                    || !(profile_name(parent)
                        || matches!(parent.as_str(), ":read-only" | ":workspace"))
            })
        {
            return Err(SessionError::UnsupportedProfile);
        }
        Ok(Self { id, extends })
    }
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn extends(&self) -> Option<&str> {
        self.extends.as_deref()
    }
    pub(super) fn matches_observation(&self, value: &Value) -> bool {
        value.is_object()
            && value.get("id").and_then(Value::as_str) == Some(self.id.as_str())
            && match (self.extends(), value.get("extends")) {
                (None, None | Some(Value::Null)) => true,
                (Some(expected), Some(Value::String(observed))) => expected == observed,
                _ => false,
            }
    }
}

fn profile_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
}

/// Protocol variant tied to the generated Codex 0.153.4 experimental schemas.
/// Distinct startup/turn references avoid implicitly treating a writable turn
/// profile as a qualified startup scope. No configuration contents are loaded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexNamedPermissionsV01534 {
    protocol: &'static str,
    open_profile: CodexPermissionProfileRef,
    turn_profile: CodexPermissionProfileRef,
}

impl CodexNamedPermissionsV01534 {
    pub(super) fn new(
        open_profile: CodexPermissionProfileRef,
        turn_profile: CodexPermissionProfileRef,
    ) -> Self {
        Self {
            protocol: "codex-app-server-0.153.4-named-permissions-v1",
            open_profile,
            turn_profile,
        }
    }
    pub fn open_profile(&self) -> &CodexPermissionProfileRef {
        &self.open_profile
    }
    pub fn turn_profile(&self) -> &CodexPermissionProfileRef {
        &self.turn_profile
    }
}
