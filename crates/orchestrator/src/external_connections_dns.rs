//! One measured original resolver child. Its result is a source-bound endpoint
//! observation, never a beta, transport, credential or inference capability.
use super::{grant::BrokerSource, persistence, unavailable, Result};
use base64::Engine;
use codeswitch_providers::{
    connection::inspection::MeasuredExecutable, qualification::verify_file_identity,
};
use codeswitch_runner::{
    external_dns, ClientPoll, ExternalDnsEndpoint, RunnerBinding, RunnerClient, RunnerCommand,
    RunnerIoMode, RunnerLaunch, RunnerPolicy, RunnerScope, StopReason,
    EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    net::SocketAddr,
    os::fd::AsFd,
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[derive(Clone, PartialEq, Eq)]
struct Binding {
    core: Uuid,
    generation: u64,
    project: Uuid,
    session: Uuid,
    setup: Uuid,
    approval: Uuid,
    configuration: String,
    consent: String,
    helper: MeasuredExecutable,
    endpoint: ExternalDnsEndpoint,
}
impl Binding {
    fn mcp(source: &BrokerSource, session: Uuid, helper: &MeasuredExecutable) -> Result<Self> {
        if session.is_nil() {
            return Err(unavailable());
        }
        Ok(Self {
            core: source.core.instance(),
            generation: source.core.generation(),
            project: source.project(),
            session,
            setup: source.setup_original(),
            approval: source.approval_original(),
            configuration: source.account().configuration.digest().into(),
            consent: source.consent_digest()?,
            helper: helper.clone(),
            endpoint: ExternalDnsEndpoint::Mcp,
        })
    }
    fn launch(&self, challenge: Uuid) -> Result<RunnerLaunch> {
        let mut configuration_digest = [0; 32];
        if self.configuration.len() != 64
            || !self
                .configuration
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err(unavailable());
        }
        for (index, byte) in configuration_digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&self.configuration[index * 2..index * 2 + 2], 16)
                .map_err(persistence)?;
        }
        let launch = RunnerLaunch {
            protocol_version: EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: self.core,
                core_generation: self.generation,
                run_id: Uuid::nil(),
                action_id: Uuid::nil(),
                dispatch_id: Uuid::nil(),
                runner_instance: challenge,
                scope: RunnerScope::ExternalConnectionDns {
                    project_id: self.project,
                    session_id: self.session,
                    setup_id: self.setup,
                    approval_id: self.approval,
                    configuration_digest,
                    endpoint: self.endpoint,
                },
                authority_digest: self.consent.clone(),
            },
            command: RunnerCommand {
                program: self.helper.path.clone(),
                arguments: vec![
                    external_dns::ARGUMENT.into(),
                    self.endpoint.argument().into(),
                    challenge.to_string(),
                ],
                working_directory: "/".into(),
                environment: BTreeMap::new(),
            },
            policy: RunnerPolicy {
                heartbeat_timeout_ms: 500,
                max_runtime_ms: 3000,
                stop_grace_ms: 0,
                max_output_bytes: external_dns::MAX_REPLY_BYTES,
                io_mode: RunnerIoMode::TerminalCapture,
            },
        };
        launch.validate().map_err(persistence)?;
        Ok(launch)
    }
}
/// No constructor, Clone, Deserialize, IPC or historical recovery. This retains
/// the exact measured resolver inputs and successful native terminal challenge.
pub(super) struct ResolvedEndpoint {
    binding: Binding,
    challenge: Uuid,
    peer: SocketAddr,
}
impl ResolvedEndpoint {
    pub(super) fn mcp_peer(
        &self,
        source: &BrokerSource,
        session: Uuid,
        helper: &MeasuredExecutable,
    ) -> Result<SocketAddr> {
        if self.challenge.is_nil() || self.binding != Binding::mcp(source, session, helper)? {
            return Err(unavailable());
        }
        verify_file_identity(helper).map_err(persistence)?;
        Ok(self.peer)
    }
}
pub(super) struct Resolver {
    binding: Binding,
    challenge: Uuid,
    directory: File,
    launch: Option<RunnerLaunch>,
    client: Option<Box<RunnerClient>>,
    claimed: bool,
    cancelled: bool,
    terminal: bool,
    deadline: Option<Instant>,
}
impl Resolver {
    pub(super) fn mcp(
        source: &Arc<BrokerSource>,
        session: Uuid,
        helper: &MeasuredExecutable,
    ) -> Result<Self> {
        let binding = Binding::mcp(source, session, helper)?;
        let challenge = Uuid::new_v4();
        let launch = binding.launch(challenge)?;
        verify_file_identity(helper).map_err(persistence)?;
        Ok(Self {
            binding,
            challenge,
            directory: File::open("/").map_err(persistence)?,
            launch: Some(launch),
            client: None,
            claimed: false,
            cancelled: false,
            terminal: false,
            deadline: None,
        })
    }
    pub(super) fn matches(
        &self,
        source: &BrokerSource,
        session: Uuid,
        helper: &MeasuredExecutable,
    ) -> Result<()> {
        if self.binding != Binding::mcp(source, session, helper)? {
            return Err(unavailable());
        }
        verify_file_identity(helper).map_err(persistence)
    }
    /// Caller holds actual runtime, source, Store and activity admission through
    /// this fixed launch/poll; this is not a generic callback or raw command API.
    pub(super) fn advance(&mut self) -> Result<Option<ResolvedEndpoint>> {
        if self.cancelled || self.terminal {
            return Err(unavailable());
        }
        if !self.claimed {
            self.start()?;
        }
        if self
            .deadline
            .is_none_or(|deadline| Instant::now() >= deadline)
        {
            self.cancel();
            return Err(unavailable());
        }
        let observed = self
            .client
            .as_mut()
            .ok_or_else(unavailable)?
            .poll(Duration::ZERO)
            .map_err(persistence)?;
        match observed {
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
                    return Err(unavailable());
                }
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(&observation.output.stdout_base64)
                    .map_err(persistence)?;
                let peer = decode(&bytes, self.challenge, self.binding.endpoint)?;
                verify_file_identity(&self.binding.helper).map_err(persistence)?;
                Ok(Some(ResolvedEndpoint {
                    binding: self.binding.clone(),
                    challenge: self.challenge,
                    peer,
                }))
            }
            _ => Err(unavailable()),
        }
    }
    fn start(&mut self) -> Result<()> {
        if self.claimed || self.cancelled {
            return Err(unavailable());
        }
        self.claimed = true;
        self.deadline = Some(Instant::now() + Duration::from_secs(3));
        let launch = self.launch.take().ok_or_else(unavailable)?;
        verify_file_identity(&self.binding.helper).map_err(persistence)?;
        match RunnerClient::launch_anchored_retained(
            &self.binding.helper.path,
            launch,
            self.directory.as_fd(),
        ) {
            Ok(client) => self.client = Some(Box::new(client)),
            Err((_, owner)) => {
                self.client = owner;
                self.cancel();
                return Err(unavailable());
            }
        }
        if verify_file_identity(&self.binding.helper).is_err() {
            self.cancel();
            return Err(unavailable());
        }
        Ok(())
    }
    pub(super) fn cancel(&mut self) {
        self.cancelled = true;
        self.launch.take();
        if let Some(client) = self.client.as_mut() {
            let _ = client.cancel();
        }
    }
    /// Negative cleanup observes the same retained child even after revocation.
    /// Errors leave it retained; neither timeout nor valid bytes prove a reap.
    pub(super) fn cleanup(&mut self) -> Result<bool> {
        if !self.cancelled {
            return Err(unavailable());
        }
        if self.terminal {
            return Ok(true);
        }
        let Some(client) = self.client.as_mut() else {
            return Ok(!self.claimed);
        };
        match client.poll(Duration::ZERO).map_err(persistence)? {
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
fn decode(bytes: &[u8], challenge: Uuid, endpoint: ExternalDnsEndpoint) -> Result<SocketAddr> {
    if bytes.is_empty()
        || bytes.len() > external_dns::MAX_REPLY_BYTES
        || bytes.last() != Some(&b'\n')
    {
        return Err(unavailable());
    }
    let reply: external_dns::Reply = serde_json::from_slice(bytes).map_err(persistence)?;
    let unique: BTreeSet<_> = reply.addresses.iter().copied().collect();
    if reply.version != 1
        || reply.challenge != challenge
        || reply.endpoint != endpoint
        || reply.addresses.is_empty()
        || reply.addresses.len() > external_dns::MAX_ADDRESSES
        || reply.addresses.len() != unique.len()
        || reply
            .addresses
            .iter()
            .any(|ip| !codeswitch_runner::release_dns::public_address(*ip))
    {
        return Err(unavailable());
    }
    Ok(SocketAddr::new(reply.addresses[0], 443))
}

#[path = "external_connections_dns_tests.rs"]
mod tests;

pub(super) fn test_bound_owner(source: Arc<BrokerSource>) {
    tests::bound_owner(source);
}
