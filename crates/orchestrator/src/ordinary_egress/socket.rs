//! Nonblocking exact-address TCP, with no hostname lookup or connect retry.
use super::*;
use std::os::fd::{AsRawFd, FromRawFd};

pub(super) fn connect(peer: SocketAddr) -> Result<TcpStream> {
    if peer.port() != protocol::PORT || !protocol::public_address(peer.ip()) {
        return Err(denied("Pinned peer is not an approved public TLS address"));
    }
    connect_address(peer)
}
fn connect_address(peer: SocketAddr) -> Result<TcpStream> {
    let family = if peer.is_ipv4() {
        libc::AF_INET
    } else {
        libc::AF_INET6
    };
    let fd = unsafe { libc::socket(family, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return Err(denied("Native egress socket creation failed"));
    }
    // Transfer ownership immediately, including every setup failure path.
    let stream = unsafe { TcpStream::from_raw_fd(fd) };
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
        return Err(denied(
            "Native egress socket inheritance could not be fenced",
        ));
    }
    stream.set_nonblocking(true).map_err(persistence)?;
    let result = match peer {
        SocketAddr::V4(peer) => {
            let address = libc::sockaddr_in {
                #[cfg(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "freebsd",
                    target_os = "openbsd",
                    target_os = "netbsd",
                    target_os = "dragonfly"
                ))]
                sin_len: std::mem::size_of::<libc::sockaddr_in>() as u8,
                sin_family: libc::AF_INET as _,
                sin_port: peer.port().to_be(),
                sin_addr: libc::in_addr {
                    s_addr: u32::from_ne_bytes(peer.ip().octets()),
                },
                sin_zero: [0; 8],
            };
            unsafe {
                libc::connect(
                    fd,
                    std::ptr::from_ref(&address).cast(),
                    std::mem::size_of_val(&address) as _,
                )
            }
        }
        SocketAddr::V6(peer) => {
            if peer.scope_id() != 0 || peer.flowinfo() != 0 {
                return Err(denied("Scoped IPv6 egress is unavailable"));
            }
            let address = libc::sockaddr_in6 {
                #[cfg(any(
                    target_os = "macos",
                    target_os = "ios",
                    target_os = "freebsd",
                    target_os = "openbsd",
                    target_os = "netbsd",
                    target_os = "dragonfly"
                ))]
                sin6_len: std::mem::size_of::<libc::sockaddr_in6>() as u8,
                sin6_family: libc::AF_INET6 as _,
                sin6_port: peer.port().to_be(),
                sin6_flowinfo: 0,
                sin6_addr: libc::in6_addr {
                    s6_addr: peer.ip().octets(),
                },
                sin6_scope_id: 0,
            };
            unsafe {
                libc::connect(
                    fd,
                    std::ptr::from_ref(&address).cast(),
                    std::mem::size_of_val(&address) as _,
                )
            }
        }
    };
    if result != 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EINPROGRESS)
            && error.kind() != std::io::ErrorKind::WouldBlock
        {
            return Err(denied("Pinned egress connection failed"));
        }
    }
    Ok(stream)
}
pub(super) fn connected(stream: &TcpStream, peer: SocketAddr) -> Result<bool> {
    let mut event = libc::pollfd {
        fd: stream.as_raw_fd(),
        events: libc::POLLOUT,
        revents: 0,
    };
    let result = unsafe { libc::poll(&mut event, 1, 0) };
    if result < 0 {
        return Err(denied("Egress connect observation failed"));
    }
    if result == 0 {
        return Ok(false);
    }
    if event.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
        || stream.take_error().map_err(persistence)?.is_some()
    {
        return Err(denied("Pinned egress connection failed"));
    }
    if event.revents & libc::POLLOUT == 0 {
        return Ok(false);
    }
    verify_peer(stream, peer)?;
    Ok(true)
}
pub(super) fn verify_peer(stream: &TcpStream, peer: SocketAddr) -> Result<()> {
    if peer.port() != protocol::PORT || !protocol::public_address(peer.ip()) {
        return Err(denied(
            "Connected peer is outside the fixed public TLS boundary",
        ));
    }
    exact_peer(stream, peer)
}
fn exact_peer(stream: &TcpStream, peer: SocketAddr) -> Result<()> {
    if stream.peer_addr().map_err(persistence)? != peer {
        return Err(denied(
            "Actual egress peer differs from the pinned DNS address",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actual_peer_check_does_not_accept_an_expected_label() {
        // Private test-only connect_address bypasses the production public-IP
        // entry point. No external DNS or provider address is contacted.
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let stream = connect_address(address).unwrap();
        let (_server, _) = listener.accept().unwrap();
        assert!(exact_peer(&stream, address).is_ok());
        let different = SocketAddr::new(
            address.ip(),
            if address.port() == 65535 {
                65534
            } else {
                address.port() + 1
            },
        );
        assert!(exact_peer(&stream, different).is_err());
        assert!(verify_peer(&stream, address).is_err());
        assert!(connect(address).is_err());
    }
}
