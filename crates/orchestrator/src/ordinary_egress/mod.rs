//! Bounded native host/TLS gate. No production accepting startup owner exists
//! yet, so `EgressActivation` deliberately has no public constructor. A proxy
//! environment setting, parser result or historical receipt cannot construct it.
//!
//! The future producer must retain its same authenticated process and qualify a
//! separate OS policy denying every direct/alternate route. Opaque TLS never
//! proves an HTTP endpoint, certificate validation, account or inference limit.
use super::*;
use codeswitch_providers::qualification::LaunchFileMeasurement;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};
use zeroize::{Zeroize, Zeroizing};

#[cfg(test)]
mod io_tests;
mod protocol;
mod resolver;
#[path = "responses_gate.rs"]
pub mod responses;
mod socket;
pub use protocol::Refusal;

const CHUNK: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 4;
const MAX_TOTAL_BYTES: usize = 8 * 1024 * 1024;
const MAX_LIFETIME: Duration = Duration::from_secs(60);
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(5);
const CONNECT_REPLY: &[u8] = b"HTTP/1.1 200 Connection Established\r\n\r\n";

/// Future accepting-runtime producer seal. It is intentionally impossible to
/// construct from persisted qualification summaries or supplied JSON. These
/// fields will be populated only by the original retained startup owner after
/// its genuine controls and account binding pass; no such producer is enabled.
pub struct EgressActivation {
    gate: Uuid,
    measurement: LaunchFileMeasurement,
}

/// Original native listener and connections; neither cloneable nor restorable.
/// Binding is inert: until activation all accept/read/resolve/connect paths are
/// unavailable. No automatic retry creates a replacement listener or resolver.
pub struct NativeEgressGate {
    id: Uuid,
    listener: TcpListener,
    credential: protocol::ProxyCredential,
    configuration_taken: bool,
    activation: Option<EgressActivation>,
    active: bool,
    fenced: bool,
    revoked: std::sync::Arc<std::sync::atomic::AtomicBool>,
    opened: Instant,
    accepted: usize,
    total_bytes: usize,
    connections: Vec<Connection>,
}
/// Inert original guarded-launch resources, retained together by one Send.
/// This cannot activate network, issue a qualified profile or admit inference.
pub struct NativeGuardedLaunch {
    factory: codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch,
    network: GuardedNetwork,
}
enum GuardedNetwork {
    Opaque(Box<NativeEgressGate>),
    Responses(Box<responses::NativeResponsesGate>),
}
impl NativeGuardedLaunch {
    /// Accounts the retained factory and network buffers without exposing a
    /// credential or granting activation. Opaque gates reserve their complete
    /// bounded lifetime allowance, including buffers not allocated until use.
    pub fn retained_bytes(&self) -> Result<usize> {
        let network = self.network_bytes();
        self.factory
            .retained_bytes()
            .checked_add(network)
            .and_then(|n| n.checked_add(std::mem::size_of::<Self>()))
            .ok_or_else(|| denied("Retained guarded launch exceeds its custody budget"))
    }
    pub(crate) fn factory(
        &self,
    ) -> &codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch {
        &self.factory
    }
    pub(crate) fn responses_mut(&mut self) -> Option<&mut responses::NativeResponsesGate> {
        match &mut self.network {
            GuardedNetwork::Responses(gate) => Some(gate),
            GuardedNetwork::Opaque(_) => None,
        }
    }
    pub(crate) fn network_bytes(&self) -> usize {
        // The startup's network-specific ceiling uses the same complete lifetime
        // reservation as retained custody, including not-yet-allocated buffers.
        match &self.network {
            GuardedNetwork::Responses(gate) => gate.retained_bytes(),
            GuardedNetwork::Opaque(_) => MAX_TOTAL_BYTES,
        }
    }
    pub(crate) fn revoke_network(&mut self) {
        match &mut self.network {
            GuardedNetwork::Responses(gate) => gate.revoke(),
            GuardedNetwork::Opaque(gate) => gate.revoke(),
        }
    }
    pub(crate) fn poll_network_cleanup(&mut self) -> Result<bool> {
        match &mut self.network {
            GuardedNetwork::Responses(gate) => gate.poll_cleanup(),
            GuardedNetwork::Opaque(gate) => gate.poll_cleanup(),
        }
    }
    pub fn launch_digest(&self) -> &str {
        self.factory.launch_digest()
    }
    pub fn runtime(&self) -> &MeasuredExecutable {
        self.factory.runtime()
    }
}

struct Connection {
    downstream: TcpStream,
    upstream: Option<TcpStream>,
    expected_peer: Option<SocketAddr>,
    phase: Phase,
    header: Zeroizing<Vec<u8>>,
    hello: Option<protocol::ClientHello>,
    to_upstream: Pending,
    to_downstream: Pending,
    resolver: Option<resolver::OwnedResolver>,
    deadline: Instant,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Connect,
    Reply,
    Hello,
    Resolving,
    Connecting,
    Relay,
    Closed,
}
#[derive(Default)]
struct Pending {
    bytes: Vec<u8>,
    offset: usize,
}
impl Pending {
    fn empty(&self) -> bool {
        self.offset == self.bytes.len()
    }
    fn set(&mut self, bytes: Vec<u8>) -> Result<()> {
        if !self.empty() || bytes.len() > protocol::WIRE_LIMIT {
            return Err(denied("Egress buffer is unavailable"));
        }
        self.bytes = bytes;
        self.offset = 0;
        Ok(())
    }
    fn write(&mut self, stream: &mut impl Write) -> Result<usize> {
        if self.empty() {
            return Ok(0);
        }
        let end = self.offset.saturating_add(CHUNK).min(self.bytes.len());
        match stream.write(&self.bytes[self.offset..end]) {
            Ok(0) => Err(denied("Egress write closed without a complete slice")),
            Ok(count) if count <= end - self.offset => {
                // Advance before returning. No caller supplies an offset/frame.
                self.offset += count;
                Ok(count)
            }
            Ok(_) => Err(denied("Egress transport returned an invalid write count")),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(0),
            Err(_) => Err(denied("Egress write is uncertain")),
        }
    }
}

impl NativeEgressGate {
    #[cfg(test)]
    pub(super) fn fixture_activation(
        &self,
        measurement: LaunchFileMeasurement,
    ) -> EgressActivation {
        EgressActivation {
            gate: self.id,
            measurement,
        }
    }
    #[cfg(test)]
    pub(super) fn fixture_observation(&self) -> (usize, bool) {
        (
            self.accepted,
            self.connections.iter().any(|c| c.resolver.is_some()),
        )
    }
    /// Local resource preparation only. It neither accepts sockets nor starts
    /// DNS, and cannot be armed by a saved profile or renderer-controlled input.
    pub fn prepare() -> Result<Self> {
        let listener =
            TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).map_err(persistence)?;
        listener.set_nonblocking(true).map_err(persistence)?;
        Ok(Self {
            id: Uuid::new_v4(),
            listener,
            credential: protocol::ProxyCredential::fresh(),
            configuration_taken: false,
            activation: None,
            active: false,
            fenced: false,
            revoked: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            opened: Instant::now(),
            accepted: 0,
            total_bytes: 0,
            connections: vec![],
        })
    }
    /// Consumes the actual native listener/credential into fixed guarded recipe
    /// custody. Failed preparation does not recover the spent URL or adopt a
    /// replacement gate. No socket is accepted and no runtime is launched.
    pub fn prepare_guarded_codex_launch(
        mut self,
        runtime: &std::path::Path,
        repository: &std::path::Path,
        configuration: &std::path::Path,
    ) -> Result<NativeGuardedLaunch> {
        let url = self.take_launch_proxy_url()?;
        let factory =
            codeswitch_providers::ordinary_runtime_owner::GuardedOrdinaryLaunch::prepare_codex(
                runtime,
                repository,
                configuration,
                &self.listener,
                &url,
            )
            .map_err(persistence)?;
        if self.fenced || self.revoked.load(std::sync::atomic::Ordering::Acquire) {
            return Err(denied("Original guarded launch was revoked"));
        }
        Ok(NativeGuardedLaunch {
            factory,
            network: GuardedNetwork::Opaque(Box::new(self)),
        })
    }
    pub fn port(&self) -> Result<u16> {
        self.listener
            .local_addr()
            .map(|a| a.port())
            .map_err(persistence)
    }
    /// One original native launch may take its local proxy URL. The URL and
    /// credential must stay in the private launch channel, never logs/receipts.
    /// Proxy configuration alone does not arm the listener or qualify routing.
    pub fn take_launch_proxy_url(&mut self) -> Result<Zeroizing<String>> {
        if self.configuration_taken || self.fenced || self.active {
            return Err(denied("Original proxy launch configuration is unavailable"));
        }
        self.configuration_taken = true;
        use base64::Engine;
        let encoded = self
            .credential
            .header_value()
            .strip_prefix("Basic ")
            .ok_or_else(|| denied("Proxy configuration is unavailable"))?;
        let decoded = Zeroizing::new(
            base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(persistence)?,
        );
        let text = std::str::from_utf8(&decoded).map_err(persistence)?;
        Ok(Zeroizing::new(format!(
            "http://{text}@127.0.0.1:{}",
            self.port()?
        )))
    }
    /// Irreversible fence. Closing transport cannot prove provider effect or
    /// billing outcome. Resolver ownership remains here until observed reaped.
    pub fn revoke(&mut self) {
        self.revoked
            .store(true, std::sync::atomic::Ordering::Release);
        self.fenced = true;
        self.active = false;
        for connection in &mut self.connections {
            let _ = connection.downstream.shutdown(std::net::Shutdown::Both);
            if let Some(upstream) = &connection.upstream {
                let _ = upstream.shutdown(std::net::Shutdown::Both);
            }
            if let Some(resolver) = &mut connection.resolver {
                resolver.cancel();
            }
            connection.phase = Phase::Closed;
        }
    }
    pub fn fenced(&self) -> bool {
        self.fenced
    }
    /// Cleanup can only poll already-cancelled original resolver owners. It
    /// cannot start DNS, refresh admission, reconnect or reopen any socket.
    pub fn poll_cleanup(&mut self) -> Result<bool> {
        if !self.fenced {
            return Err(denied("Egress cleanup requires a fenced owner"));
        }
        let mut reaped = true;
        for connection in &mut self.connections {
            if let Some(resolver) = &mut connection.resolver {
                reaped &= resolver.poll_cancelled()?;
            }
        }
        Ok(reaped)
    }
}
impl Drop for NativeEgressGate {
    fn drop(&mut self) {
        self.revoke();
    }
}

/// Every actual native IO operation enters the existing exact admission gate.
/// Persisted Claimed history is insufficient: this borrow requires its original
/// sealed transmission and exact, single-armed listener identity.
struct ActiveGuard<'a> {
    service: &'a CoordinatorService,
    session: &'a CoreSession,
    owners: &'a ConversationOwners<'a>,
    request: &'a ConversationSubmission,
    account: &'a str,
    transmission: &'a mut ConversationTransmission,
    gate: Uuid,
    deadline: Instant,
}
impl ActiveGuard<'_> {
    fn effect<T>(&mut self, effect: impl FnOnce() -> Result<T>) -> Result<T> {
        if Instant::now() >= self.deadline
            || self.transmission.write_uncertain
            || self
                .transmission
                .egress_revoked
                .as_ref()
                .is_none_or(|revoked| revoked.load(std::sync::atomic::Ordering::Acquire))
            || self.transmission.egress_owner != Some(self.gate)
            || self.transmission.dispatch_id != self.request.dispatch_id
            || self.transmission.core_instance != self.session.instance()
            || self.transmission.core_generation != self.session.generation()
        {
            return Err(denied("Original egress admission is unavailable"));
        }
        let uncertain = &mut self.transmission.write_uncertain;
        self.service.with_conversation_dispatch(
            self.session,
            self.owners,
            self.request,
            self.account,
            None,
            &self.transmission.frame,
            || {
                *uncertain = true;
                let result = effect();
                if result.is_ok() {
                    *uncertain = false;
                }
                result
            },
        )
    }
}

impl CoordinatorService {
    /// Arm once, only after the first dispatch permit produced a live token.
    /// No production caller can currently construct the startup activation seal.
    #[allow(clippy::too_many_arguments)]
    pub fn activate_conversation_egress(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        transmission: &mut ConversationTransmission,
        gate: &mut NativeEgressGate,
        activation: EgressActivation,
    ) -> Result<()> {
        if transmission.egress_owner.is_some()
            || transmission.write_uncertain
            || transmission.egress_unavailable()
            || gate.fenced
            || gate.active
            || !gate.configuration_taken
            || gate.id != activation.gate
            || gate.opened.elapsed() >= MAX_LIFETIME
            || transmission.dispatch_id != request.dispatch_id
            || transmission.core_instance != session.instance()
            || transmission.core_generation != session.generation()
        {
            return Err(denied("Original egress activation is unavailable"));
        }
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
                if activation.measurement.runtime() != &profile.runtime {
                    return Err(denied(
                        "Egress startup runtime differs from the admitted profile",
                    ));
                }
                // Consumption precedes all subsequent effects. Lost activation replies
                // cannot create another listener or rearm this one.
                *owner = Some(gate.id);
                *revoked = Some(std::sync::Arc::clone(&gate.revoked));
                gate.activation = Some(activation);
                gate.active = true;
                Ok(())
            },
        )
    }

    /// One bounded pass: one accept and at most one IO chunk per direction per
    /// connection. A failed guard or ambiguous operation fences every route.
    #[allow(clippy::too_many_arguments)]
    pub fn pump_conversation_egress(
        &self,
        session: &CoreSession,
        owners: &ConversationOwners<'_>,
        request: &ConversationSubmission,
        account: &str,
        transmission: &mut ConversationTransmission,
        gate: &mut NativeEgressGate,
    ) -> Result<()> {
        if !gate.active
            || gate.fenced
            || transmission.egress_unavailable()
            || gate.opened.elapsed() >= MAX_LIFETIME
            || gate.total_bytes >= MAX_TOTAL_BYTES
        {
            transmission.egress_uncertain = true;
            gate.revoke();
            return Err(denied("Egress owner is unavailable or expired"));
        }
        // Set before any IO: unwinding/lost replies cannot reconstruct an open
        // effect. Only a completely successful bounded pass clears this fence.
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
        let result = gate.pump(&mut guard);
        if result.is_err() {
            gate.revoke();
        } else {
            gate.fenced = false;
            guard.transmission.egress_uncertain = false;
        }
        result
    }
}

impl NativeEgressGate {
    fn pump(&mut self, guard: &mut ActiveGuard<'_>) -> Result<()> {
        // Even an idle pump must observe revocation before accepting anything.
        guard.effect(|| Ok(()))?;
        if self.accepted < MAX_CONNECTIONS {
            let accepted = guard.effect(|| match self.listener.accept() {
                Ok((stream, peer))
                    if peer.ip() == std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST) =>
                {
                    stream.set_nonblocking(true).map_err(persistence)?;
                    Ok(Some(stream))
                }
                Ok(_) => Err(denied("Proxy peer is outside its exact loopback boundary")),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
                Err(_) => Err(denied("Proxy accept failed")),
            })?;
            if let Some(downstream) = accepted {
                self.accepted += 1;
                self.connections.push(Connection {
                    downstream,
                    upstream: None,
                    expected_peer: None,
                    phase: Phase::Connect,
                    header: Zeroizing::new(vec![]),
                    hello: Some(protocol::ClientHello::default()),
                    to_upstream: Pending::default(),
                    to_downstream: Pending::default(),
                    resolver: None,
                    deadline: Instant::now() + HANDSHAKE_DEADLINE,
                });
            }
        }
        let activation = self
            .activation
            .as_ref()
            .ok_or_else(|| denied("Egress activation is missing"))?;
        for connection in &mut self.connections {
            if self.opened.elapsed() >= MAX_LIFETIME || self.total_bytes >= MAX_TOTAL_BYTES {
                return Err(denied("Egress finite limit reached"));
            }
            connection.pump(guard, &self.credential, activation, &mut self.total_bytes)?;
        }
        Ok(())
    }
}

fn read_chunk(stream: &mut TcpStream) -> Result<Option<Vec<u8>>> {
    let mut bytes = vec![0; CHUNK];
    match stream.read(&mut bytes) {
        Ok(0) => Err(denied("Egress peer closed")),
        Ok(count) => {
            bytes.truncate(count);
            Ok(Some(bytes))
        }
        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Ok(None),
        Err(_) => Err(denied("Egress read failed")),
    }
}
impl Connection {
    fn pump(
        &mut self,
        guard: &mut ActiveGuard<'_>,
        credential: &protocol::ProxyCredential,
        activation: &EgressActivation,
        total: &mut usize,
    ) -> Result<()> {
        if self.phase == Phase::Closed {
            return Ok(());
        }
        if self.phase != Phase::Relay && Instant::now() >= self.deadline {
            return Err(denied("Egress handshake deadline expired"));
        }
        match self.phase {
            Phase::Connect => {
                if let Some(bytes) = guard.effect(|| read_chunk(&mut self.downstream))? {
                    let bytes = Zeroizing::new(bytes);
                    if self.header.len().saturating_add(bytes.len()) > protocol::HEADER_LIMIT {
                        return Err(denied("CONNECT exceeds its bound"));
                    }
                    self.header.extend_from_slice(&bytes);
                    if protocol::connect(&self.header, credential)
                        .map_err(|_| denied("CONNECT refused"))?
                    {
                        self.header.zeroize();
                        self.to_downstream.set(CONNECT_REPLY.to_vec())?;
                        self.phase = Phase::Reply;
                    }
                }
            }
            Phase::Reply => {
                guard.effect(|| self.to_downstream.write(&mut self.downstream))?;
                if self.to_downstream.empty() {
                    self.phase = Phase::Hello;
                }
            }
            Phase::Hello => {
                if let Some(bytes) = guard.effect(|| read_chunk(&mut self.downstream))? {
                    let hello = self
                        .hello
                        .as_mut()
                        .ok_or_else(|| denied("TLS prefix is unavailable"))?;
                    if hello
                        .push(&bytes)
                        .map_err(|_| denied("TLS ClientHello refused"))?
                    {
                        self.to_upstream.set(
                            self.hello
                                .take()
                                .ok_or_else(|| denied("TLS prefix already consumed"))?
                                .take_wire()
                                .map_err(|_| denied("TLS prefix refused"))?,
                        )?;
                        // Claim before spawn. A failed call can only retain/cancel
                        // this resolver; there is no replacement launch path.
                        self.phase = Phase::Resolving;
                        self.resolver = Some(resolver::OwnedResolver::prepare(activation, guard)?);
                        guard.effect(|| {
                            self.resolver
                                .as_mut()
                                .ok_or_else(|| denied("Resolver claim lost"))?
                                .launch()
                        })?;
                    }
                }
            }
            Phase::Resolving => {
                if let Some(peer) = guard.effect(|| {
                    self.resolver
                        .as_mut()
                        .ok_or_else(|| denied("Resolver owner lost"))?
                        .poll()
                })? {
                    self.expected_peer = Some(peer);
                    self.phase = Phase::Connecting;
                    self.upstream = Some(guard.effect(|| socket::connect(peer))?);
                }
            }
            Phase::Connecting => {
                let peer = self
                    .expected_peer
                    .ok_or_else(|| denied("Pinned peer is missing"))?;
                let stream = self
                    .upstream
                    .as_ref()
                    .ok_or_else(|| denied("Original socket is missing"))?;
                if guard.effect(|| socket::connected(stream, peer))? {
                    self.phase = Phase::Relay;
                }
            }
            Phase::Relay => {
                let upstream = self
                    .upstream
                    .as_mut()
                    .ok_or_else(|| denied("Original socket is missing"))?;
                let peer = self
                    .expected_peer
                    .ok_or_else(|| denied("Pinned peer is missing"))?;
                guard.effect(|| {
                    socket::verify_peer(upstream, peer)?;
                    Ok(())
                })?;
                // Read only into an empty private buffer. Backpressure never
                // grows memory or overwrites a partially transmitted frame.
                if self.to_upstream.empty() {
                    if let Some(bytes) = guard.effect(|| read_chunk(&mut self.downstream))? {
                        self.to_upstream.set(bytes)?;
                    }
                }
                if self.to_downstream.empty() {
                    if let Some(bytes) = guard.effect(|| read_chunk(upstream))? {
                        self.to_downstream.set(bytes)?;
                    }
                }
                if self
                    .to_upstream
                    .bytes
                    .len()
                    .saturating_sub(self.to_upstream.offset)
                    .min(CHUNK)
                    .saturating_add(*total)
                    > MAX_TOTAL_BYTES
                {
                    return Err(denied("Egress byte ceiling reached"));
                }
                *total += guard.effect(|| self.to_upstream.write(upstream))?;
                if self
                    .to_downstream
                    .bytes
                    .len()
                    .saturating_sub(self.to_downstream.offset)
                    .min(CHUNK)
                    .saturating_add(*total)
                    > MAX_TOTAL_BYTES
                {
                    return Err(denied("Egress byte ceiling reached"));
                }
                *total += guard.effect(|| self.to_downstream.write(&mut self.downstream))?;
            }
            Phase::Closed => {}
        }
        Ok(())
    }
}
