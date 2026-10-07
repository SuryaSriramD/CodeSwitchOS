//! Fixed public release hosts only. Blocking system DNS runs in this retained
//! watchdog child, never in an unowned native resolver thread.
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    net::{IpAddr, ToSocketAddrs},
};
use uuid::Uuid;

pub const ARGUMENT: &str = "--release-dns-v1";
pub const MAX_ADDRESSES: usize = 16;
pub const MAX_REPLY_BYTES: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Host {
    Api,
    Assets,
    Objects,
}
impl Host {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Api => "api.github.com",
            Self::Assets => "release-assets.githubusercontent.com",
            Self::Objects => "objects.githubusercontent.com",
        }
    }
    pub const fn argument(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Assets => "assets",
            Self::Objects => "objects",
        }
    }
    pub fn parse(value: &std::ffi::OsStr) -> Option<Self> {
        match value.to_str()? {
            "api" => Some(Self::Api),
            "assets" => Some(Self::Assets),
            "objects" => Some(Self::Objects),
            _ => None,
        }
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub version: u8,
    pub challenge: Uuid,
    pub host: Host,
    pub addresses: Vec<IpAddr>,
}
pub fn serve(host: &std::ffi::OsStr, challenge: &std::ffi::OsStr) -> u8 {
    let Some(host) = Host::parse(host) else {
        return 2;
    };
    let Some(challenge) = challenge
        .to_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
    else {
        return 2;
    };
    let Ok(resolved) = (host.name(), 443).to_socket_addrs() else {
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
        host,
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
/// Conservative global-unicast subset, excluding private, local, mapped,
/// transition and documentation destinations before the HTTP client sees them.
pub fn public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(a, 0 | 10 | 127 | 224..=255)
                && !(a == 100 && (64..=127).contains(&b))
                && !(a == 169 && b == 254)
                && !(a == 172 && (16..=31).contains(&b))
                && !(a == 192 && (b == 0 || b == 168 || (b == 88 && c == 99)))
                && !(a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
                && !(a == 203 && b == 0 && c == 113)
        }
        IpAddr::V6(ip) => {
            let s = ip.segments();
            (s[0] & 0xe000) == 0x2000
                && !(s[0] == 0x2001 && (s[1] < 0x0200 || s[1] == 0x0db8))
                && s[0] != 0x2002
                && !(s[0] == 0x3fff && s[1] < 0x1000)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn release_dns_accepts_only_fixed_host_labels_without_resolving() {
        for host in [Host::Api, Host::Assets, Host::Objects] {
            assert_eq!(
                Host::parse(std::ffi::OsStr::new(host.argument())),
                Some(host)
            );
        }
        for name in [
            "api.github.com",
            "localhost",
            "API",
            "api:443",
            "objects.evil.invalid",
        ] {
            assert!(Host::parse(std::ffi::OsStr::new(name)).is_none());
        }
    }
    #[test]
    fn release_dns_refuses_nonpublic_and_translated_addresses() {
        for value in [
            "127.0.0.1",
            "10.1.2.3",
            "100.64.0.1",
            "169.254.1.1",
            "192.168.1.1",
            "203.0.113.1",
            "::1",
            "::ffff:127.0.0.1",
            "64:ff9b::7f00:1",
            "2002:7f00:1::",
            "2001:db8::1",
            "3fff::1",
        ] {
            assert!(!public_address(value.parse().unwrap()), "{value}");
        }
        for value in ["1.1.1.1", "8.8.8.8", "2606:4700::1111"] {
            assert!(public_address(value.parse().unwrap()));
        }
    }
}
