//! Provider protocol and lifecycle primitives. Discovery never authenticates or infers.
//!
//! Native model execution is deliberately unavailable until the versioned security,
//! authentication, spending, and topology qualification gates have passed.
pub mod admission;
pub mod connection;
pub mod discovery;
pub mod framing;
pub mod history;
pub mod ordinary_isolation_host;
#[cfg(unix)]
pub mod ordinary_runtime_owner;
pub mod ordinary_startup;
pub mod protocol;
pub mod qualification;
#[cfg(unix)]
pub mod runner;
pub mod session;

pub use admission::*;
pub use connection::*;
pub use discovery::*;
pub use framing::*;
pub use protocol::*;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProviderKind {
    Claude,
    Codex,
}

impl ProviderKind {
    pub fn executable_name(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EvidenceStatus {
    Unavailable,
    Documented,
    LocallyObserved,
    FixtureTested,
    Qualified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityEvidence {
    pub capability: String,
    pub status: EvidenceStatus,
    pub detail: String,
}

/// All six required topologies must be qualified separately, not inferred from pairs.
pub fn required_topologies() -> Vec<(ProviderKind, [ProviderKind; 2])> {
    use ProviderKind::*;
    [Claude, Codex]
        .into_iter()
        .flat_map(|supervisor| {
            [[Claude, Codex], [Claude, Claude], [Codex, Codex]]
                .into_iter()
                .map(move |workers| (supervisor, workers))
        })
        .collect()
}
