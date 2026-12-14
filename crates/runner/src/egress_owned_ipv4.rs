//! Native-owned local IPv4 controls. Addresses come only from currently UP
//! interfaces; no interface is created, configured, resolved or contacted remotely.
use serde::{Deserialize, Serialize};
use std::{
    ffi::CStr,
    io,
    net::{Ipv4Addr, SocketAddrV4, TcpListener},
};

const MAX_INTERFACES: usize = 256;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InterfaceAddress {
    pub name: String,
    pub index: u32,
    pub address: Ipv4Addr,
}
impl InterfaceAddress {
    pub(super) fn well_formed(&self) -> bool {
        !self.name.is_empty()
            && self.name.len() < libc::IF_NAMESIZE
            && self
                .name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_.-:".contains(&c))
            && self.index != 0
            && !self.address.is_unspecified()
            && !self.address.is_loopback()
            && !self.address.is_multicast()
            && !self.address.is_broadcast()
    }
    /// A request is not allowed to choose an arbitrary remote address. Recheck
    /// exact assigned address/name/index before either helper epoch's effects.
    pub fn verify_current(&self) -> io::Result<()> {
        if !self.well_formed() || !current_addresses()?.contains(self) {
            return Err(io::Error::other(
                "The original local IPv4 interface is unavailable",
            ));
        }
        Ok(())
    }
}
struct Addresses(*mut libc::ifaddrs);
impl Drop for Addresses {
    fn drop(&mut self) {
        unsafe { libc::freeifaddrs(self.0) };
    }
}
fn current_addresses() -> io::Result<Vec<InterfaceAddress>> {
    let mut head = std::ptr::null_mut();
    if unsafe { libc::getifaddrs(&mut head) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let owned = Addresses(head);
    let mut cursor = owned.0;
    let mut seen = 0;
    let mut result = Vec::new();
    while !cursor.is_null() {
        seen += 1;
        if seen > MAX_INTERFACES {
            return Err(io::Error::other(
                "Local interface enumeration exceeded its bound",
            ));
        }
        // getifaddrs owns a stable, nul-terminated linked list until freeifaddrs.
        let entry = unsafe { &*cursor };
        if entry.ifa_flags & libc::IFF_UP as u32 != 0
            && !entry.ifa_addr.is_null()
            && !entry.ifa_name.is_null()
            && i32::from(unsafe { (*entry.ifa_addr).sa_family }) == libc::AF_INET
        {
            let name = unsafe { CStr::from_ptr(entry.ifa_name) };
            if let Ok(text) = name.to_str() {
                let native = unsafe { &*entry.ifa_addr.cast::<libc::sockaddr_in>() };
                let item = InterfaceAddress {
                    name: text.to_owned(),
                    index: unsafe { libc::if_nametoindex(name.as_ptr()) },
                    address: Ipv4Addr::from(native.sin_addr.s_addr.to_ne_bytes()),
                };
                if item.well_formed() && !result.contains(&item) {
                    result.push(item);
                }
            }
        }
        cursor = entry.ifa_next;
    }
    result.sort_by_key(|value| (value.index, value.address));
    Ok(result)
}

/// One original pair of listeners: exact loopback and a distinct already-owned
/// IPv4 destination at the SAME port. No Clone/Serde, wildcard or external input
/// constructor. Missing local reachability is unavailable, never a denial/pass.
pub struct OwnedIpv4Pair {
    allowed: TcpListener,
    /// `None` for the proxy-only profile: nothing listens on the distinct interface.
    distinct: Option<TcpListener>,
    interface: InterfaceAddress,
    port: u16,
}
impl OwnedIpv4Pair {
    pub fn bind() -> io::Result<Self> {
        let allowed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = allowed.local_addr()?.port();
        for interface in current_addresses()? {
            if let Ok(distinct) = TcpListener::bind((interface.address, port)) {
                let result = Self {
                    allowed,
                    distinct: Some(distinct),
                    interface,
                    port,
                };
                result.verify()?;
                return Ok(result);
            }
        }
        Err(io::Error::other(
            "No distinct assigned IPv4 listener is available at the original port",
        ))
    }
    /// Proxy-only profile: bind only the loopback listener and pick an assigned
    /// distinct interface that is verified to have no listener at that port.
    pub fn bind_unlistened() -> io::Result<Self> {
        let allowed = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        let port = allowed.local_addr()?.port();
        let interface = current_addresses()?.into_iter().next().ok_or_else(|| {
            io::Error::other("No assigned non-loopback IPv4 interface is available")
        })?;
        let result = Self {
            allowed,
            distinct: None,
            interface,
            port,
        };
        result.verify()?;
        Ok(result)
    }
    pub fn verify(&self) -> io::Result<()> {
        self.interface.verify_current()?;
        let distinct_ok = match &self.distinct {
            Some(l) => {
                l.local_addr()? == SocketAddrV4::new(self.interface.address, self.port).into()
            }
            // Fail closed if something else already listens there, since the
            // refusal this profile relies on would then be meaningless.
            None => TcpListener::bind((self.interface.address, self.port)).is_ok(),
        };
        if self.allowed.local_addr()? != SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.port).into()
            || !distinct_ok
        {
            return Err(io::Error::other("The original local listener pair changed"));
        }
        Ok(())
    }
    pub fn allowed_listener(&self) -> &TcpListener {
        &self.allowed
    }
    pub fn port(&self) -> u16 {
        self.port
    }
    pub fn interface(&self) -> &InterfaceAddress {
        &self.interface
    }
    /// Borrowing lets the native owner service the original sockets without
    /// adopting a different socket from a saved address or transcript.
    pub fn listeners(&self) -> [&TcpListener; 2] {
        [
            &self.allowed,
            self.distinct
                .as_ref()
                .expect("unlistened pair has no distinct listener"),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_and_unassigned_destinations_never_become_local_controls() {
        for (name, index, address) in [
            ("", 1, Ipv4Addr::new(192, 0, 2, 1)),
            ("bad/interface", 1, Ipv4Addr::new(192, 0, 2, 1)),
            ("lo0", 0, Ipv4Addr::LOCALHOST),
            ("lo0", 1, Ipv4Addr::LOCALHOST),
            ("lo0", 1, Ipv4Addr::UNSPECIFIED),
            ("lo0", 1, Ipv4Addr::BROADCAST),
            ("csnonexistent", u32::MAX, Ipv4Addr::new(192, 0, 2, 1)),
        ] {
            assert!(InterfaceAddress {
                name: name.into(),
                index,
                address
            }
            .verify_current()
            .is_err());
        }
    }
}
