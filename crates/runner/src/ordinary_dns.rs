//! Fixed host-only DNS child. The coordinator owns a bounded deadline and must
//! kill/reap this child on revocation. A reply is data, never egress authority.
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, ToSocketAddrs};
use uuid::Uuid;

pub const ARGUMENT: &str = "--ordinary-dns-v1";
pub const HOST: &str = "chatgpt.com";
pub const MAX_ADDRESSES: usize = 16;
pub const MAX_REPLY_BYTES: usize = 4096;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub version: u8,
    pub challenge: Uuid,
    pub host: String,
    pub addresses: Vec<IpAddr>,
}

/// No configurable hostname, resolver, URL, port, executable or environment.
/// Blocking libc lookup is isolated in this owned process, not a native thread
/// that could survive the coordinator's cancellation deadline.
pub fn serve(challenge: &std::ffi::OsStr) -> u8 {
    let Some(challenge) = challenge.to_str().and_then(|s| Uuid::parse_str(s).ok()) else {
        return 2;
    };
    if challenge.is_nil() {
        return 2;
    }
    let Ok(resolved) = (HOST, 443).to_socket_addrs() else {
        return 3;
    };
    let mut addresses = std::collections::BTreeSet::new();
    for (index, address) in resolved.take(MAX_ADDRESSES + 1).enumerate() {
        if index == MAX_ADDRESSES {
            return 3;
        }
        addresses.insert(address.ip());
    }
    if addresses.is_empty() || addresses.len() > MAX_ADDRESSES {
        return 3;
    }
    let reply = Reply {
        version: 1,
        challenge,
        host: HOST.into(),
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
