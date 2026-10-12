//! Closed GitHub DNS child. Only its retained native watchdog may treat a
//! completed reply as observation; it is never a connection or dispatch grant.
use crate::{release_dns::public_address, ExternalDnsEndpoint};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    net::{IpAddr, ToSocketAddrs},
};
use uuid::Uuid;
pub const ARGUMENT: &str = "--external-dns-v1";
pub const MAX_ADDRESSES: usize = 16;
pub const MAX_REPLY_BYTES: usize = 4096;
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub version: u8,
    pub challenge: Uuid,
    pub endpoint: ExternalDnsEndpoint,
    pub addresses: Vec<IpAddr>,
}
pub fn serve(endpoint: &std::ffi::OsStr, challenge: &std::ffi::OsStr) -> u8 {
    let Some(endpoint) = ExternalDnsEndpoint::parse(endpoint) else {
        return 2;
    };
    let Some(challenge) = challenge
        .to_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|v| !v.is_nil())
    else {
        return 2;
    };
    // Blocking libc resolution is confined to the measured original watchdog
    // child. The parent owns the unchanged 3-second process/cleanup deadline.
    let Ok(resolved) = (endpoint.host(), 443).to_socket_addrs() else {
        return 3;
    };
    let mut addresses = BTreeSet::new();
    for (index, address) in resolved.take(MAX_ADDRESSES + 1).enumerate() {
        if index == MAX_ADDRESSES || !public_address(address.ip()) {
            return 3;
        }
        addresses.insert(address.ip());
    }
    if addresses.is_empty() {
        return 3;
    }
    let reply = Reply {
        version: 1,
        challenge,
        endpoint,
        addresses: addresses.into_iter().collect(),
    };
    let Ok(mut bytes) = serde_json::to_vec(&reply) else {
        return 3;
    };
    bytes.push(b'\n');
    if bytes.len() > MAX_REPLY_BYTES {
        return 3;
    }
    use std::io::Write;
    if std::io::stdout().lock().write_all(&bytes).is_err() {
        return 3;
    }
    0
}
#[cfg(test)]
#[path = "external_dns_tests.rs"]
mod tests;
