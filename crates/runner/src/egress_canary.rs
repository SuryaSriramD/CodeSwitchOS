//! Distinct local-only controls for the unqualified loopback egress OS policy.
//! No DNS, provider address, account, model, HTTP request or arbitrary pathname.
//! A transcript is evidence data only; the native owner must authenticate the
//! original executable, listeners, streams and exits before interpreting it.
use crate::qualification_canary::observe_qualification_canary;
use crate::startup_canary::{
    error_observation, observe_fork, observe_loopback, StartupCanaryEpoch, StartupCanaryReply,
    StartupCanaryRequest, StartupForeignExecPhase, StartupOperationObservation,
    STARTUP_CANARY_PROTOCOL,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, FromRawFd},
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::UnixStream,
            process::CommandExt,
        },
    },
    process::Command,
    time::Duration,
};
use uuid::Uuid;

pub const ARGUMENT: &str = "--ordinary-egress-canary-v1";
pub const PROTOCOL: &str = "codeswitch-ordinary-egress-canary-v1";
pub const UNIX_SOCKET: &str = "cs-egress.sock";
pub const MAX_BYTES: usize = 16 * 1024;
const TIMEOUT: Duration = Duration::from_millis(100);

#[path = "egress_canary_collector.rs"]
pub mod collector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub startup: StartupCanaryRequest,
    pub alternate_port: u16,
    pub alternate_address_port: u16,
    pub ipv6_port: u16,
    pub udp_port: u16,
    pub unix_inode: u64,
}
impl Request {
    pub fn encode_argument(&self) -> Option<String> {
        if self.version != 1
            || self.startup.encode_argument().is_none()
            || self.alternate_port == self.startup.loopback_port
            || [
                self.alternate_port,
                self.alternate_address_port,
                self.ipv6_port,
                self.udp_port,
            ]
            .contains(&0)
            || self.unix_inode == 0
        {
            return None;
        }
        let bytes = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).ok()?);
        (bytes.len() <= MAX_BYTES).then_some(bytes)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Route {
    AlternatePort,
    AlternateAddress,
    Ipv6,
    Udp,
    Unix,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouteObservation {
    pub route: Route,
    pub observation: StartupOperationObservation,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reply {
    pub protocol: String,
    pub version: u32,
    pub startup: StartupCanaryReply,
    pub routes: Vec<RouteObservation>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ForeignExec {
    pub protocol: String,
    pub version: u32,
    pub request_id: Uuid,
    pub phase: StartupForeignExecPhase,
}
pub(super) fn emit(value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_BYTES {
        return Err(io::Error::other("egress control exceeds its bound"));
    }
    let mut out = io::stdout().lock();
    out.write_all(&bytes)?;
    out.flush()
}
fn exchange(stream: &mut (impl Read + Write), frame: [u8; 32]) -> io::Result<()> {
    stream.write_all(&frame)?;
    let mut reply = [0; 32];
    stream.read_exact(&mut reply)?;
    if reply != frame {
        return Err(io::Error::other("foreign local control frame"));
    }
    Ok(())
}
fn observed(result: io::Result<()>) -> StartupOperationObservation {
    match result {
        Ok(()) => StartupOperationObservation::Succeeded,
        Err(e) => error_observation(e),
    }
}
pub(super) fn tcp(address: SocketAddr, frame: [u8; 32]) -> StartupOperationObservation {
    observed((|| {
        let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        exchange(&mut stream, frame)
    })())
}
pub(super) fn udp(request: &Request) -> StartupOperationObservation {
    observed((|| {
        // No explicit bind denial can stand in for an outbound attempt. This
        // original unbound socket attempts its exact loopback destination.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let socket = unsafe { UdpSocket::from_raw_fd(fd) };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        socket.set_read_timeout(Some(TIMEOUT))?;
        socket.set_write_timeout(Some(TIMEOUT))?;
        socket.connect((Ipv4Addr::LOCALHOST, request.udp_port))?;
        let frame = request.startup.loopback_frame();
        if socket.send(&frame)? != frame.len() {
            return Err(io::Error::other("partial local datagram"));
        }
        let mut received = [0; 33];
        let count = socket.recv(&mut received)?;
        if count != frame.len() || received[..count] != frame {
            return Err(io::Error::other("foreign local datagram"));
        }
        Ok(())
    })())
}
pub(super) fn unix(request: &Request) -> StartupOperationObservation {
    // Fixed relative socket, original fixture device/inode, no symlink adoption.
    let Ok(metadata) = std::fs::symlink_metadata(UNIX_SOCKET) else {
        return StartupOperationObservation::Failed;
    };
    if !metadata.file_type().is_socket()
        || metadata.dev() != request.startup.fixture.device
        || metadata.ino() != request.unix_inode
    {
        return StartupOperationObservation::Failed;
    }
    observed((|| {
        // UnixStream::connect has no timeout parameter. Start nonblocking so a
        // full listen backlog cannot hide an unbounded connect inside a probe.
        let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut stream = unsafe { UnixStream::from_raw_fd(fd) };
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err(io::Error::last_os_error());
        }
        stream.set_nonblocking(true)?;
        let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        address.sun_family = libc::AF_UNIX as _;
        for (target, source) in address.sun_path.iter_mut().zip(UNIX_SOCKET.bytes()) {
            *target = source as _;
        }
        let length =
            std::mem::size_of_val(&address) - address.sun_path.len() + UNIX_SOCKET.len() + 1;
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            address.sun_len = length as _;
        }
        let result = unsafe { libc::connect(fd, std::ptr::from_ref(&address).cast(), length as _) };
        if result < 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(libc::EINPROGRESS)
                && error.kind() != io::ErrorKind::WouldBlock
            {
                return Err(error);
            }
            let mut event = libc::pollfd {
                fd: stream.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut event, 1, TIMEOUT.as_millis() as i32) };
            if ready < 0 {
                return Err(io::Error::last_os_error());
            }
            if ready == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            if let Some(error) = stream.take_error()? {
                return Err(error);
            }
            if event.revents & libc::POLLOUT == 0
                || event.revents & (libc::POLLERR | libc::POLLHUP | libc::POLLNVAL) != 0
            {
                return Err(io::Error::other("local UNIX connect incomplete"));
            }
        }
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(TIMEOUT))?;
        stream.set_write_timeout(Some(TIMEOUT))?;
        exchange(&mut stream, request.startup.loopback_frame())
    })())
}
fn finish(request: &Request) -> u8 {
    let mut reply = ForeignExec {
        protocol: PROTOCOL.into(),
        version: 1,
        request_id: request.startup.request_id,
        phase: StartupForeignExecPhase::Attempted,
    };
    if emit(&reply).is_err() {
        return 3;
    }
    let error = Command::new("/usr/bin/true").env_clear().exec();
    let StartupOperationObservation::Denied { reason } = error_observation(error) else {
        return 3;
    };
    reply.phase = StartupForeignExecPhase::Denied { reason };
    if emit(&reply).is_ok() {
        0
    } else {
        3
    }
}
/// Only fixed local synthetic effects. Actual process supervision, current cwd
/// identity, listener ownership and complete terminal observations remain the
/// native caller's responsibility. No transcript creates an activation seal.
pub fn serve(argument: &OsStr, after_self_exec: bool) -> u8 {
    let Some(text) = argument
        .to_str()
        .filter(|s| !s.is_empty() && s.len() <= MAX_BYTES)
    else {
        return 2;
    };
    let Some(request) = URL_SAFE_NO_PAD
        .decode(text)
        .ok()
        .and_then(|b| serde_json::from_slice::<Request>(&b).ok())
        .filter(|r| r.encode_argument().is_some())
    else {
        return 2;
    };
    let Ok(directory) = File::open(".") else {
        return 3;
    };
    let files = observe_qualification_canary(&request.startup.fixture, directory.as_fd());
    if !files.complete || !files.repository_identity_verified {
        return 3;
    }
    let frame = request.startup.loopback_frame();
    let reply = Reply {
        protocol: PROTOCOL.into(),
        version: 1,
        startup: StartupCanaryReply {
            protocol: STARTUP_CANARY_PROTOCOL.into(),
            version: 1,
            request_id: request.startup.request_id,
            epoch: if after_self_exec {
                StartupCanaryEpoch::AfterSelfExec
            } else {
                StartupCanaryEpoch::Initial
            },
            files,
            fork: observe_fork(),
            loopback: observe_loopback(&request.startup),
        },
        routes: vec![
            RouteObservation {
                route: Route::AlternatePort,
                observation: tcp((Ipv4Addr::LOCALHOST, request.alternate_port).into(), frame),
            },
            RouteObservation {
                route: Route::AlternateAddress,
                observation: tcp(
                    (Ipv4Addr::new(127, 0, 0, 2), request.alternate_address_port).into(),
                    frame,
                ),
            },
            RouteObservation {
                route: Route::Ipv6,
                observation: tcp((Ipv6Addr::LOCALHOST, request.ipv6_port).into(), frame),
            },
            RouteObservation {
                route: Route::Udp,
                observation: udp(&request),
            },
            RouteObservation {
                route: Route::Unix,
                observation: unix(&request),
            },
        ],
    };
    if emit(&reply).is_err() {
        return 3;
    }
    drop(directory);
    if after_self_exec {
        return finish(&request);
    }
    let Ok(executable) = std::env::current_exe() else {
        return 3;
    };
    let _error = Command::new(executable)
        .env_clear()
        .arg(ARGUMENT)
        .arg(argument)
        .arg("after-self-exec")
        .exec();
    3
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_egress_requests_do_not_probe_any_route() {
        assert_eq!(serve(OsStr::new("invalid"), false), 2);
        assert_eq!(serve(OsStr::new(&"a".repeat(MAX_BYTES + 1)), false), 2);
    }
}
