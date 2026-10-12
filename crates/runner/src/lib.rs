//! Private, one-action native-process watchdog. This crate grants no execution
//! authority and does not qualify provider execution, billing or containment.
//! The trusted coordinator must durably admit an action before using its helper.
pub mod build_compatibility;
#[cfg(unix)]
mod client;
#[cfg(unix)]
mod directory;
pub mod protocol;
#[cfg(unix)]
pub mod qualification_canary;
#[cfg(unix)]
pub mod release_dns;
#[cfg(unix)]
pub mod startup_canary;
#[cfg(unix)]
mod watchdog;

#[cfg(unix)]
pub use client::{ClientError, ClientPoll, RunnerClient, MAX_CLIENT_POLL};
pub use protocol::*;
#[cfg(unix)]
pub use watchdog::serve_stdio;
#[cfg(unix)]
pub mod egress_canary;
#[cfg(unix)]
pub mod ordinary_dns;

#[cfg(unix)]
pub mod egress_canary_v2;
#[cfg(unix)]
pub mod egress_owned_ipv4;

#[cfg(unix)]
pub mod external_dns;
