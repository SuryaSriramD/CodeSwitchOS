//! External service setup is separate from provider accounts and project grants.
//! Metadata and recovered receipts never reconstruct a live credential owner.
#[path = "external_connections_github.rs"]
pub mod github;
#[path = "external_connections_grant.rs"]
pub mod grant;
#[path = "external_connections_journal.rs"]
mod journal;
#[path = "external_connections_setup.rs"]
pub mod setup;

#[path = "external_connections_broker.rs"]
pub mod broker;
#[path = "external_connections_broker_journal.rs"]
mod broker_journal;
#[path = "external_connections_history.rs"]
pub mod history;
#[path = "external_connections_mcp_http.rs"]
mod mcp_http;
#[path = "external_connections_mcp_wire.rs"]
mod mcp_wire;
#[path = "external_connections_protocol.rs"]
mod protocol;
#[path = "external_connections_publication.rs"]
pub mod publication;

use crate::{Error, Result};
fn unavailable() -> Error {
    Error::Permission("The original external connection is unavailable. Inspect its original setup; do not submit another attempt.".into())
}
fn persistence(_: impl std::fmt::Display) -> Error {
    Error::Persistence("The original external connection record could not be authenticated.".into())
}

#[path = "external_connections_publication_account.rs"]
mod publication_account;
#[path = "external_connections_publication_profile.rs"]
pub mod publication_profile;
#[path = "external_connections_publication_setup.rs"]
pub mod publication_setup;

#[path = "external_connections_publication_grant.rs"]
pub mod publication_grant;

#[path = "external_connections_publication_checks.rs"]
pub mod publication_checks;

#[path = "external_connections_publication_rest.rs"]
pub mod publication_rest;

#[path = "external_connections_publication_workflow.rs"]
pub mod publication_workflow;

#[path = "external_connections_issue_task.rs"]
pub mod issue_task;

// Qualification-only source. Production broker wiring remains paused for the
// separately reviewed runtime/Store/Stop handoff; these tests make no DNS calls.
#[cfg(test)]
#[path = "external_connections_dns.rs"]
mod dns;
