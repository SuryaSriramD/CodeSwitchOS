use super::{refusal, ArtifactStage, ReleaseDownloadProvenance};
use crate::Result;
use base64::Engine;
use codeswitch_runner::{
    release_dns, ClientPoll, RunnerBinding, RunnerClient, RunnerCommand, RunnerIoMode,
    RunnerLaunch, RunnerPolicy, RunnerScope, StopReason, RELEASE_DOWNLOAD_PROTOCOL_VERSION,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    net::SocketAddr,
    os::fd::AsFd,
    time::Duration,
};
use uuid::Uuid;

/// Original watchdog child retained on every ambiguous launch/poll outcome.
pub(super) struct Resolver {
    challenge: Uuid,
    host: release_dns::Host,
    binding: ReleaseDownloadProvenance,
    launch: Option<RunnerLaunch>,
    directory: File,
    client: Option<Box<RunnerClient>>,
    claimed: bool,
    cancelled: bool,
    terminal: bool,
}
impl Resolver {
    pub fn prepare(
        stage: &ArtifactStage<'_>,
        binding: &ReleaseDownloadProvenance,
        host: release_dns::Host,
        hop: u8,
    ) -> Result<Self> {
        let challenge = Uuid::new_v4();
        let mut manifest_digest = [0; 32];
        let digest = stage.download_manifest_digest();
        if digest.len() != 64 {
            return Err(refusal("original release digest is invalid"));
        }
        for (index, byte) in manifest_digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&digest[index * 2..index * 2 + 2], 16)
                .map_err(|_| refusal("original release digest is invalid"))?;
        }
        let launch = RunnerLaunch {
            protocol_version: RELEASE_DOWNLOAD_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: binding.core_instance,
                core_generation: binding.core_generation,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: challenge,
                scope: RunnerScope::ReleaseDownload {
                    request_id: stage.request_id(),
                    manifest_digest,
                    hop,
                },
                authority_digest: stage.download_intent_digest().into(),
            },
            command: RunnerCommand {
                program: binding.helper.path.clone(),
                arguments: vec![
                    release_dns::ARGUMENT.into(),
                    host.argument().into(),
                    challenge.to_string(),
                ],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 3_000,
                stop_grace_ms: 0,
                max_output_bytes: release_dns::MAX_REPLY_BYTES,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        launch
            .validate()
            .map_err(|_| refusal("release resolver launch binding is invalid"))?;
        Ok(Self {
            challenge,
            host,
            binding: binding.clone(),
            launch: Some(launch),
            directory: File::open("/")
                .map_err(|_| refusal("release resolver directory unavailable"))?,
            client: None,
            claimed: false,
            cancelled: false,
            terminal: false,
        })
    }
    pub fn launch(&mut self) -> Result<()> {
        if self.claimed || self.cancelled {
            return Err(refusal("original release resolver was already claimed"));
        }
        self.claimed = true;
        let launch = self
            .launch
            .take()
            .ok_or_else(|| refusal("original release resolver input is missing"))?;
        codeswitch_providers::qualification::verify_file_identity(&self.binding.helper)
            .map_err(|_| refusal("release resolver helper measurement changed"))?;
        match RunnerClient::launch_anchored_retained(
            &self.binding.helper.path,
            launch,
            self.directory.as_fd(),
        ) {
            Ok(client) => self.client = Some(Box::new(client)),
            Err((_, owner)) => {
                self.client = owner;
                self.cancel();
                return Err(refusal("original release resolver launch is uncertain"));
            }
        }
        if codeswitch_providers::qualification::verify_file_identity(&self.binding.helper).is_err()
        {
            self.cancel();
            return Err(refusal("release resolver helper changed during launch"));
        }
        Ok(())
    }
    pub fn poll(&mut self) -> Result<Option<SocketAddr>> {
        if self.cancelled || self.terminal || !self.claimed {
            return Err(refusal("original release resolver is unavailable"));
        }
        let client = self
            .client
            .as_mut()
            .ok_or_else(|| refusal("original release resolver child is missing"))?;
        match client
            .poll(Duration::ZERO)
            .map_err(|_| refusal("release resolver observation is uncertain"))?
        {
            ClientPoll::Pending | ClientPoll::Started { .. } => Ok(None),
            ClientPoll::Terminal(observation) => {
                self.terminal = true;
                if observation.reason != StopReason::ProcessExited
                    || observation.exit_code != Some(0)
                    || observation.signal.is_some()
                    || !observation.output.capture_complete
                    || observation.output.discarded_bytes != 0
                    || !observation.output.stderr_base64.is_empty()
                {
                    return Err(refusal(
                        "release resolver did not complete its fixed protocol",
                    ));
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&observation.output.stdout_base64)
                    .map_err(|_| refusal("release resolver reply is invalid"))?;
                let peer = decode(&bytes, self.challenge, self.host)?;
                codeswitch_providers::qualification::verify_file_identity(&self.binding.helper)
                    .map_err(|_| refusal("release resolver helper changed"))?;
                Ok(Some(peer))
            }
            _ => Err(refusal(
                "release resolver returned an unexpected protocol frame",
            )),
        }
    }
    pub fn cancel(&mut self) {
        if !self.cancelled {
            self.cancelled = true;
            self.launch.take();
            if let Some(client) = &mut self.client {
                let _ = client.cancel();
            }
        }
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        if !self.cancelled {
            return Err(refusal("release resolver cleanup is not fenced"));
        }
        if self.terminal {
            return Ok(true);
        }
        let Some(client) = &mut self.client else {
            return Ok(!self.claimed);
        };
        match client
            .poll(Duration::ZERO)
            .map_err(|_| refusal("release resolver cleanup remains uncertain"))?
        {
            ClientPoll::Terminal(_) => {
                self.terminal = true;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}
impl Drop for Resolver {
    fn drop(&mut self) {
        self.cancel();
    }
}
pub(super) fn decode(bytes: &[u8], challenge: Uuid, host: release_dns::Host) -> Result<SocketAddr> {
    if bytes.is_empty()
        || bytes.len() > release_dns::MAX_REPLY_BYTES
        || bytes.last() != Some(&b'\n')
    {
        return Err(refusal("release DNS reply exceeds its bound"));
    }
    let reply: release_dns::Reply =
        serde_json::from_slice(bytes).map_err(|_| refusal("release DNS reply is malformed"))?;
    let unique: BTreeSet<_> = reply.addresses.iter().copied().collect();
    if reply.version != 1
        || reply.challenge != challenge
        || reply.host != host
        || reply.addresses.is_empty()
        || reply.addresses.len() > release_dns::MAX_ADDRESSES
        || reply.addresses.len() != unique.len()
        || reply
            .addresses
            .iter()
            .any(|ip| !release_dns::public_address(*ip))
    {
        return Err(refusal(
            "release DNS reply differs from its original fixed lookup",
        ));
    }
    Ok(SocketAddr::new(reply.addresses[0], 443))
}

#[cfg(test)]
#[path = "download_dns_tests.rs"]
mod tests;
