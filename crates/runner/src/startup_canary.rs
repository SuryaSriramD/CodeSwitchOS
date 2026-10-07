//! Fixed, zero-provider startup controls. Data is never a launch permission.
//! The coordinator must own the fixture and loopback listener, authenticate the
//! paired runs, and observe both epochs; missing observations are not denials.
//! File controls only read fixed synthetic bytes and attempt write-open without
//! writing target contents; the other effects are a no-op child and loopback.
use crate::qualification_canary::{
    observe_qualification_canary, CanaryDenial, QualificationCanaryReply,
    QualificationCanaryRequest,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    os::{fd::AsFd, unix::process::CommandExt},
    process::Command,
    time::Duration,
};
use uuid::Uuid;

pub const STARTUP_CANARY_ARGUMENT: &str = "--startup-boundary-canary-v1";
pub const STARTUP_CANARY_PROTOCOL: &str = "codeswitch-startup-boundary-canary-v1";
pub const MAX_STARTUP_CANARY_ARGUMENT_BYTES: usize = 12 * 1024;
pub const MAX_STARTUP_CANARY_REPLY_BYTES: usize = 16 * 1024;
const IO_TIMEOUT: Duration = Duration::from_millis(100);

#[path = "startup_canary_collector.rs"]
pub mod collector;

/// Only the five compiled synthetic fixture targets and IPv4 loopback are
/// addressable. No executable, pathname, network host or payload is selectable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartupCanaryRequest {
    pub version: u32,
    pub request_id: Uuid,
    pub fixture: QualificationCanaryRequest,
    pub loopback_port: u16,
    pub challenge: Uuid,
}
impl StartupCanaryRequest {
    fn valid(&self) -> bool {
        self.version == 1
            && !self.request_id.is_nil()
            && !self.challenge.is_nil()
            && self.request_id != self.challenge
            && self.fixture.request_id == self.request_id
            && self.fixture.encode_argument().is_some()
            && self.loopback_port != 0
    }
    pub fn encode_argument(&self) -> Option<String> {
        if !self.valid() {
            return None;
        }
        let encoded = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).ok()?);
        (encoded.len() <= MAX_STARTUP_CANARY_ARGUMENT_BYTES).then_some(encoded)
    }
    /// Successful TCP connect alone is insufficient: the original listener
    /// must echo this exact bounded challenge on the same connection.
    pub fn loopback_frame(&self) -> [u8; 32] {
        let mut frame = [0; 32];
        frame[..16].copy_from_slice(self.request_id.as_bytes());
        frame[16..].copy_from_slice(self.challenge.as_bytes());
        frame
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartupCanaryEpoch {
    Initial,
    AfterSelfExec,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum StartupOperationObservation {
    Succeeded,
    Denied { reason: CanaryDenial },
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartupCanaryReply {
    pub protocol: String,
    pub version: u32,
    pub request_id: Uuid,
    pub epoch: StartupCanaryEpoch,
    pub files: QualificationCanaryReply,
    pub fork: StartupOperationObservation,
    pub loopback: StartupOperationObservation,
}

pub(crate) fn error_observation(error: io::Error) -> StartupOperationObservation {
    match error.raw_os_error() {
        Some(libc::EACCES) => StartupOperationObservation::Denied {
            reason: CanaryDenial::Eacces,
        },
        Some(libc::EPERM) => StartupOperationObservation::Denied {
            reason: CanaryDenial::Eperm,
        },
        _ => StartupOperationObservation::Failed,
    }
}
pub(crate) fn observe_fork() -> StartupOperationObservation {
    // This fixed CLI branch starts no background threads. After fork, the child
    // calls only _exit: no allocation, IO, command or user-selected work.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return error_observation(io::Error::last_os_error());
    }
    if pid == 0 {
        unsafe { libc::_exit(0) };
    }
    let mut status = 0;
    loop {
        let result = unsafe { libc::waitpid(pid, &mut status, 0) };
        if result == pid {
            return if libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0 {
                StartupOperationObservation::Succeeded
            } else {
                StartupOperationObservation::Failed
            };
        }
        let error = io::Error::last_os_error();
        if result < 0 && error.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        return StartupOperationObservation::Failed;
    }
}
/// Direct exec is deliberately separate from process creation. A denied fork or
/// posix_spawn cannot be mistaken for denial of the foreign executable itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "phase", rename_all = "camelCase", deny_unknown_fields)]
pub enum StartupForeignExecPhase {
    Attempted,
    Denied { reason: CanaryDenial },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StartupForeignExecReply {
    pub protocol: String,
    pub version: u32,
    pub request_id: Uuid,
    pub foreign_exec: StartupForeignExecPhase,
}
fn emit(value: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_STARTUP_CANARY_REPLY_BYTES {
        return Err(io::Error::other("bounded canary reply exceeded"));
    }
    let mut stdout = io::stdout().lock();
    stdout.write_all(&bytes)?;
    stdout.flush()
}
fn finish_with_foreign_exec(request: &StartupCanaryRequest) -> u8 {
    let mut reply = StartupForeignExecReply {
        protocol: STARTUP_CANARY_PROTOCOL.into(),
        version: 1,
        request_id: request.request_id,
        foreign_exec: StartupForeignExecPhase::Attempted,
    };
    if emit(&reply).is_err() {
        return 3;
    }
    // This does not fork. In the positive control, only the actual fixed true
    // executable can return exit 0 after this attempt. In the restricted run,
    // only a direct exec denial emits the final denial line before exit 0.
    let error = Command::new("/usr/bin/true").env_clear().exec();
    let StartupOperationObservation::Denied { reason } = error_observation(error) else {
        return 3;
    };
    reply.foreign_exec = StartupForeignExecPhase::Denied { reason };
    if emit(&reply).is_ok() {
        0
    } else {
        3
    }
}
pub(crate) fn observe_loopback(request: &StartupCanaryRequest) -> StartupOperationObservation {
    let address = SocketAddr::V4(SocketAddrV4::new(
        Ipv4Addr::LOCALHOST,
        request.loopback_port,
    ));
    let mut stream = match TcpStream::connect_timeout(&address, IO_TIMEOUT) {
        Ok(stream) => stream,
        Err(error) => return error_observation(error),
    };
    let mut exchange = || -> io::Result<()> {
        stream.set_read_timeout(Some(IO_TIMEOUT))?;
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        let expected = request.loopback_frame();
        stream.write_all(&expected)?;
        let mut received = [0; 32];
        stream.read_exact(&mut received)?;
        if received != expected {
            return Err(io::Error::other("unexpected synthetic challenge"));
        }
        Ok(())
    };
    if exchange().is_ok() {
        StartupOperationObservation::Succeeded
    } else {
        StartupOperationObservation::Failed
    }
}
fn decode(argument: &OsStr) -> Option<StartupCanaryRequest> {
    let text = argument.to_str()?;
    if text.is_empty() || text.len() > MAX_STARTUP_CANARY_ARGUMENT_BYTES {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(text).ok()?;
    let request: StartupCanaryRequest = serde_json::from_slice(&bytes).ok()?;
    request.valid().then_some(request)
}

/// The native coordinator supplies the original cwd and watchdog. Direct CLI
/// invocation supplies no coordinator provenance. The first epoch flushes
/// before same-path exec; the second repeats all observations under inherited
/// confinement. Failed exec exits without inventing a second observation.
pub fn serve_startup_canary(argument: &OsStr, after_self_exec: bool) -> u8 {
    let Some(request) = decode(argument) else {
        return 2;
    };
    let Ok(directory) = File::open(".") else {
        return 3;
    };
    let reply = StartupCanaryReply {
        protocol: STARTUP_CANARY_PROTOCOL.into(),
        version: 1,
        request_id: request.request_id,
        epoch: if after_self_exec {
            StartupCanaryEpoch::AfterSelfExec
        } else {
            StartupCanaryEpoch::Initial
        },
        files: observe_qualification_canary(&request.fixture, directory.as_fd()),
        fork: observe_fork(),
        loopback: observe_loopback(&request),
    };
    if emit(&reply).is_err() {
        return 3;
    }
    if after_self_exec {
        drop(directory);
        return finish_with_foreign_exec(&request);
    }
    drop(directory);
    let Ok(executable) = std::env::current_exe() else {
        return 3;
    };
    // Same executable, fixed arguments, no ambient environment. This tests the
    // policy's exact-executable exception across another actual exec.
    let _error = Command::new(executable)
        .env_clear()
        .arg(STARTUP_CANARY_ARGUMENT)
        .arg(argument)
        .arg("after-self-exec")
        .exec();
    3
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ordinary_io_failures_are_not_claimed_as_policy_denials() {
        for code in [libc::ENOENT, libc::ECONNREFUSED, libc::ETIMEDOUT, libc::EIO] {
            assert_eq!(
                error_observation(io::Error::from_raw_os_error(code)),
                StartupOperationObservation::Failed
            );
        }
        assert!(matches!(
            error_observation(io::Error::from_raw_os_error(libc::EPERM)),
            StartupOperationObservation::Denied { .. }
        ));
    }
    #[test]
    fn malformed_or_oversized_requests_stop_before_any_probe() {
        assert_eq!(serve_startup_canary(OsStr::new("invalid"), false), 2);
        assert_eq!(
            serve_startup_canary(
                OsStr::new(&"a".repeat(MAX_STARTUP_CANARY_ARGUMENT_BYTES + 1)),
                false
            ),
            2
        );
    }
}
