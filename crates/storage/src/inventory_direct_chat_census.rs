//! Exact absence inside the existing keyed native capsule. This is only the
//! optional registration slot, never absence of a writer or execution authority.
use super::*;

impl DirectChatWriterEvidence {
    /// A native human/file or capture-only writer may have no chat association.
    /// Any retained original command, inventory or commit makes absence false.
    /// The complete capsule's association events must be checked separately:
    /// event-only survivors cannot be excluded by this command-slot observation.
    /// The existing capsule MAC already binds these exact private state bytes;
    /// this accessor does not change the capture format or authenticate history.
    pub fn registration_command_absent(&self) -> bool {
        let Some(run) = self
            .key
            .strip_prefix(PREFIX)
            .and_then(|s| Uuid::parse_str(s).ok())
            .filter(|id| !id.is_nil() && self.key == format!("{PREFIX}{id}"))
        else {
            return false;
        };
        matches!(self.registration, NativeCommandEvidence::Unproven)
            && self.registration_state
                == serde_json::json!([
                    format!("project-run-registration:v1:{run}"),
                    null,
                    null,
                    null
                ])
    }
}

#[cfg(test)]
#[path = "inventory_direct_chat_census_tests.rs"]
mod tests;
