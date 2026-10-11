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

use crate::{Error, Result};
fn unavailable() -> Error {
    Error::Permission("The original external connection is unavailable. Inspect its original setup; do not submit another attempt.".into())
}
fn persistence(_: impl std::fmt::Display) -> Error {
    Error::Persistence("The original external connection record could not be authenticated.".into())
}
