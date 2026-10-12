//! Bounded bridge from one admitted native action to an already launched runner.
//!
//! This module performs no admission and never launches providers. Its caller
//! must hold current core authority while pumping, and queue a model turn only
//! through the durable dispatch claim. Observations are not validation evidence.
//! Public Rust APIs here are trusted-core integration primitives, never renderer
//! commands or deserializable capabilities. A caller-supplied write callback
//! does not create execution authority; the core must enforce its real gate.

use codeswitch_providers::session::{
    ApprovalReplyClaim, ApprovalReplyMetadata, ClaudeSession, CodexSession, InputReplyClaim,
    InputReplyMetadata, OutboundFrame, OutboundOperation, SessionAccess, SessionError,
    SessionEvent, SessionProfile, SupervisorReadReplyClaim, SupervisorReadReplyMetadata,
    SupervisorReadRequest, TurnBinding, TurnIntent, WorkerReadReplyClaim, WorkerReadReplyMetadata,
    WorkerReadRequest,
};
use codeswitch_providers::{JsonLineDecoder, MAX_FRAME_BYTES};
use codeswitch_runner::{
    ClientError, ClientPoll, OutputStream, RunnerBinding, RunnerClient, RunnerDirectoryIdentity,
    RunnerIoMode, RunnerLaunch, RunnerScope, TerminalObservation, MAX_IO_CHUNK_BYTES,
};
use std::collections::VecDeque;
use std::time::{Duration, Instant};
use thiserror::Error;
use uuid::Uuid;

const MAX_QUEUED_BYTES: usize = 1024 * 1024;
const MAX_DECODED_FRAMES: usize = 256;
const MAX_EVENTS_PER_FRAME: usize = 128;
const MAX_PUMP_EVENTS: usize = 256;
const PUMP_QUOTA: usize = 32;
const PUMP_BUDGET: Duration = Duration::from_millis(25);

#[derive(Debug)]
pub enum NativeProtocol {
    Codex(Box<CodexSession>),
    Claude(Box<ClaudeSession>),
}

impl From<CodexSession> for NativeProtocol {
    fn from(session: CodexSession) -> Self {
        Self::Codex(Box::new(session))
    }
}
impl From<ClaudeSession> for NativeProtocol {
    fn from(session: ClaudeSession) -> Self {
        Self::Claude(Box::new(session))
    }
}

impl NativeProtocol {
    fn claim_input_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<InputReplyClaim, SessionError> {
        match self {
            Self::Codex(s) => s.claim_input_reply(frame),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn validate_input_reply(&self, claim: &InputReplyClaim) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.validate_input_reply_write(claim),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn record_input_reply_written(&mut self, claim: InputReplyClaim) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.record_input_reply_written(claim),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn prepare_supervisor_read_reply(
        &mut self,
        request: &SupervisorReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, SessionError> {
        match self {
            Self::Codex(s) => s.prepare_supervisor_read_reply(request, text),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn claim_supervisor_read_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<SupervisorReadReplyClaim, SessionError> {
        match self {
            Self::Codex(s) => s.claim_supervisor_read_reply(frame),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn validate_supervisor_read_reply(
        &self,
        c: &SupervisorReadReplyClaim,
    ) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.validate_supervisor_read_reply_write(c),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn record_supervisor_read_reply_written(
        &mut self,
        c: SupervisorReadReplyClaim,
    ) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.record_supervisor_read_reply_written(c),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn prepare_worker_read_reply(
        &mut self,
        request: &WorkerReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, SessionError> {
        match self {
            Self::Codex(s) => s.prepare_worker_read_reply(request, text),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn claim_worker_read_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<WorkerReadReplyClaim, SessionError> {
        match self {
            Self::Codex(s) => s.claim_worker_read_reply(frame),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn validate_worker_read_reply(&self, c: &WorkerReadReplyClaim) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.validate_worker_read_reply_write(c),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn record_worker_read_reply_written(
        &mut self,
        c: WorkerReadReplyClaim,
    ) -> Result<(), SessionError> {
        match self {
            Self::Codex(s) => s.record_worker_read_reply_written(c),
            Self::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
    }
    fn start_turn(&mut self, intent: TurnIntent) -> Result<OutboundFrame, SessionError> {
        match self {
            Self::Codex(session) => session.start_turn(intent),
            Self::Claude(session) => session.start_turn(intent),
        }
    }
    fn receive(&mut self, bytes: &[u8]) -> Result<Vec<SessionEvent>, SessionError> {
        match self {
            Self::Codex(session) => session.receive(bytes),
            Self::Claude(session) => session.receive(bytes),
        }
    }
    fn fence(&mut self) {
        match self {
            Self::Codex(session) => session.fence(),
            Self::Claude(session) => session.fence(),
        }
    }
    fn active_binding(&self) -> Option<&TurnBinding> {
        match self {
            Self::Codex(session) => session.active_binding(),
            Self::Claude(session) => session.active_binding(),
        }
    }
    fn claim_approval_reply(
        &mut self,
        frame: &OutboundFrame,
    ) -> Result<ApprovalReplyClaim, SessionError> {
        match self {
            Self::Codex(session) => session.claim_approval_reply(frame),
            Self::Claude(_) => Err(SessionError::InvalidApproval),
        }
    }
    fn validate_approval_reply(&self, claim: &ApprovalReplyClaim) -> Result<(), SessionError> {
        match self {
            Self::Codex(session) => session.validate_approval_reply_write(claim, claim.frame()),
            Self::Claude(_) => Err(SessionError::InvalidApproval),
        }
    }
    fn record_approval_reply_written(
        &mut self,
        claim: ApprovalReplyClaim,
    ) -> Result<(), SessionError> {
        match self {
            Self::Codex(session) => session.record_claimed_approval_reply_written(claim),
            Self::Claude(_) => Err(SessionError::InvalidApproval),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum TransportError {
    #[error("native transport has no room for another frame")]
    Busy,
    #[error("native transport is fenced or finished")]
    Fenced,
    #[error("native frame does not match this runner's single prepared action")]
    BindingMismatch,
    #[error("native transport operation is invalid in the current state")]
    InvalidState,
    #[error("current core authority does not allow this native input write")]
    AuthorityRevoked,
    #[error("native transport exceeded a bounded queue")]
    Capacity,
    #[error("native provider framing or session protocol failed")]
    ProviderProtocol,
    #[error("native input was not fully acknowledged before transport ended")]
    IncompleteInput,
    #[error("native streamed output is incomplete")]
    IncompleteOutput,
    #[error("unsupported native server request requires stop and reconciliation")]
    UnsupportedRequest,
    #[error("runner input acknowledgment does not match its queued byte range")]
    InputAcknowledgment,
    #[error(transparent)]
    Runner(#[from] ClientError),
}

/// Observation assembled only after every exact chunk reached the child pipe.
/// It does not establish provider receipt, permission, understanding or success.
#[derive(Debug)]
pub struct FrameWritten {
    pub frame_id: Uuid,
    pub operation: OutboundOperation,
    pub binding: Option<TurnBinding>,
    pub wire_digest: String,
    pub input_digest: Option<String>,
    pub profile_digest: Option<String>,
    /// Reply correlation only. These receipts never advance StartTurn context
    /// Included and do not establish user approval or successful tool effects.
    /// Request details are untrusted and require redaction before persistence
    /// or display; the metadata itself is deliberately not serializable.
    pub approval_reply: Option<Box<ApprovalReplyMetadata>>,
    pub input_reply: Option<Box<InputReplyMetadata>>,
    pub worker_read_reply: Option<Box<WorkerReadReplyMetadata>>,
    pub byte_count: usize,
    pub first_control_sequence: u64,
    pub last_control_sequence: u64,
    pub last_result_sequence: u64,
}

#[derive(Debug)]
pub enum TransportEvent {
    Started {
        process_id: u32,
    },
    FrameWritten(FrameWritten),
    Session {
        source_sequence: u64,
        event: SessionEvent,
    },
    /// Bounded bytes only. Apply redaction before storage or display; never feed
    /// stderr into the provider JSON parser or interpret it as protocol evidence.
    Stderr {
        source_sequence: u64,
        bytes: Vec<u8>,
    },
    Fault(TransportError),
    Terminal(Box<TerminalObservation>),
}

#[derive(Debug)]
struct InputRange {
    control_sequence: u64,
    start: usize,
    end: usize,
}

#[derive(Debug)]
struct PendingFrame {
    frame_id: Uuid,
    operation: OutboundOperation,
    binding: Option<TurnBinding>,
    wire_digest: String,
    input_digest: Option<String>,
    profile_digest: Option<String>,
    profile: Option<SessionProfile>,
    approval_claim: Option<ApprovalReplyClaim>,
    read_claim: Option<SupervisorReadReplyClaim>,
    worker_read_claim: Option<WorkerReadReplyClaim>,
    input_claim: Option<InputReplyClaim>,
    bytes: Vec<u8>,
    sent: usize,
    acknowledged: usize,
    ranges: VecDeque<InputRange>,
    first_control_sequence: Option<u64>,
    last_control_sequence: Option<u64>,
}

/// Borrowed, immutable source facts for exactly one impending native input
/// chunk. This is inspection data, not an authorization token.
pub struct ChunkWrite<'a> {
    source: &'a RunnerLaunch,
    pending: &'a PendingFrame,
    end: usize,
}

impl ChunkWrite<'_> {
    pub fn source(&self) -> &RunnerLaunch {
        self.source
    }
    pub fn frame_id(&self) -> Uuid {
        self.pending.frame_id
    }
    pub fn operation(&self) -> OutboundOperation {
        self.pending.operation
    }
    pub fn binding(&self) -> Option<&TurnBinding> {
        self.pending.binding.as_ref()
    }
    pub fn wire_digest(&self) -> &str {
        &self.pending.wire_digest
    }
    pub fn input_digest(&self) -> Option<&str> {
        self.pending.input_digest.as_deref()
    }
    pub fn profile_digest(&self) -> Option<&str> {
        self.pending.profile_digest.as_deref()
    }
    pub fn profile(&self) -> Option<&SessionProfile> {
        self.pending.profile.as_ref()
    }
    /// Sealed reply request/profile/choice, distinct from startup input. The
    /// caller must independently validate the committed decision and authority.
    pub fn approval_reply(&self) -> Option<&ApprovalReplyMetadata> {
        self.pending
            .approval_claim
            .as_ref()?
            .frame()
            .approval_reply()
    }
    pub fn supervisor_read_reply(&self) -> Option<&SupervisorReadReplyMetadata> {
        self.pending
            .read_claim
            .as_ref()?
            .frame()
            .supervisor_read_reply()
    }
    pub fn worker_read_reply(&self) -> Option<&WorkerReadReplyMetadata> {
        self.pending
            .worker_read_claim
            .as_ref()?
            .frame()
            .worker_read_reply()
    }
    pub fn input_reply(&self) -> Option<&InputReplyMetadata> {
        self.pending.input_claim.as_ref()?.frame().input_reply()
    }
    pub fn offset(&self) -> usize {
        self.pending.sent
    }
    pub fn byte_count(&self) -> usize {
        self.end - self.pending.sent
    }
    pub fn bytes(&self) -> &[u8] {
        &self.pending.bytes[self.pending.sent..self.end]
    }
    pub fn frame_bytes(&self) -> &[u8] {
        &self.pending.bytes
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOutcome {
    WaitingForStart,
    /// Poll already-buffered provider frames before attempting approval input.
    /// This avoids writing ahead of a lifecycle message already read by core.
    WaitingForObservations,
    NoPendingBytes,
    /// Bytes reached the helper's private control pipe, not necessarily the
    /// native child. FrameWritten requires separate InputWritten observations.
    ControlSent {
        control_sequence: u64,
        offset: usize,
        byte_count: usize,
    },
    Backpressure,
}

pub struct NativeTransport {
    runner: RunnerClient,
    protocol: NativeProtocol,
    decoder: JsonLineDecoder,
    decoded: VecDeque<(u64, Vec<u8>)>,
    decoded_bytes: usize,
    pending: Option<PendingFrame>,
    prepared_turn: Option<String>,
    turn_queued: bool,
    started: bool,
    fenced: bool,
    finished: bool,
    fault_to_report: Option<TransportError>,
}

impl NativeTransport {
    /// Attach fresh protocol state before any runner polling or control. Launch
    /// configuration/qualification and physical workspace checks belong to core.
    pub fn attach(runner: RunnerClient, protocol: NativeProtocol) -> Result<Self, TransportError> {
        Self::attach_retained(runner, protocol).map_err(|(error, _original_owner)| error)
    }

    /// Returns the same runner on rejection; no history reconstruction or second
    /// launch can substitute for retaining this original process owner.
    pub fn attach_retained(
        runner: RunnerClient,
        protocol: NativeProtocol,
    ) -> Result<Self, (TransportError, Box<RunnerClient>)> {
        if protocol.active_binding().is_some() || !runner.is_fresh_transport() {
            return Err((TransportError::InvalidState, Box::new(runner)));
        }
        // Only these model-action purposes may attach. New non-model purposes
        // remain excluded even if they later acquire different identity fields.
        let identity_valid = match runner.binding().scope {
            RunnerScope::ProjectWriter { .. } | RunnerScope::Supervisor { .. } => {
                !runner.binding().run_id.is_nil()
                    && !runner.binding().action_id.is_nil()
                    && !runner.binding().dispatch_id.is_nil()
            }
            RunnerScope::LearningReview {
                project_id,
                job_id,
                attempt_id,
            } => {
                !project_id.is_nil()
                    && !job_id.is_nil()
                    && !attempt_id.is_nil()
                    && job_id != attempt_id
                    && runner.binding().run_id.is_nil()
                    && runner.binding().action_id.is_nil()
                    && runner.binding().dispatch_id.is_nil()
            }
            _ => false,
        };
        if !identity_valid
            || runner.launch_spec().policy.io_mode != RunnerIoMode::Duplex
            || !runner.launch_spec().command.working_directory.is_absolute()
        {
            return Err((TransportError::InvalidState, Box::new(runner)));
        }
        Ok(Self {
            runner,
            protocol,
            decoder: JsonLineDecoder::default(),
            decoded: VecDeque::new(),
            decoded_bytes: 0,
            pending: None,
            prepared_turn: None,
            turn_queued: false,
            started: false,
            fenced: false,
            finished: false,
            fault_to_report: None,
        })
    }

    pub fn binding(&self) -> &RunnerBinding {
        self.runner.binding()
    }
    pub fn launch_spec(&self) -> &RunnerLaunch {
        self.runner.launch_spec()
    }
    /// Conservative launch-time bound; polling cannot extend approval waits.
    pub fn remaining_runtime(&self) -> Duration {
        self.runner.remaining_runtime()
    }
    /// Observation for same-owner arbitration only. Occupied ticks are not a
    /// new selection opportunity and must not advance control-lane priority.
    pub(crate) fn pending_operation(&self) -> Option<OutboundOperation> {
        self.pending.as_ref().map(|frame| frame.operation)
    }
    pub fn directory_identity(&self) -> Option<&RunnerDirectoryIdentity> {
        self.runner.directory_identity()
    }
    /// Current protocol correlation only; a session identifier grants no turn
    /// authority and cannot prove provider receipt or completion.
    pub fn native_session_id(&self) -> Option<&str> {
        match &self.protocol {
            NativeProtocol::Codex(session) => session.native_session_id(),
            NativeProtocol::Claude(session) => Some(session.native_session_id()),
        }
    }

    /// Only the trusted dispatcher constructs typed handshake/approval controls.
    /// No generic RPC construction or arbitrary byte-send method is exposed.
    pub fn protocol_mut(&mut self) -> Result<&mut NativeProtocol, TransportError> {
        self.healthy()?;
        Ok(&mut self.protocol)
    }

    /// Correlation preparation only, never admission. The returned sealed frame
    /// must pass the core's fresh durable claim before queue_turn is called.
    pub fn prepare_turn(&mut self, intent: TurnIntent) -> Result<OutboundFrame, TransportError> {
        self.healthy()?;
        if self.prepared_turn.is_some() || !matches_runner(intent.binding(), self.runner.binding())
        {
            return self.reject(TransportError::BindingMismatch);
        }
        let frame = match self.protocol.start_turn(intent) {
            Ok(frame) => frame,
            Err(_) => return self.reject(TransportError::ProviderProtocol),
        };
        let profile = frame.profile().ok_or(TransportError::BindingMismatch)?;
        if profile.has_learning_review_v1()
            != matches!(
                self.runner.binding().scope,
                RunnerScope::LearningReview { .. }
            )
            || profile.cwd() != self.runner.launch_spec().command.working_directory
            || (profile.has_supervisor_reads_v1()
                && !matches!(self.runner.binding().scope, RunnerScope::Supervisor { .. }))
            || (profile.has_worker_context_reads_v1()
                && !matches!(
                    self.runner.binding().scope,
                    RunnerScope::ProjectWriter { .. }
                ))
            || (matches!(self.runner.binding().scope, RunnerScope::Supervisor { .. })
                && profile.access() != SessionAccess::ReadOnly)
        {
            return self.reject(TransportError::BindingMismatch);
        }
        self.prepared_turn = Some(frame.digest());
        Ok(frame)
    }

    /// Core-only submission boundary. Copy the exact already-admitted frame.
    /// Busy means no bytes were queued; a successful call cannot be repeated.
    pub fn queue_turn(&mut self, frame: &OutboundFrame) -> Result<(), TransportError> {
        self.healthy()?;
        if frame.operation() != OutboundOperation::StartTurn
            || self.turn_queued
            || self.prepared_turn.as_deref() != Some(frame.digest().as_str())
            || !frame
                .binding()
                .is_some_and(|binding| matches_runner(binding, self.runner.binding()))
        {
            return self.reject(TransportError::BindingMismatch);
        }
        self.queue(frame, None, None, None, None)?;
        self.turn_queued = true;
        Ok(())
    }

    /// Prepare a typed reply only on this original supervisor protocol instance.
    /// Core still supplies the authenticated read and gates each input chunk.
    pub fn prepare_supervisor_read_reply(
        &mut self,
        request: &SupervisorReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, TransportError> {
        self.healthy()?;
        if !self.turn_queued
            || !matches!(self.runner.binding().scope, RunnerScope::Supervisor { .. })
        {
            return self.reject(TransportError::BindingMismatch);
        }
        self.protocol
            .prepare_supervisor_read_reply(request, text)
            .map_err(|_| TransportError::ProviderProtocol)
    }
    /// Prepare a typed reply only on this original worker protocol instance.
    /// Core still supplies the authenticated read and gates each input chunk.
    pub fn prepare_worker_read_reply(
        &mut self,
        request: &WorkerReadRequest,
        text: &str,
    ) -> Result<OutboundFrame, TransportError> {
        self.healthy()?;
        if !self.turn_queued
            || !matches!(
                self.runner.binding().scope,
                RunnerScope::ProjectWriter { .. }
            )
        {
            return self.reject(TransportError::BindingMismatch);
        }
        self.protocol
            .prepare_worker_read_reply(request, text)
            .map_err(|_| TransportError::ProviderProtocol)
    }
    pub fn validate_worker_read_request_current(
        &self,
        request: &WorkerReadRequest,
    ) -> Result<(), TransportError> {
        self.healthy()?;
        match &self.protocol {
            NativeProtocol::Codex(session) => session.validate_worker_read_request_current(request),
            NativeProtocol::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
        .map_err(|_| TransportError::ProviderProtocol)
    }
    pub fn validate_worker_read_reply_current(
        &self,
        frame: &OutboundFrame,
    ) -> Result<(), TransportError> {
        self.healthy()?;
        match &self.protocol {
            NativeProtocol::Codex(session) => session.validate_worker_read_reply_current(frame),
            NativeProtocol::Claude(_) => Err(SessionError::UnsupportedProfile),
        }
        .map_err(|_| TransportError::ProviderProtocol)
    }
    /// Handshake and already-authorized approval/cancel controls are distinct
    /// from model input. A StartTurn can never enter through this path. An
    /// approval reply retains a single local protocol claim only after capacity
    /// is available. Busy never creates a claim; an as-yet-unqueued frame stays
    /// safely retryable. A previously queued reply cannot gain a second claim.
    pub fn queue_control(&mut self, frame: &OutboundFrame) -> Result<(), TransportError> {
        self.healthy()?;
        if frame.operation() == OutboundOperation::StartTurn
            || frame
                .binding()
                .is_some_and(|binding| !matches_runner(binding, self.runner.binding()))
        {
            return self.reject(TransportError::BindingMismatch);
        }
        self.check_queue_capacity(frame)?;
        let claim = if frame.operation() == OutboundOperation::ApprovalReply {
            if !self.turn_queued || !self.decoded.is_empty() {
                // A buffered lifecycle event must be processed before claiming.
                if self.turn_queued {
                    return Err(TransportError::Busy);
                }
                return self.reject(TransportError::InvalidState);
            }
            match self.protocol.claim_approval_reply(frame) {
                Ok(claim) => Some(claim),
                Err(_) => return self.reject(TransportError::ProviderProtocol),
            }
        } else {
            None
        };
        let read_claim = if frame.operation() == OutboundOperation::SupervisorReadReply {
            if !self.turn_queued
                || !matches!(self.runner.binding().scope, RunnerScope::Supervisor { .. })
            {
                return self.reject(TransportError::BindingMismatch);
            }
            if !self.decoded.is_empty() {
                return Err(TransportError::Busy);
            }
            Some(
                self.protocol
                    .claim_supervisor_read_reply(frame)
                    .map_err(|_| TransportError::ProviderProtocol)?,
            )
        } else {
            None
        };
        let worker_read_claim = if frame.operation() == OutboundOperation::WorkerReadReply {
            if !self.turn_queued
                || !matches!(
                    self.runner.binding().scope,
                    RunnerScope::ProjectWriter { .. }
                )
            {
                return self.reject(TransportError::BindingMismatch);
            }
            if !self.decoded.is_empty() {
                return Err(TransportError::Busy);
            }
            Some(
                self.protocol
                    .claim_worker_read_reply(frame)
                    .map_err(|_| TransportError::ProviderProtocol)?,
            )
        } else {
            None
        };
        let input_claim = if frame.operation() == OutboundOperation::InputReply {
            if !self.turn_queued
                || !matches!(
                    self.runner.binding().scope,
                    RunnerScope::ProjectWriter { .. }
                )
            {
                return self.reject(TransportError::BindingMismatch);
            }
            if !self.decoded.is_empty() {
                return Err(TransportError::Busy);
            }
            match self.protocol.claim_input_reply(frame) {
                Ok(claim) => Some(claim),
                Err(_) => return self.reject(TransportError::ProviderProtocol),
            }
        } else {
            None
        };
        self.queue(frame, claim, read_claim, worker_read_claim, input_claim)
    }

    fn check_queue_capacity(&mut self, frame: &OutboundFrame) -> Result<(), TransportError> {
        if self.pending.is_some() {
            return Err(TransportError::Busy);
        }
        if frame.bytes().is_empty() || frame.bytes().len() > MAX_QUEUED_BYTES {
            return self.reject(TransportError::Capacity);
        }
        Ok(())
    }

    fn queue(
        &mut self,
        frame: &OutboundFrame,
        approval_claim: Option<ApprovalReplyClaim>,
        read_claim: Option<SupervisorReadReplyClaim>,
        worker_read_claim: Option<WorkerReadReplyClaim>,
        input_claim: Option<InputReplyClaim>,
    ) -> Result<(), TransportError> {
        self.check_queue_capacity(frame)?;
        self.pending = Some(PendingFrame {
            frame_id: Uuid::new_v4(),
            operation: frame.operation(),
            binding: frame.binding().cloned(),
            wire_digest: frame.digest(),
            input_digest: frame.input_digest().map(str::to_owned),
            profile_digest: frame.profile_digest().map(str::to_owned),
            profile: frame.profile().cloned(),
            approval_claim,
            read_claim,
            worker_read_claim,
            input_claim,
            bytes: frame.bytes().to_vec(),
            sent: 0,
            acknowledged: 0,
            ranges: VecDeque::new(),
            first_control_sequence: None,
            last_control_sequence: None,
        });
        Ok(())
    }

    /// Negative stop after one restricted reviewer response. Unlike ordinary
    /// cancellation, keep parsing every already buffered and subsequent frame
    /// until the original child closes. A late tool request, malformed tail or
    /// incomplete frame remains visible to the reviewer reducer as uncertainty.
    /// This neither admits input nor settles the original process resources.
    pub fn finish_reviewer_output(&mut self) -> Result<(), TransportError> {
        self.healthy()?;
        if !matches!(
            self.runner.binding().scope,
            RunnerScope::LearningReview { .. }
        ) || self.pending.is_some()
            || !self.turn_queued
        {
            return self.reject(TransportError::BindingMismatch);
        }
        match self.runner.cancel().map_err(TransportError::Runner) {
            Ok(()) => Ok(()),
            Err(error) => self.reject(error),
        }
    }

    /// Stop only. It neither completes the action nor releases its writer.
    /// Continue pumping to obtain the actual terminal observation when available.
    pub fn cancel(&mut self) -> Result<(), TransportError> {
        if self.finished {
            return Err(TransportError::Fenced);
        }
        self.protocol.fence();
        self.fenced = true;
        self.decoded.clear();
        self.decoded_bytes = 0;
        let result = self.runner.cancel().map_err(TransportError::Runner);
        if let Err(error) = result {
            // RunnerClient closes its channel on cancellation failure. Retain
            // that original error rather than replacing it with Closed on a
            // later poll. No terminal or quiescence observation is implied.
            self.fault_to_report.get_or_insert(error);
            self.finished = true;
        }
        result
    }

    /// Drain bounded observations without sending queued native input. Runner
    /// heartbeats and stop controls may still be serviced. The caller must keep
    /// current execution authority or cancel; no database lock belongs here.
    pub fn poll(&mut self) -> Vec<TransportEvent> {
        let mut events = Vec::new();
        if let Some(fault) = self.fault_to_report.take() {
            events.push(TransportEvent::Fault(fault));
        }
        if self.finished {
            return events;
        }
        let deadline = Instant::now() + PUMP_BUDGET;
        for _ in 0..PUMP_QUOTA {
            if events.len() > MAX_PUMP_EVENTS - MAX_EVENTS_PER_FRAME - 2 {
                break;
            }
            if !self.fenced && !self.decoded.is_empty() {
                if let Err(error) = self.decode_one(&mut events) {
                    self.fail(error);
                }
            } else {
                let remaining = deadline.saturating_duration_since(Instant::now());
                match self.runner.poll(remaining.min(PUMP_BUDGET)) {
                    Ok(ClientPoll::Pending) => break,
                    Ok(event) => {
                        if let Err(error) = self.observe(event, &mut events) {
                            self.fail(error);
                        }
                    }
                    Err(error) => {
                        self.fail(TransportError::Runner(error));
                        // Client failures close its channel; there may be no
                        // terminal observation. Core must reconcile unknown effects.
                        self.finished = true;
                    }
                }
            }
            if self.finished || Instant::now() >= deadline {
                break;
            }
        }
        if let Some(fault) = self.fault_to_report.take() {
            events.push(TransportEvent::Fault(fault));
        }
        events
    }

    fn healthy(&self) -> Result<(), TransportError> {
        if self.fenced || self.finished {
            Err(TransportError::Fenced)
        } else {
            Ok(())
        }
    }
    fn reject<T>(&mut self, error: TransportError) -> Result<T, TransportError> {
        self.fail(error);
        Err(error)
    }
    fn fail(&mut self, error: TransportError) {
        // Fencing forbids additional input; it must not suppress evidence that
        // the stopped runner subsequently failed to provide a terminal result.
        // Preserve an earlier pending fault until the caller has observed it.
        self.fault_to_report.get_or_insert(error);
        if !self.fenced {
            self.fenced = true;
            self.protocol.fence();
            self.decoded.clear();
            self.decoded_bytes = 0;
            // Keep pending byte ranges to explain any subsequent receipts or
            // terminal. No pending bytes are sent after this point.
            let _ = self.runner.cancel();
        }
    }

    /// Attempt exactly one native-input chunk under a caller-supplied authority
    /// guard. Returning a guard is not admission performed by this module. Core
    /// must check the actual launch, operation, exact frame and current bindings.
    /// Release database/connection locks before returning G. G may retain the
    /// dispatch serialization lease through this single bounded runner write;
    /// provider-response polling always happens outside it.
    pub fn write_next_chunk<G>(
        &mut self,
        authorize: impl FnOnce(&ChunkWrite<'_>) -> Result<G, TransportError>,
    ) -> Result<WriteOutcome, TransportError> {
        self.healthy()?;
        if !self.started {
            return Ok(WriteOutcome::WaitingForStart);
        }
        let Some(pending) = self.pending.as_ref() else {
            return Ok(WriteOutcome::NoPendingBytes);
        };
        if pending.sent == pending.bytes.len() {
            return Ok(WriteOutcome::NoPendingBytes);
        }
        if let Some(claim) = &pending.read_claim {
            if !self.decoded.is_empty() {
                return Ok(WriteOutcome::WaitingForObservations);
            }
            if self.protocol.validate_supervisor_read_reply(claim).is_err() {
                return self.reject(TransportError::ProviderProtocol);
            }
        }
        if let Some(claim) = &pending.worker_read_claim {
            if !self.decoded.is_empty() {
                return Ok(WriteOutcome::WaitingForObservations);
            }
            if self.protocol.validate_worker_read_reply(claim).is_err() {
                return self.reject(TransportError::ProviderProtocol);
            }
        }
        if let Some(claim) = &pending.approval_claim {
            if !self.decoded.is_empty() {
                return Ok(WriteOutcome::WaitingForObservations);
            }
            if self.protocol.validate_approval_reply(claim).is_err() {
                return self.reject(TransportError::ProviderProtocol);
            }
        }
        if let Some(claim) = &pending.input_claim {
            if !self.decoded.is_empty() {
                return Ok(WriteOutcome::WaitingForObservations);
            }
            if self.protocol.validate_input_reply(claim).is_err() {
                return self.reject(TransportError::ProviderProtocol);
            }
        }
        let end = pending
            .sent
            .saturating_add(MAX_IO_CHUNK_BYTES)
            .min(pending.bytes.len());
        let inspection = ChunkWrite {
            source: self.runner.launch_spec(),
            pending,
            end,
        };
        let guard = match authorize(&inspection) {
            Ok(guard) => guard,
            Err(error) => return self.reject(error),
        };
        let result = self.runner.write_input(&pending.bytes[pending.sent..end]);
        drop(guard);
        match result {
            Ok(control_sequence) => {
                let pending = self.pending.as_mut().expect("checked");
                let start = pending.sent;
                pending
                    .first_control_sequence
                    .get_or_insert(control_sequence);
                pending.last_control_sequence = Some(control_sequence);
                pending.ranges.push_back(InputRange {
                    control_sequence,
                    start,
                    end,
                });
                pending.sent = end;
                Ok(WriteOutcome::ControlSent {
                    control_sequence,
                    offset: start,
                    byte_count: end - start,
                })
            }
            // No bytes were sent for this refusal. Any retry re-enters the
            // authority callback at the same cursor; accepted chunks never do.
            Err(ClientError::InputBackpressure) => Ok(WriteOutcome::Backpressure),
            Err(error) => self.reject(TransportError::Runner(error)),
        }
    }

    fn observe(
        &mut self,
        event: ClientPoll,
        events: &mut Vec<TransportEvent>,
    ) -> Result<(), TransportError> {
        match event {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => {
                self.started = true;
                events.push(TransportEvent::Started { process_id });
            }
            ClientPoll::Output {
                sequence,
                stream: OutputStream::Stderr,
                bytes,
            } => {
                events.push(TransportEvent::Stderr {
                    source_sequence: sequence,
                    bytes,
                });
            }
            ClientPoll::Output {
                sequence,
                stream: OutputStream::Stdout,
                bytes,
            } => {
                if !self.fenced {
                    let frames = self
                        .decoder
                        .push(&bytes)
                        .map_err(|_| TransportError::ProviderProtocol)?;
                    for frame in frames {
                        if self.decoded.len() >= MAX_DECODED_FRAMES
                            || self.decoded_bytes.saturating_add(frame.len()) > MAX_FRAME_BYTES
                        {
                            return Err(TransportError::Capacity);
                        }
                        self.decoded_bytes += frame.len();
                        self.decoded.push_back((sequence, frame));
                    }
                }
            }
            ClientPoll::InputWritten {
                sequence,
                control_sequence,
                byte_count,
            } => {
                let pending = self
                    .pending
                    .as_mut()
                    .ok_or(TransportError::InputAcknowledgment)?;
                let expected = pending
                    .ranges
                    .pop_front()
                    .ok_or(TransportError::InputAcknowledgment)?;
                if expected.control_sequence != control_sequence
                    || expected.end - expected.start != byte_count
                    || expected.start != pending.acknowledged
                {
                    return Err(TransportError::InputAcknowledgment);
                }
                pending.acknowledged = expected.end;
                if pending.acknowledged == pending.bytes.len() {
                    let complete = self.pending.take().expect("checked");
                    if let Some(claim) = complete.read_claim {
                        self.protocol
                            .record_supervisor_read_reply_written(claim)
                            .map_err(|_| TransportError::ProviderProtocol)?;
                    }
                    let worker_read_reply = if let Some(claim) = complete.worker_read_claim {
                        let metadata = claim.frame().worker_read_reply().cloned().map(Box::new);
                        self.protocol
                            .record_worker_read_reply_written(claim)
                            .map_err(|_| TransportError::ProviderProtocol)?;
                        metadata
                    } else {
                        None
                    };
                    let approval_reply = if let Some(claim) = complete.approval_claim {
                        let metadata = claim.frame().approval_reply().cloned().map(Box::new);
                        self.protocol
                            .record_approval_reply_written(claim)
                            .map_err(|_| TransportError::ProviderProtocol)?;
                        metadata
                    } else {
                        None
                    };
                    let input_reply = if let Some(claim) = complete.input_claim {
                        let metadata = claim.frame().input_reply().cloned().map(Box::new);
                        self.protocol
                            .record_input_reply_written(claim)
                            .map_err(|_| TransportError::ProviderProtocol)?;
                        metadata
                    } else {
                        None
                    };
                    events.push(TransportEvent::FrameWritten(FrameWritten {
                        frame_id: complete.frame_id,
                        operation: complete.operation,
                        binding: complete.binding,
                        wire_digest: complete.wire_digest,
                        input_digest: complete.input_digest,
                        profile_digest: complete.profile_digest,
                        approval_reply,
                        input_reply,
                        worker_read_reply,
                        byte_count: complete.bytes.len(),
                        first_control_sequence: complete
                            .first_control_sequence
                            .expect("acknowledged chunk"),
                        last_control_sequence: complete
                            .last_control_sequence
                            .expect("acknowledged chunk"),
                        last_result_sequence: sequence,
                    }));
                }
            }
            ClientPoll::InputClosed { .. } => return Err(TransportError::InputAcknowledgment),
            ClientPoll::Terminal(terminal) => {
                let framing = std::mem::take(&mut self.decoder).finish();
                let failure = if self.pending.is_some() {
                    Some(TransportError::IncompleteInput)
                } else if framing.is_err() {
                    Some(TransportError::ProviderProtocol)
                } else if !terminal
                    .stream
                    .as_ref()
                    .is_some_and(|stream| stream.complete)
                {
                    Some(TransportError::IncompleteOutput)
                } else {
                    None
                };
                self.finished = true;
                if let Some(error) = failure {
                    if !self.fenced {
                        self.fail(error);
                    }
                }
                events.push(TransportEvent::Terminal(terminal));
            }
        }
        Ok(())
    }

    fn decode_one(&mut self, events: &mut Vec<TransportEvent>) -> Result<(), TransportError> {
        let (source_sequence, frame) = self.decoded.pop_front().expect("checked");
        self.decoded_bytes -= frame.len();
        let normalized = self
            .protocol
            .receive(&frame)
            .map_err(|_| TransportError::ProviderProtocol)?;
        if normalized.len() > MAX_EVENTS_PER_FRAME {
            return Err(TransportError::Capacity);
        }
        for event in normalized {
            let unsupported = matches!(&event,SessionEvent::Unsupported { event_type,request_id }
                if request_id.is_some() || event_type=="control_request" || event_type=="control_response");
            let failed = matches!(&event, SessionEvent::RequestFailed { .. });
            events.push(TransportEvent::Session {
                source_sequence,
                event,
            });
            if unsupported {
                return Err(TransportError::UnsupportedRequest);
            }
            if failed {
                return Err(TransportError::ProviderProtocol);
            }
        }
        Ok(())
    }
}

fn matches_runner(binding: &TurnBinding, runner: &RunnerBinding) -> bool {
    let (run, action, dispatch) = match runner.scope {
        // Session correlation slots only: there is no execution run or writer.
        RunnerScope::LearningReview {
            job_id, attempt_id, ..
        } => (Uuid::nil(), job_id, attempt_id),
        _ => (runner.run_id, runner.action_id, runner.dispatch_id),
    };
    binding.core_instance == runner.core_instance.to_string()
        && binding.core_generation == runner.core_generation
        && binding.run_id == run.to_string()
        && binding.action_id == action.to_string()
        && binding.dispatch_id == dispatch.to_string()
        && binding.authority_digest == runner.authority_digest
}
