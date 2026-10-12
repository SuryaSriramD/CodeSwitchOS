//! One native HTTP request -> one fixed TLS Responses request. This is actual
//! bounded transport, not a positive qualifier. No production activation issuer
//! exists until same-process credential/config/confinement evidence is available.
use super::*;
use codeswitch_providers::ordinary_runtime_owner::{
    OrdinaryRuntimeIdentity, OrdinaryRuntimeOwner, OriginalLocalPeer,
};
#[path = "responses_protocol.rs"]
mod http;
#[cfg(test)]
#[path = "responses_tests.rs"]
mod tests;
#[path = "responses_tls.rs"]
mod tls;

pub(super) const RETAINED_BYTES: usize = 16 * 1024 * 1024;
/// No Clone/Serde/string constructor. The future genuine qualifier must bind
/// the exact already-retained process, listener, account, bearer commitment,
/// model/tools and launch. Metadata/loopback reachability cannot issue this.
pub struct ResponsesActivation {
    gate: Uuid,
    process: OrdinaryRuntimeIdentity,
    launch_digest: String,
    provider_account: String,
    measurement: LaunchFileMeasurement,
    binding: http::RequestBinding,
    control: crate::ordinary_history::NativeOrdinarySendControl,
}
impl ResponsesActivation {
    pub(crate) fn matches_control(
        &self,
        control: &crate::ordinary_history::NativeOrdinarySendControl,
    ) -> bool {
        self.control.is_same_original(control)
    }
    fn check_original(&self, process: &OrdinaryRuntimeOwner) -> Result<()> {
        if self.control.requested() {
            return Err(denied("Original Responses Stop requested"));
        }
        process.verify_original(&self.process).map_err(persistence)
    }
    fn check_connection(
        &self,
        process: &mut OrdinaryRuntimeOwner,
        peer: Option<&OriginalLocalPeer>,
    ) -> Result<()> {
        self.check_original(process)?;
        if let Some(peer) = peer {
            peer.verify(process).map_err(persistence)?;
        }
        Ok(())
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Inert,
    Accept,
    Request,
    Resolving,
    Connecting,
    Exchange,
    Reply,
    Complete,
}
/// Original native listener; neither a URL nor a port can reconstruct it.
/// One malformed peer consumes the attempt. There is no second accept/retry.
pub struct NativeResponsesGate {
    id: Uuid,
    listener: TcpListener,
    credential: http::Credential,
    configuration_taken: bool,
    activation: Option<ResponsesActivation>,
    phase: Phase,
    fenced: bool,
    revoked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    opened: Instant,
    downstream: Option<TcpStream>,
    local_peer: Option<OriginalLocalPeer>,
    request: Zeroizing<Vec<u8>>,
    request_offset: usize,
    response: Zeroizing<Vec<u8>>,
    reply: Zeroizing<Vec<u8>>,
    reply_offset: usize,
    resolver: Option<resolver::OwnedResolver>,
    peer: Option<SocketAddr>,
    socket: Option<TcpStream>,
    tls: Option<tls::Tls>,
}
impl NativeResponsesGate {
    #[cfg(test)]
    pub(crate) fn fixture_activation(
        &self,
        process: &OrdinaryRuntimeOwner,
        control: crate::ordinary_history::NativeOrdinarySendControl,
        account: String,
        measurement: LaunchFileMeasurement,
        body: &[u8],
    ) -> ResponsesActivation {
        use sha2::{Digest, Sha256};
        // Synthetic qualifier facts only. Original process/control/transmission
        // remain genuine local fixture owners; no production issuer is added.
        ResponsesActivation {
            gate: self.id,
            process: process.identity(),
            launch_digest: process.launch_digest().unwrap().to_owned(),
            provider_account: account,
            measurement,
            control,
            binding: http::RequestBinding {
                bearer_sha256: Sha256::digest(b"disposable-test-bearer").into(),
                body_sha256: Sha256::digest(body).into(),
                account: Zeroizing::new("fixture-account".into()),
                model: "fixture-model".into(),
                tools: std::collections::BTreeSet::new(),
            },
        }
    }
    #[cfg(test)]
    pub(crate) fn fixture_observation(&self) -> (bool, bool, bool) {
        (
            self.downstream.is_some(),
            self.resolver.is_some(),
            self.fenced,
        )
    }
    #[cfg(test)]
    pub(crate) fn fixture_attach_connected_tls(&mut self) -> tls::fixtures::Server {
        // Genuine local TLS only, bypassing provider DNS/qualification for the
        // negative Stop fixture. It grants no new activation or transmission.
        assert!(self.activation.is_some() && self.phase == Phase::Accept);
        assert!(self.tls.is_none() && !self.fenced);
        let (tls, peer) = tls::Tls::fixture_connected();
        self.tls = Some(tls);
        peer
    }
    pub fn prepare() -> Result<Self> {
        let listener =
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).map_err(persistence)?;
        listener.set_nonblocking(true).map_err(persistence)?;
        Ok(Self {
            id: Uuid::new_v4(),
            listener,
            credential: http::Credential::fresh(),
            configuration_taken: false,
            activation: None,
            phase: Phase::Inert,
            fenced: false,
            revoked: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            opened: Instant::now(),
            downstream: None,
            local_peer: None,
            request: Zeroizing::new(Vec::new()),
            request_offset: 0,
            response: Zeroizing::new(Vec::new()),
            reply: Zeroizing::new(Vec::new()),
            reply_offset: 0,
            resolver: None,
            peer: None,
            socket: None,
            tls: None,
        })
    }
    pub fn retained_bytes(&self) -> usize {
        RETAINED_BYTES
    }
    pub fn port(&self) -> Result<u16> {
        self.listener
            .local_addr()
            .map(|a| a.port())
            .map_err(persistence)
    }
    /// Called only by the original native configuration stager. This transient
    /// secret-bearing fixed recipe must never enter logs, events or receipts.
    /// Taking it is irreversible; it does not arm the listener or confer grants.
    pub fn take_configuration(&mut self) -> Result<Zeroizing<String>> {
        if self.configuration_taken || self.fenced || self.phase != Phase::Inert {
            return Err(denied("Original Responses configuration unavailable"));
        }
        self.configuration_taken = true;
        let base = self.credential.base(self.port()?);
        codeswitch_providers::ordinary_startup::responses_recipe::configuration(&base)
            .map(Zeroizing::new)
            .ok_or_else(|| denied("Fixed Responses recipe unavailable"))
    }
    pub fn revoke(&mut self) {
        self.fenced = true;
        self.revoked
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(stream) = &self.downstream {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if let Some(stream) = &self.socket {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
        if let Some(tls) = &self.tls {
            let _ = tls.socket.shutdown(std::net::Shutdown::Both);
        }
        if let Some(resolver) = &mut self.resolver {
            resolver.cancel();
        }
        self.request.zeroize();
        self.response.zeroize();
        self.reply.zeroize();
    }
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        if !self.fenced {
            return Err(denied("Responses cleanup requires a fenced original"));
        }
        self.resolver
            .as_mut()
            .map_or(Ok(true), resolver::OwnedResolver::poll_cancelled)
    }
    pub fn complete(&self) -> bool {
        self.phase == Phase::Complete && !self.fenced
    }
    /// Consumes this actual listener and its one issued configuration into the
    /// fixed launch owner. The factory verifies exact private config bytes;
    /// callers cannot replace the listener with a matching port string.
    pub fn prepare_guarded_codex_launch(
        self,
        runtime: &std::path::Path,
        repository: &std::path::Path,
        configuration: &std::path::Path,
    ) -> Result<NativeGuardedLaunch> {
        if !self.configuration_taken
            || self.fenced
            || self.phase != Phase::Inert
            || self.revoked.load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(denied(
                "Original Responses launch configuration unavailable",
            ));
        }
        let base = self.credential.base(self.port()?);
        let factory = codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch::prepare_codex_responses(
            runtime, repository, configuration, &self.listener, &base,
        ).map_err(persistence)?;
        Ok(NativeGuardedLaunch {
            factory,
            network: GuardedNetwork::Responses(Box::new(self)),
        })
    }
    pub(crate) fn armed(&self) -> bool {
        self.activation.is_some() && self.phase != Phase::Inert
    }
    /// A retained activation must bind this original process/transmission before
    /// any user-frame slice reaches the CLI. This is a check, not a permit or a
    /// network effect; current policy/Stop is still checked at the actual write.
    pub(crate) fn require_first_input(
        &self,
        transmission: &ConversationTransmission,
        process: &OrdinaryRuntimeOwner,
        control: &crate::ordinary_history::NativeOrdinarySendControl,
    ) -> Result<()> {
        let activation = self
            .activation
            .as_ref()
            .ok_or_else(|| denied("Original Responses input activation is unavailable"))?;
        if self.phase != Phase::Accept
            || self.fenced
            || self.revoked.load(std::sync::atomic::Ordering::Acquire)
            || self.opened.elapsed() >= MAX_LIFETIME
            || !self.configuration_taken
            || transmission.egress_owner != Some(self.id)
            || transmission.egress_unavailable()
            || transmission.write_uncertain
            || !activation.matches_control(control)
        {
            return Err(denied("Original Responses input activation changed"));
        }
        activation.check_original(process)
    }
}
impl Drop for NativeResponsesGate {
    fn drop(&mut self) {
        self.revoke();
    }
}

impl CoordinatorService {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn activate_conversation_responses(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        transmission: &mut ConversationTransmission,
        process: &OrdinaryRuntimeOwner,
        gate: &mut NativeResponsesGate,
        activation: ResponsesActivation,
    ) -> Result<()> {
        if transmission.egress_owner.is_some()
            || transmission.write_uncertain
            || transmission.egress_unavailable()
            || gate.fenced
            || gate.phase != Phase::Inert
            || !gate.configuration_taken
            || gate.id != activation.gate
            || gate.opened.elapsed() >= MAX_LIFETIME
            || transmission.dispatch_id != request.dispatch_id
            || transmission.core_instance != session.instance()
            || transmission.core_generation != session.generation()
            || activation.control.identity().project_id != owners.run.project_id()
            || activation.control.identity().turn_id != owners.writer.run_id
            || activation.control.identity().conversation_id != request.conversation_id
            || request.command_id
                != format!(
                    "ordinary-send-inference:{}",
                    activation.control.identity().request_id
                )
            || activation.provider_account != account
            || process.launch_digest() != Some(activation.launch_digest.as_str())
        {
            return Err(denied("Original Responses activation unavailable"));
        }
        activation.check_original(process)?;
        let owner = &mut transmission.egress_owner;
        let revoked = &mut transmission.egress_revoked;
        self.with_conversation_dispatch(
            session,
            owners,
            request,
            account,
            None,
            &transmission.frame,
            || {
                let profile = self.load_conversation_profile(session, request.profile_id)?;
                if activation.measurement.runtime() != &profile.runtime
                    || process.measured_runtime() != Some(&profile.runtime)
                    || profile.launch_digest != activation.launch_digest
                {
                    return Err(denied(
                        "Responses qualification differs from original admitted runtime",
                    ));
                }
                // Claim before outward ACK. A lost reply cannot rearm or replace it.
                *owner = Some(gate.id);
                *revoked = Some(std::sync::Arc::clone(&gate.revoked));
                gate.activation = Some(activation);
                gate.phase = Phase::Accept;
                Ok(())
            },
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn pump_conversation_responses(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        transmission: &mut ConversationTransmission,
        process: &mut OrdinaryRuntimeOwner,
        gate: &mut NativeResponsesGate,
    ) -> Result<()> {
        if gate.fenced
            || gate.phase == Phase::Inert
            || transmission.egress_unavailable()
            || !transmission.complete()
            || !process.first_input_complete()
            || gate.opened.elapsed() >= MAX_LIFETIME
        {
            transmission.egress_uncertain = true;
            gate.revoke();
            return Err(denied(
                "Original Responses admission unavailable or expired",
            ));
        }
        gate.fenced = true;
        transmission.egress_uncertain = true;
        let mut guard = ActiveGuard {
            service: self,
            session,
            owners,
            request,
            account,
            transmission,
            gate: gate.id,
            deadline: gate.opened + MAX_LIFETIME,
        };
        let result = gate.pump(&mut guard, process);
        if result.is_err() {
            gate.revoke();
        } else {
            gate.fenced = false;
            guard.transmission.egress_uncertain = false;
        }
        result
    }
}
impl NativeResponsesGate {
    fn pump(
        &mut self,
        guard: &mut ActiveGuard<'_>,
        process: &mut OrdinaryRuntimeOwner,
    ) -> Result<()> {
        let activation = self
            .activation
            .as_ref()
            .ok_or_else(|| denied("Responses activation missing"))?;
        if self.phase == Phase::Complete {
            // There are no socket effects after the original full reply. Its
            // client may close normally; that does not recreate a connection or
            // imply provider completion. Current policy/Stop still rechecks.
            return guard.effect(|| activation.check_original(process));
        }
        if self.phase != Phase::Accept && self.local_peer.is_none() {
            return Err(denied("Original Responses local process binding lost"));
        }
        let local_peer = self.local_peer.as_ref();
        // No idle/complete pass silently ignores revocation or socket drift.
        guard.effect(|| activation.check_connection(process, local_peer))?;
        match self.phase {
            Phase::Inert => return Err(denied("Responses gate is inert")),
            Phase::Accept => {
                let accepted = guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    match self.listener.accept() {
                        Ok((stream, address))
                            if address.ip()
                                == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) =>
                        {
                            stream.set_nonblocking(true).map_err(persistence)?;
                            let peer = process
                                .bind_original_local_peer(&activation.process, &stream)
                                .map_err(persistence)?;
                            Ok(Some((stream, peer)))
                        }
                        Ok(_) => Err(denied("Responses non-loopback peer refused")),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
                        Err(_) => Err(denied("Responses accept failed")),
                    }
                })?;
                if let Some((stream, peer)) = accepted {
                    self.downstream = Some(stream);
                    self.local_peer = Some(peer);
                    self.phase = Phase::Request;
                }
            }
            Phase::Request => {
                let stream = self
                    .downstream
                    .as_mut()
                    .ok_or_else(|| denied("Responses peer lost"))?;
                if let Some(bytes) = guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    read_chunk(stream)
                })? {
                    let bytes = Zeroizing::new(bytes);
                    if self.request.len().saturating_add(bytes.len())
                        > http::REQUEST_LIMIT + 16 * 1024
                    {
                        return Err(denied("Responses input exceeds bound"));
                    }
                    self.request.extend_from_slice(&bytes);
                    if let Some(wire) = http::request(
                        &self.request,
                        self.listener.local_addr().map_err(persistence)?.port(),
                        &self.credential,
                        &activation.binding,
                    )? {
                        self.request = wire;
                        // This private stage is spent before the owned DNS effect.
                        self.phase = Phase::Resolving;
                        self.resolver = Some(resolver::OwnedResolver::prepare_measured(
                            &activation.measurement,
                            guard,
                        )?);
                        guard.effect(|| {
                            activation.check_connection(process, local_peer)?;
                            self.resolver
                                .as_mut()
                                .ok_or_else(|| denied("Responses resolver lost"))?
                                .launch()
                        })?;
                    }
                }
            }
            Phase::Resolving => {
                let peer = guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    self.resolver
                        .as_mut()
                        .ok_or_else(|| denied("Responses resolver lost"))?
                        .poll()
                })?;
                if let Some(peer) = peer {
                    self.peer = Some(peer);
                    self.phase = Phase::Connecting;
                    self.socket = Some(guard.effect(|| {
                        activation.check_connection(process, local_peer)?;
                        socket::connect(peer)
                    })?);
                }
            }
            Phase::Connecting => {
                let peer = self
                    .peer
                    .ok_or_else(|| denied("Responses peer binding lost"))?;
                let stream = self
                    .socket
                    .as_ref()
                    .ok_or_else(|| denied("Responses socket lost"))?;
                if guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    socket::connected(stream, peer)
                })? {
                    let stream = self
                        .socket
                        .take()
                        .ok_or_else(|| denied("Responses socket consumed"))?;
                    self.tls = Some(tls::Tls::new(stream, peer)?);
                    self.phase = Phase::Exchange;
                }
            }
            Phase::Exchange => {
                let tls = self
                    .tls
                    .as_mut()
                    .ok_or_else(|| denied("Responses TLS owner lost"))?;
                guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    tls.read()
                })?;
                if tls.handshake_complete() && self.request_offset < self.request.len() {
                    let count = tls.queue(&self.request[self.request_offset..])?;
                    self.request_offset = self
                        .request_offset
                        .checked_add(count)
                        .filter(|v| *v <= self.request.len())
                        .ok_or_else(|| denied("Responses request cursor invalid"))?;
                }
                guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    tls.write()
                })?;
                match tls.plaintext()? {
                    Some(bytes) => {
                        if self.response.len().saturating_add(bytes.len())
                            > http::RESPONSE_LIMIT + 16 * 1024
                        {
                            return Err(denied("Responses output exceeds bound"));
                        }
                        self.response.extend_from_slice(&bytes);
                    }
                    None if tls.complete() => {
                        if self.request_offset != self.request.len() {
                            return Err(denied(
                                "Responses upstream closed before original request completed",
                            ));
                        }
                        self.reply = http::response(&self.response, true)?;
                        self.request.zeroize();
                        self.response.zeroize();
                        self.phase = Phase::Reply;
                    }
                    None => {}
                }
            }
            Phase::Reply => {
                let stream = self
                    .downstream
                    .as_mut()
                    .ok_or_else(|| denied("Responses peer lost"))?;
                let count = guard.effect(|| {
                    activation.check_connection(process, local_peer)?;
                    let end = self
                        .reply_offset
                        .saturating_add(CHUNK)
                        .min(self.reply.len());
                    match stream.write(&self.reply[self.reply_offset..end]) {
                        Ok(0) => Err(denied("Responses reply closed")),
                        Ok(n) if n <= end - self.reply_offset => Ok(n),
                        Ok(_) => Err(denied("Responses reply cursor invalid")),
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(0),
                        Err(_) => Err(denied("Responses reply write uncertain")),
                    }
                })?;
                self.reply_offset += count;
                if self.reply_offset == self.reply.len() {
                    self.reply.zeroize();
                    self.phase = Phase::Complete;
                    let _ = stream.shutdown(std::net::Shutdown::Both);
                }
            }
            Phase::Complete => {}
        }
        Ok(())
    }
}
