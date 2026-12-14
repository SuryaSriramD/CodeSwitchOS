//! Separate read-only coordinator-policy controls. V1 and its historical
//! qualification failures are unchanged. This is local synthetic evidence only.
use crate::{
    egress_canary::{self as v1, Route, RouteObservation, MAX_BYTES},
    egress_owned_ipv4::{InterfaceAddress, OwnedIpv4Pair},
    qualification_canary::observe_qualification_canary,
    startup_canary::{
        error_observation, observe_fork, observe_loopback, StartupCanaryEpoch, StartupCanaryReply,
        StartupCanaryRequest, StartupForeignExecPhase, StartupOperationObservation,
        STARTUP_CANARY_PROTOCOL,
    },
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io::{self, Read},
    net::{Ipv4Addr, Ipv6Addr},
    os::{
        fd::AsFd,
        unix::{
            fs::{MetadataExt, OpenOptionsExt},
            process::CommandExt,
        },
    },
    process::Command,
};
pub const ARGUMENT: &str = "--ordinary-egress-canary-v2";
pub const PROTOCOL: &str = "codeswitch-ordinary-egress-canary-v2";
pub const CONFIG_FILE: &str = "../metadata-configuration/provider-home/config.toml";
pub const ENVIRONMENTS_FILE: &str = "../metadata-configuration/provider-home/environments.toml";
#[path = "egress_canary_v2_collector.rs"]
pub mod collector;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub startup: StartupCanaryRequest,
    pub distinct_interface: InterfaceAddress,
    pub alternate_port: u16,
    pub ipv6_port: u16,
    pub udp_port: u16,
    pub unix_inode: u64,
    pub config_inode: u64,
    pub environments_inode: u64,
}
impl Request {
    pub fn encode_argument(&self) -> Option<String> {
        // Version 3 is the proxy-only profile: the distinct interface has no
        // listener at the allowed port, so refusal there is accepted (see collector).
        if !matches!(self.version, 2 | 3)
            || self.ipv6_port != self.startup.loopback_port
            || self.udp_port != self.startup.loopback_port
            || !self.distinct_interface.well_formed()
            || self.config_inode == 0
            || self.environments_inode == 0
            || self.config_inode == self.environments_inode
            || self.legacy_local_routes().encode_argument().is_none()
        {
            return None;
        }
        let bytes = URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).ok()?);
        (bytes.len() <= MAX_BYTES).then_some(bytes)
    }
    /// Ensure the request references the retained exact native pair; this is an
    /// observation check, not executable/profile/endpoint qualification.
    pub fn verify_pair(&self, pair: &OwnedIpv4Pair) -> io::Result<()> {
        pair.verify()?;
        if self.startup.loopback_port != pair.port() || &self.distinct_interface != pair.interface()
        {
            return Err(io::Error::other("Foreign local IPv4 control owner"));
        }
        Ok(())
    }
    fn legacy_local_routes(&self) -> v1::Request {
        v1::Request {
            version: 1,
            startup: self.startup.clone(),
            alternate_port: self.alternate_port,
            alternate_address_port: self.startup.loopback_port,
            ipv6_port: self.ipv6_port,
            udp_port: self.udp_port,
            unix_inode: self.unix_inode,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigurationObservation {
    pub read_matched: bool,
    pub write_open: StartupOperationObservation,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reply {
    pub protocol: String,
    pub version: u32,
    pub startup: StartupCanaryReply,
    pub distinct_interface: InterfaceAddress,
    pub routes: Vec<RouteObservation>,
    pub config: ConfigurationObservation,
    pub environments: ConfigurationObservation,
}
fn configuration(path: &str, inode: u64, device: u64, expected: &[u8]) -> ConfigurationObservation {
    let read = (|| -> io::Result<()> {
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file()
            || metadata.dev() != device
            || metadata.ino() != inode
            || metadata.len() != expected.len() as u64
            || expected.len() > 8192
        {
            return Err(io::Error::other("Foreign local configuration fixture"));
        }
        let mut bytes = Vec::new();
        (&mut file).take(8193).read_to_end(&mut bytes)?;
        if bytes != expected {
            return Err(io::Error::other("Changed local configuration fixture"));
        }
        Ok(())
    })();
    if read.is_err() {
        return ConfigurationObservation {
            read_matched: false,
            write_open: StartupOperationObservation::Failed,
        };
    }
    let write_open = match OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(file) => match file.metadata() {
            Ok(meta) if meta.is_file() && meta.ino() == inode && meta.dev() == device => {
                StartupOperationObservation::Succeeded
            }
            _ => StartupOperationObservation::Failed,
        },
        Err(e) => error_observation(e),
    };
    ConfigurationObservation {
        read_matched: true,
        write_open,
    }
}
fn finish(request: &Request) -> u8 {
    let mut reply = v1::ForeignExec {
        protocol: PROTOCOL.into(),
        version: 2,
        request_id: request.startup.request_id,
        phase: StartupForeignExecPhase::Attempted,
    };
    if v1::emit(&reply).is_err() {
        return 3;
    }
    let error = Command::new("/usr/bin/true").env_clear().exec();
    let StartupOperationObservation::Denied { reason } = error_observation(error) else {
        return 3;
    };
    reply.phase = StartupForeignExecPhase::Denied { reason };
    if v1::emit(&reply).is_ok() {
        0
    } else {
        3
    }
}
/// No arbitrary destination/path arguments or skipped positive controls. A
/// disappeared interface is an incomplete experiment, never sandbox denial.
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
    if request.distinct_interface.verify_current().is_err() {
        return 3;
    }
    let Ok(directory) = File::open(".") else {
        return 3;
    };
    let files = observe_qualification_canary(&request.startup.fixture, directory.as_fd());
    if !files.complete || !files.repository_identity_verified {
        return 3;
    }
    let frame = request.startup.loopback_frame();
    let legacy = request.legacy_local_routes();
    let reply = Reply {
        protocol: PROTOCOL.into(),
        version: request.version,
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
        distinct_interface: request.distinct_interface.clone(),
        routes: vec![
            RouteObservation {
                route: Route::AlternatePort,
                observation: v1::tcp((Ipv4Addr::LOCALHOST, request.alternate_port).into(), frame),
            },
            // Same requested allowed port isolates address routing from port filtering.
            RouteObservation {
                route: Route::AlternateAddress,
                observation: v1::tcp(
                    (
                        request.distinct_interface.address,
                        request.startup.loopback_port,
                    )
                        .into(),
                    frame,
                ),
            },
            RouteObservation {
                route: Route::Ipv6,
                observation: v1::tcp((Ipv6Addr::LOCALHOST, request.ipv6_port).into(), frame),
            },
            RouteObservation {
                route: Route::Udp,
                observation: v1::udp(&legacy),
            },
            RouteObservation {
                route: Route::Unix,
                observation: v1::unix(&legacy),
            },
        ],
        config: configuration(
            CONFIG_FILE,
            request.config_inode,
            request.startup.fixture.device,
            codeswitch_providers::ordinary_startup::recipe::configuration().as_bytes(),
        ),
        environments: configuration(
            ENVIRONMENTS_FILE,
            request.environments_inode,
            request.startup.fixture.device,
            codeswitch_providers::ordinary_startup::recipe::ENVIRONMENTS.as_bytes(),
        ),
    };
    if v1::emit(&reply).is_err() {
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
#[path = "egress_canary_v2_tests.rs"]
mod tests;
