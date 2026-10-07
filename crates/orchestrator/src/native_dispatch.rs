//! Core-only bridge for one managed worker turn. The transport must have been
//! launched/initialized under a separately qualified profile. This module
//! connects admission to real writes and durable observations; it cannot qualify
//! an executable, validate code or release a writer. Default submission blocks
//! approvals; explicit trusted opt-in routes User decisions through tool_approvals.
use crate::{
    admission::{AdmissionSubject, AdmitRequest, ManagedWorkerAdmission},
    context_delivery::{
        ContextDeliveryObservation, ContextDeliveryService, ContextDeliveryState,
        ContextDeliveryTarget, DeliveryEvidenceKind, ObserveContextCommand,
    },
    execution::{
        ActionTarget, CoreSession, ExecutionActionState, ExecutionAuthority, ExecutionCommand,
        ExecutionOperation,
    },
    native_transport::{NativeTransport, TransportError, TransportEvent},
    Error, Result,
};
use codeswitch_providers::session::{OutboundFrame, OutboundOperation, SessionEvent, TurnBinding};
use codeswitch_providers::{EventBody, TurnStatus};
use codeswitch_runner::{RunnerBinding, RunnerScope, TerminalObservation};
use codeswitch_storage::{redact_value, NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use uuid::Uuid;

#[path = "native_dispatch_approvals.rs"]
mod approvals;
#[path = "worker_input.rs"]
pub mod input;
#[path = "native_dispatch_input.rs"]
mod input_controller;
#[path = "native_dispatch_questions.rs"]
pub(crate) mod questions;
#[path = "native_dispatch_reads.rs"]
mod read_controller;
pub use approvals::UserApprovalOptions;

#[path = "native_dispatch_inventory.rs"]
mod inventory;
#[cfg(test)]
#[path = "native_dispatch_inventory_tests.rs"]
mod inventory_tests;

const MAX_PENDING_OBSERVATIONS: usize = 256;

/// Private retention only. Reserve enough capacity for a full bounded transport
/// batch before polling, so partial batches never silently discard later facts.
#[derive(Default)]
pub(crate) struct RetainedNativeObservations {
    events: Vec<TransportEvent>,
}
impl RetainedNativeObservations {
    pub(crate) fn can_poll(&self) -> bool {
        self.events.len() <= MAX_PENDING_OBSERVATIONS
    }
    fn append_batch(&mut self, events: Vec<TransportEvent>) {
        debug_assert!(self.can_poll() && events.len() <= MAX_PENDING_OBSERVATIONS);
        self.events.extend(events);
    }
    pub(crate) fn poll(&mut self, transport: &mut NativeTransport) {
        if self.can_poll() {
            self.append_batch(transport.poll());
        }
    }
    pub(crate) fn terminal_observed(&self) -> bool {
        self.events
            .iter()
            .any(|e| matches!(e, TransportEvent::Terminal(_)))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeDispatchRecord {
    pub revision: u64,
    #[serde(default)]
    pub last_observation_digest: String,
    pub project_id: String,
    pub binding: RunnerBinding,
    pub wire_digest: String,
    pub input_digest: String,
    pub launch_digest: String,
    pub input_written: bool,
    pub provider_accepted: bool,
    pub input_echoed: bool,
    pub native_session_id: Option<String>,
    pub native_turn_id: Option<String>,
    pub provider_status: Option<TurnStatus>,
    pub stop_requested: bool,
    pub fault: Option<String>,
    pub approval_request: Option<Value>,
    pub terminal: Option<TerminalObservation>,
    /// Provider completion/exit never validates external effects.
    pub effects: String,
}

/// Owns both the live workspace borrow and the one-action transport. There is
/// intentionally no Deserialize/resume-from-record constructor. After a crash,
/// retained records are evidence for reconciliation, never replay instructions.
pub struct ManagedNativeTurn<'store, 'workspace, 'session> {
    origin: inventory::Origin,
    admission: ManagedWorkerAdmission<'store, 'workspace>,
    session: &'session CoreSession,
    transport: NativeTransport,
    record: NativeDispatchRecord,
    target: ContextDeliveryTarget,
    input: String,
    frame_binding: TurnBinding,
    pending_events: VecDeque<TransportEvent>,
    pending_commit: Option<PendingCommit>,
    context_sync_pending: bool,
    unknown_pending: bool,
    stopping: bool,
    stop_notice: Option<StopNotice>,
    stop_started: Option<std::time::Instant>,
    approvals: Option<approvals::ApprovalController>,
    inputs: input_controller::InputController,
    reads: Option<read_controller::ReadController<'store, 'session>>,
    #[cfg(feature = "fixture-dispatch")]
    fixture_failure: Option<(String, FixtureDispatchFailure)>,
}

/// Original submission resources survive errors; this is never reconstructed
/// from a dispatch record and exposes no retry or execution operation.
pub(crate) struct NativeSubmission<'store, 'workspace, 'session> {
    parts: Option<NativeSubmissionParts<'store, 'workspace, 'session>>,
    pub(crate) turn: Option<ManagedNativeTurn<'store, 'workspace, 'session>>,
    pending_initial: Option<PendingCommit>,
    attempted: bool,
    acknowledgment_uncertain: bool,
    stopped_at: Option<std::time::Instant>,
    retained_events: RetainedNativeObservations,
    #[cfg(feature = "fixture-dispatch")]
    pub(crate) fixture_failure: Option<FixtureDispatchFailure>,
}
struct NativeSubmissionParts<'store, 'workspace, 'session> {
    admission: ManagedWorkerAdmission<'store, 'workspace>,
    session: &'session CoreSession,
    request: AdmitRequest,
    frame: OutboundFrame,
    transport: NativeTransport,
}
impl<'store, 'workspace, 'session> NativeSubmission<'store, 'workspace, 'session> {
    pub(crate) fn new(
        admission: ManagedWorkerAdmission<'store, 'workspace>,
        session: &'session CoreSession,
        request: AdmitRequest,
        frame: OutboundFrame,
        transport: NativeTransport,
    ) -> Self {
        Self {
            parts: Some(NativeSubmissionParts {
                admission,
                session,
                request,
                frame,
                transport,
            }),
            turn: None,
            pending_initial: None,
            attempted: false,
            acknowledgment_uncertain: false,
            stopped_at: None,
            retained_events: RetainedNativeObservations::default(),
            #[cfg(feature = "fixture-dispatch")]
            fixture_failure: None,
        }
    }
    pub(crate) fn submit(&mut self) -> Result<()> {
        if self.attempted {
            return Err(denied("A retained submission cannot be replayed"));
        }
        self.attempted = true;
        let result = self.submit_inner();
        self.acknowledgment_uncertain = matches!(result, Err(Error::Persistence(_)));
        result
    }
    fn submit_inner(&mut self) -> Result<()> {
        let NativeSubmissionParts {
            admission,
            session,
            request,
            frame,
            transport,
        } = self.parts.as_mut().expect("original submission parts");
        let AdmissionSubject::Worker {
            run_id,
            action_id,
            generation,
        } = request.subject
        else {
            return Err(denied("A managed native turn requires a worker action"));
        };
        let binding = transport.binding().clone();
        let context = ContextDeliveryService::new(admission.store())
            .snapshot(run_id, action_id)?
            .ok_or_else(|| denied("Startup context is missing"))?;
        let physical = &context.record.binding.physical_workspace;
        let directory = transport
            .directory_identity()
            .ok_or_else(|| denied("Managed worker launch requires an inherited directory"))?;
        if binding.core_instance != session.instance()
            || binding.core_generation != session.generation()
            || binding.run_id != run_id
            || binding.action_id != action_id
            || binding.dispatch_id != request.dispatch_id
            || binding.scope != (RunnerScope::ProjectWriter { generation })
            || binding.runner_instance != context.record.binding.execution.runner_instance
            || directory.device != physical.identity.device
            || directory.inode != physical.identity.inode
            || directory.created_ns != physical.identity.created_ns
            || transport.launch_spec().command.working_directory != physical.canonical_path
            || context.recovery_required
        {
            return Err(denied(
                "Native runner does not match the current held worker scope",
            ));
        }
        let frame_binding = frame
            .binding()
            .cloned()
            .ok_or_else(|| denied("A sealed worker turn is required"))?;
        let input_digest = frame
            .input_digest()
            .ok_or_else(|| denied("Sealed input digest is missing"))?
            .to_owned();
        let target = ContextDeliveryTarget {
            run_id,
            action_id,
            dispatch_id: request.dispatch_id,
            runner_instance: binding.runner_instance,
            writer_generation: generation,
            recipient_id: context.record.package.manifest.binding.recipient_id.clone(),
            manifest_hash: context.record.package.manifest.content_hash.clone(),
        };
        admission.verify_launch(session, request, transport.launch_spec())?;
        let admitted = admission.admit(session, request, frame)?;
        let permit = admitted.permit.ok_or_else(|| {
            denied(
                "This attempt already has an admission receipt; reconcile it instead of replaying",
            )
        })?;
        let record = NativeDispatchRecord {
            revision: 0,
            last_observation_digest: String::new(),
            project_id: admitted.record.project_id.to_string(),
            binding,
            wire_digest: frame.digest(),
            input_digest,
            launch_digest: digest(
                &serde_json::to_vec(transport.launch_spec()).map_err(persistence)?,
            ),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: transport.native_session_id().map(str::to_owned),
            native_turn_id: None,
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        let origin = inventory::Origin::admitted(request, &admitted.record, &record)?;
        // Persist intent before claiming/queueing. A crash at either boundary
        // retains the admission; no receipt can manufacture a fresh permit.
        self.pending_initial = Some(PendingCommit::new(
            record,
            "dispatchPrepared",
            json!({}),
            false,
            false,
        ));
        let pending = self
            .pending_initial
            .as_ref()
            .expect("exact initial observation");
        let record = commit(
            admission.store(),
            session,
            &origin,
            pending.record.clone(),
            &pending.kind,
            pending.payload.clone(),
        )?;
        self.pending_initial = None;
        let reads = if frame
            .profile()
            .is_some_and(|p| p.has_worker_context_reads_v1())
        {
            Some(read_controller::ReadController::new(
                admission.submit_once_with_worker_reads(session, permit, frame, |_| {
                    transport.queue_turn(frame).map_err(transport_error)
                })?,
            ))
        } else {
            admission.submit_once(session, permit, frame, |_| {
                transport.queue_turn(frame).map_err(transport_error)
            })?;
            None
        };
        let parts = self
            .parts
            .take()
            .expect("original submission parts retained");
        self.turn = Some(ManagedNativeTurn {
            origin,
            admission: parts.admission,
            session: parts.session,
            transport: parts.transport,
            record,
            target,
            input: context.record.package.provider_input,
            frame_binding,
            pending_events: VecDeque::new(),
            pending_commit: None,
            context_sync_pending: false,
            unknown_pending: false,
            stopping: false,
            stop_notice: None,
            stop_started: None,
            approvals: None,
            inputs: input_controller::InputController::default(),
            reads,
            #[cfg(feature = "fixture-dispatch")]
            fixture_failure: self
                .fixture_failure
                .map(|point| ("frameQueued".into(), point)),
        });
        self.turn
            .as_mut()
            .expect("retained submitted turn")
            .persist("frameQueued", json!({"included": false}))
    }
    pub(crate) fn enable_approvals(&mut self, options: UserApprovalOptions) {
        if let Some(turn) = &mut self.turn {
            turn.approvals = Some(approvals::ApprovalController::new(options));
        }
    }
    pub(crate) fn fence(&mut self) -> std::time::Instant {
        let existing = self.turn.as_ref().and_then(|t| t.stop_started);
        let at = *self
            .stopped_at
            .get_or_insert_with(|| existing.unwrap_or_else(std::time::Instant::now));
        if let Some(turn) = &mut self.turn {
            // No persistence or reply creation occurs at this retention boundary.
            turn.stopping = true;
            turn.inputs.stop();
            if let Some(reads) = &mut turn.reads {
                reads.stop();
            }
            turn.stop_started.get_or_insert(at);
            let _ = turn.transport.cancel();
        } else if let Some(parts) = &mut self.parts {
            let _ = parts.transport.cancel();
        }
        at
    }
    pub(crate) fn can_poll(&self) -> bool {
        self.retained_events.can_poll()
    }
    pub(crate) fn poll_stopped(&mut self) {
        self.fence();
        if let Some(turn) = &mut self.turn {
            self.retained_events.poll(&mut turn.transport);
        } else if let Some(parts) = &mut self.parts {
            self.retained_events.poll(&mut parts.transport);
        }
    }
    pub(crate) fn terminal_observed(&self) -> bool {
        self.turn.as_ref().is_some_and(|t| {
            t.record.terminal.is_some()
                || t.pending_events
                    .iter()
                    .any(|e| matches!(e, TransportEvent::Terminal(_)))
                || t.pending_commit
                    .as_ref()
                    .is_some_and(|p| p.record.terminal.is_some())
        }) || self.retained_events.terminal_observed()
    }
    pub(crate) fn persistence_pending(&self) -> bool {
        self.acknowledgment_uncertain
            || self.pending_initial.is_some()
            || self.turn.as_ref().is_some_and(|t| {
                t.pending_commit.is_some()
                    || t.context_sync_pending
                    || t.unknown_pending
                    || t.stop_notice.is_some()
                    || t.inputs.pending()
                    || t.reads.as_ref().is_some_and(|r| r.pending())
            })
    }
}

struct PendingCommit {
    record: NativeDispatchRecord,
    kind: String,
    payload: Value,
    sync_context: bool,
    mark_unknown: bool,
}
impl PendingCommit {
    fn new(
        record: NativeDispatchRecord,
        kind: &str,
        payload: Value,
        sync_context: bool,
        mark_unknown: bool,
    ) -> Self {
        Self {
            record,
            kind: kind.into(),
            payload,
            sync_context,
            mark_unknown,
        }
    }
}
struct StopNotice {
    kind: &'static str,
    fault: Option<String>,
}

/// Deterministic synthetic fixture interruption; absent from default builds.
#[cfg(feature = "fixture-dispatch")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixtureDispatchFailure {
    BeforeCommit,
    AfterCommit,
    ContextSync,
}

impl<'store, 'workspace, 'session> ManagedNativeTurn<'store, 'workspace, 'session> {
    /// The frame must have been prepared by this transport using the context
    /// returned by managed admission. Native initialization is a separate caller
    /// responsibility; this constructor never starts a provider or a second turn.
    pub fn submit(
        admission: ManagedWorkerAdmission<'store, 'workspace>,
        session: &'session CoreSession,
        request: AdmitRequest,
        frame: OutboundFrame,
        transport: NativeTransport,
    ) -> Result<Self> {
        let mut retained = NativeSubmission::new(admission, session, request, frame, transport);
        retained.submit()?;
        Ok(retained.turn.take().expect("successful submitted turn"))
    }

    /// Trusted opt-in only. This enables waiting and typed User decisions, not
    /// tool permission; missing qualified policy still prevents Approve once.
    pub fn submit_with_user_approvals(
        admission: ManagedWorkerAdmission<'store, 'workspace>,
        session: &'session CoreSession,
        request: AdmitRequest,
        frame: OutboundFrame,
        transport: NativeTransport,
        options: UserApprovalOptions,
    ) -> Result<Self> {
        let mut turn = Self::submit(admission, session, request, frame, transport)?;
        turn.approvals = Some(approvals::ApprovalController::new(options));
        Ok(turn)
    }

    pub fn record(&self) -> &NativeDispatchRecord {
        &self.record
    }

    /// At most one bounded input write. Opt-in approval handling drains a bounded
    /// batch before writing; every mode drains a bounded batch afterward.
    /// Uncommitted facts remain queued across errors; public records contain only
    /// committed data. An error stops external work before retrying observations.
    pub fn tick(&mut self) -> Result<NativeDispatchRecord> {
        let result = self.tick_inner();
        if result.is_err() {
            self.stop_runtime(Some(StopNotice {
                kind: "observationPersistenceStopRequested",
                fault: Some("Native observation could not be durably processed".into()),
            }));
        }
        result
    }

    fn tick_inner(&mut self) -> Result<NativeDispatchRecord> {
        self.flush_pending()?;
        self.drain_pending_events()?;
        // Approval validity must incorporate a fresh bounded native read before
        // preparing/queueing or writing any reply. The dispatch guard is acquired
        // afterward, never held while polling. Default stop-only flow is unchanged.
        if (self.approvals.is_some() || self.inputs.active() || self.reads.is_some())
            && !self.stopping
            && self.record.terminal.is_none()
        {
            let batch = self.transport.poll();
            if batch.len() > MAX_PENDING_OBSERVATIONS {
                return Err(denied("Native observation bound exceeded"));
            }
            self.pending_events.extend(batch);
            self.drain_pending_events()?;
        }
        // Opt-in reads share one actual control frame with approvals and User
        // answers. Rotate after actual acquisition of a free queue, retaining
        // priority through occupied ticks. Every lane still validates each tick
        // before the one physical write; no selected reply hides another expiry.
        let pending_before = self.transport.pending_operation();
        match self.reads.as_ref().map(|r| r.first_lane()) {
            None => {
                self.prepare_tool_responses()?;
                self.prepare_input_responses()?;
            }
            Some(0) => {
                self.prepare_read_responses()?;
                self.prepare_tool_responses()?;
                self.prepare_input_responses()?;
            }
            Some(1) => {
                self.prepare_tool_responses()?;
                self.prepare_input_responses()?;
                self.prepare_read_responses()?;
            }
            Some(_) => {
                self.prepare_input_responses()?;
                self.prepare_read_responses()?;
                self.prepare_tool_responses()?;
            }
        }
        if let Some(reads) = &mut self.reads {
            reads.queue_selected(pending_before, self.transport.pending_operation());
        }
        if !self.stopping && self.record.terminal.is_none() {
            let authorized = self
                .admission
                .claimed_owner_guard(self.session, self.target.dispatch_id)
                .is_ok();
            if !authorized {
                self.stop_runtime(Some(StopNotice {
                    kind: "executionStopRequested",
                    fault: Some("Current execution authority is unavailable".into()),
                }));
            }
            if !self.stopping && !self.inputs.writes_withheld() {
                let expected_digest = &self.record.wire_digest;
                let expected_binding = &self.frame_binding;
                let admission = &self.admission;
                let session = self.session;
                let dispatch = self.target.dispatch_id;
                if let Err(error) = self.transport.write_next_chunk(|chunk| {
                    if chunk.operation() == OutboundOperation::WorkerReadReply {
                        return read_controller::read_write_guard(
                            admission,
                            session,
                            dispatch,
                            self.reads.as_ref(),
                            &self.record,
                            chunk,
                        )
                        .map_err(|_| TransportError::AuthorityRevoked);
                    }
                    if chunk.operation() == OutboundOperation::InputReply {
                        return input_controller::input_write_guard(
                            admission,
                            session,
                            dispatch,
                            &self.inputs,
                            chunk,
                        )
                        .map_err(|_| TransportError::AuthorityRevoked);
                    }
                    if chunk.operation() == OutboundOperation::ApprovalReply {
                        return approvals::approval_write_guard(
                            admission,
                            session,
                            dispatch,
                            self.approvals.as_ref(),
                            chunk,
                        )
                        .map_err(|_| TransportError::AuthorityRevoked);
                    }
                    if chunk.operation() != OutboundOperation::StartTurn
                        || chunk.wire_digest() != expected_digest
                        || chunk.binding() != Some(expected_binding)
                    {
                        return Err(TransportError::BindingMismatch);
                    }
                    admission
                        .claimed_write_guard(session, dispatch)
                        .map_err(|_| TransportError::AuthorityRevoked)
                }) {
                    self.stop_runtime(Some(StopNotice {
                        kind: "executionStopRequested",
                        fault: Some(error.to_string()),
                    }));
                }
            }
        }
        self.flush_pending()?;
        if self.record.terminal.is_none() {
            // Never fetch another batch until the previous one is durable. The
            // transport has its own bounded backpressure and stop supervision.
            let batch = self.transport.poll();
            if batch.len() > MAX_PENDING_OBSERVATIONS {
                return Err(denied("Native observation batch exceeded its bound"));
            }
            self.pending_events.extend(batch);
            self.drain_pending_events()?;
        }
        self.flush_pending()?;
        if self.unknown_pending {
            self.mark_unknown()?;
            self.unknown_pending = false;
        }
        Ok(self.record.clone())
    }

    pub fn cancel(&mut self) -> Result<NativeDispatchRecord> {
        if !self.record.stop_requested && self.record.terminal.is_none() {
            self.stop_runtime(Some(StopNotice {
                kind: "userStopRequested",
                fault: None,
            }));
        }
        self.flush_pending()?;
        Ok(self.record.clone())
    }

    fn stop_runtime(&mut self, notice: Option<StopNotice>) {
        self.stopping = true;
        self.inputs.stop();
        if let Some(reads) = &mut self.reads {
            reads.stop();
        }
        self.stop_started
            .get_or_insert_with(std::time::Instant::now);
        // Actual stop is requested even if persistence has failed. Neither the
        // request nor an Unknown result establishes process quiescence.
        let _ = self.transport.cancel();
        if !self.record.stop_requested && self.stop_notice.is_none() {
            self.stop_notice = notice;
        }
    }

    fn drain_pending_events(&mut self) -> Result<()> {
        self.flush_pending()?;
        self.flush_tool_observations()?;
        self.flush_input_observations()?;
        self.flush_read_observations()?;
        while let Some(event) = self.pending_events.pop_front() {
            if let Some(event) = self.route_tool_observation(event)? {
                if let Some(event) = self.route_input_observation(event)? {
                    if let Some(event) = self.route_read_observation(event)? {
                        self.pending_commit = Some(self.stage_observation(event)?);
                        self.flush_pending()?;
                    }
                }
            }
            self.flush_tool_observations()?;
            self.flush_input_observations()?;
            self.flush_read_observations()?;
        }
        Ok(())
    }

    fn flush_pending(&mut self) -> Result<()> {
        loop {
            if self.pending_commit.is_none() {
                if let Some(notice) = self.stop_notice.take() {
                    if !self.record.stop_requested {
                        let mut next = self.record.clone();
                        next.stop_requested = true;
                        if notice.fault.is_some() {
                            next.fault = notice.fault;
                        }
                        self.pending_commit = Some(PendingCommit::new(
                            next,
                            notice.kind,
                            json!({"effects":"unknown","quiescenceObserved":false}),
                            false,
                            true,
                        ));
                    }
                }
            }
            let Some(_pending) = self.pending_commit.as_ref() else {
                break;
            };
            #[cfg(feature = "fixture-dispatch")]
            let kind = _pending.kind.clone();
            #[cfg(feature = "fixture-dispatch")]
            self.fixture_check(&kind, FixtureDispatchFailure::BeforeCommit)?;
            let pending = self
                .pending_commit
                .as_ref()
                .expect("pending observation retained");
            let committed = commit(
                self.admission.store(),
                self.session,
                &self.origin,
                pending.record.clone(),
                &pending.kind,
                pending.payload.clone(),
            )?;
            #[cfg(feature = "fixture-dispatch")]
            self.fixture_check(&kind, FixtureDispatchFailure::AfterCommit)?;
            let pending = self
                .pending_commit
                .take()
                .expect("pending observation retained");
            self.record = committed;
            self.context_sync_pending |= pending.sync_context;
            self.unknown_pending |= pending.mark_unknown;
        }
        if self.context_sync_pending {
            #[cfg(feature = "fixture-dispatch")]
            if self.record.input_written {
                self.fixture_check("startupContext", FixtureDispatchFailure::ContextSync)?;
            }
            self.context_sync_pending = self.sync_context()?;
        }
        self.interrupt_tool_requests()?;
        Ok(())
    }

    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_fail_once(&mut self, kind: &str, failure: FixtureDispatchFailure) -> Result<()> {
        if kind.is_empty() || kind.len() > 64 || self.fixture_failure.is_some() {
            return Err(denied("Invalid or already pending synthetic failure"));
        }
        self.fixture_failure = Some((kind.into(), failure));
        Ok(())
    }
    #[cfg(feature = "fixture-dispatch")]
    fn fixture_check(&mut self, kind: &str, failure: FixtureDispatchFailure) -> Result<()> {
        if self
            .fixture_failure
            .as_ref()
            .is_some_and(|(expected, point)| expected == kind && *point == failure)
        {
            self.fixture_failure = None;
            return Err(Error::Persistence(
                "Synthetic dispatcher commit interruption".into(),
            ));
        }
        Ok(())
    }

    fn stage_observation(&mut self, event: TransportEvent) -> Result<PendingCommit> {
        let mut next = self.record.clone();
        match event {
            TransportEvent::Started { process_id } => Ok(PendingCommit::new(
                next,
                "processStarted",
                json!({"processId":process_id}),
                false,
                false,
            )),
            TransportEvent::FrameWritten(frame) => {
                if frame.operation != OutboundOperation::StartTurn
                    || frame.binding.as_ref() != Some(&self.frame_binding)
                    || frame.wire_digest != next.wire_digest
                    || frame.input_digest.as_deref() != Some(&next.input_digest)
                {
                    return Err(denied(
                        "Input receipt does not match the admitted native turn",
                    ));
                }
                next.input_written = true;
                Ok(PendingCommit::new(
                    next,
                    "childInputWritten",
                    json!({
                        "wireDigest":frame.wire_digest,"bytes":frame.byte_count,
                        "firstControlSequence":frame.first_control_sequence,
                        "lastControlSequence":frame.last_control_sequence,
                        "sourceSequence":frame.last_result_sequence,
                    }),
                    true,
                    false,
                ))
            }
            TransportEvent::Session {
                source_sequence,
                event,
            } => self.stage_session_event(source_sequence, event),
            TransportEvent::Stderr {
                source_sequence,
                bytes,
            } => Ok(PendingCommit::new(
                next,
                "stderrObserved",
                json!({"sourceSequence":source_sequence,"bytes":bytes.len(),"contentRetained":false}),
                false,
                false,
            )),
            TransportEvent::Fault(error) => {
                self.stop_runtime(None);
                next.stop_requested = true;
                next.fault = Some(error.to_string());
                Ok(PendingCommit::new(
                    next,
                    "transportFault",
                    json!({"category":error.to_string()}),
                    false,
                    true,
                ))
            }
            TransportEvent::Terminal(mut observation) => {
                if observation.binding.as_ref() != Some(&next.binding) {
                    return Err(denied("Terminal observation belongs to another action"));
                }
                observation.output.stdout_base64.clear();
                observation.output.stderr_base64.clear();
                observation.output.capture_complete = false;
                next.terminal = Some(*observation);
                self.stopping = true;
                // A real process exit ends the original answer owner too. Keep
                // its durable invalidation obligation through any lost ACK;
                // already observed written facts remain historical evidence.
                self.inputs.stop();
                if let Some(reads) = &mut self.reads {
                    reads.stop();
                }
                Ok(PendingCommit::new(
                    next,
                    "processTerminal",
                    json!({"effects":"unknown","rawCaptureRetained":false}),
                    false,
                    true,
                ))
            }
        }
    }

    fn stage_session_event(
        &mut self,
        source_sequence: u64,
        event: SessionEvent,
    ) -> Result<PendingCommit> {
        let mut next = self.record.clone();
        let mut payload = json!({"sourceSequence":source_sequence});
        let kind = match event {
            SessionEvent::ProviderAccepted {
                binding,
                native_turn_id,
                input_digest,
            } => {
                self.check_binding(&binding)?;
                if input_digest != next.input_digest {
                    return Err(denied("Provider accepted another input"));
                }
                next.provider_accepted = true;
                next.native_turn_id = Some(native_turn_id);
                "providerAccepted"
            }
            SessionEvent::InputEchoed {
                binding,
                input_digest,
            } => {
                self.check_binding(&binding)?;
                if input_digest != next.input_digest {
                    return Err(denied("Provider echoed another input"));
                }
                next.input_echoed = true;
                // Exact echo is retained as receipt evidence. It is not an
                // exact-manifest acknowledgment or proof of understanding.
                "inputEchoed"
            }
            SessionEvent::Observed { binding, event } => {
                self.check_binding(&binding)?;
                if let Some(id) = &event.native_session_id {
                    next.native_session_id = Some(id.clone());
                }
                if let Some(id) = &event.native_turn_id {
                    next.native_turn_id = Some(id.clone());
                }
                match &event.body {
                    EventBody::TurnCompleted { status, .. } => {
                        next.provider_status = Some(status.clone());
                        // This owner submits one turn. Fence all further replies
                        // before the completion's fallible persistence; keep its
                        // providerObserved commit ahead of the stop notice.
                        self.stop_runtime(Some(StopNotice {
                            kind: "providerTurnCompletedStopRequested",
                            fault: None,
                        }));
                    }
                    EventBody::TextDelta { text } | EventBody::InputObserved { text } => {
                        // Complete messages are redacted below. Partial token
                        // fragments and input replays are recorded by size only.
                        payload["observation"] = json!({"kind":"textBytesObserved","bytes":text.len(),"contentRetained":false});
                    }
                    _ => {}
                }
                if payload.get("observation").is_none() {
                    payload["observation"] =
                        redact_value(&serde_json::to_value(event).map_err(persistence)?);
                }
                "providerObserved"
            }
            SessionEvent::InputRequested(request) => {
                self.check_binding(request.binding())?;
                // The same stop-only boundary as an unsupported request. A
                // typed question creates evidence, never a response capability.
                next.stop_requested = true;
                self.stop_runtime(None);
                payload = questions::observed(source_sequence, &request)?;
                "workerInputRequested"
            }
            SessionEvent::InputRequestResolved {
                binding,
                request_id,
                request_digest,
            } => {
                self.check_binding(&binding)?;
                payload = json!({"sourceSequence":source_sequence,"requestId":request_id,"requestDigest":request_digest,"meaning":"nativeRequestCleared","answerSent":false});
                "workerInputRequestCleared"
            }
            SessionEvent::ApprovalRequested(request) => {
                self.check_binding(&request.binding)?;
                next.approval_request = Some(redact_value(&json!({
                    "requestId":request.request_id,"requestDigest":request.request_digest,
                    "itemDigest":request.item_digest,"nativeSessionId":request.native_session_id,
                    "nativeTurnId":request.native_turn_id,"itemId":request.item_id,
                    "command":request.command,"cwd":request.cwd,"reason":request.reason,
                    "responseAvailable":false,
                })));
                next.stop_requested = true;
                self.stop_runtime(None);
                "approvalBlocked"
            }
            SessionEvent::RequestFailed {
                binding,
                operation: _,
            } => {
                if let Some(binding) = binding {
                    self.check_binding(&binding)?;
                }
                next.fault = Some("Native request failed".into());
                next.stop_requested = true;
                self.stop_runtime(None);
                "requestFailed"
            }
            SessionEvent::ApprovalResolved { binding, .. }
            | SessionEvent::InterruptAccepted { binding } => {
                self.check_binding(&binding)?;
                "nativeControlObserved"
            }
            SessionEvent::SessionOpened {
                native_session_id,
                resumed,
            } => {
                next.native_session_id = Some(native_session_id);
                payload["resumed"] = json!(resumed);
                "sessionOpened"
            }
            SessionEvent::Initialized => "sessionInitialized",
            SessionEvent::SupervisorRead(event) => {
                self.check_binding(event.call().binding())?;
                next.stop_requested = true;
                self.stop_runtime(None);
                "unexpectedSupervisorRead"
            }
            SessionEvent::WorkerRead(event) => {
                self.check_binding(event.call().binding())?;
                next.stop_requested = true;
                self.stop_runtime(None);
                "unexpectedWorkerRead"
            }
            SessionEvent::Unsupported {
                event_type,
                request_id,
            } => {
                payload["eventType"] = json!(event_type);
                if request_id.is_some() {
                    next.stop_requested = true;
                    self.stop_runtime(None);
                }
                "unsupportedNativeEvent"
            }
        };
        let unknown = next.stop_requested;
        Ok(PendingCommit::new(
            next,
            kind,
            redact_value(&payload),
            true,
            unknown,
        ))
    }

    fn check_binding(&self, binding: &TurnBinding) -> Result<()> {
        if binding != &self.frame_binding {
            return Err(denied("Native event belongs to another turn"));
        }
        Ok(())
    }

    fn sync_context(&self) -> Result<bool> {
        if !self.record.input_written {
            return Ok(false);
        }
        let service = ContextDeliveryService::new(self.admission.store());
        let mut context = service
            .snapshot(self.target.run_id, self.target.action_id)?
            .ok_or_else(|| denied("Context record disappeared"))?
            .record;
        if context.state == ContextDeliveryState::Queued {
            context = service
                .observe(
                    self.session,
                    &ObserveContextCommand {
                        command_id: format!("native-input.{}", self.target.dispatch_id),
                        expected_revision: context.revision,
                        observation: ContextDeliveryObservation::included(
                            self.session,
                            self.target.clone(),
                            &self.input,
                            Uuid::new_v4(),
                            next_delivery_sequence(&context),
                        ),
                    },
                )?
                .record;
        }
        if self.record.provider_accepted
            && !context.evidence.iter().any(|evidence| {
                matches!(evidence.kind, DeliveryEvidenceKind::ProviderAccepted { .. })
            })
        {
            service.observe(
                self.session,
                &ObserveContextCommand {
                    command_id: format!("native-accepted.{}", self.target.dispatch_id),
                    expected_revision: context.revision,
                    observation: ContextDeliveryObservation::provider_accepted(
                        self.session,
                        self.target.clone(),
                        self.record
                            .native_turn_id
                            .clone()
                            .ok_or_else(|| denied("Native acceptance has no turn identity"))?,
                        Uuid::new_v4(),
                        next_delivery_sequence(&context),
                    ),
                },
            )?;
        }
        // Only exact committed context/native receipts can advance recipient
        // delivery. A persistence error keeps this work pending for the next
        // tick; startup reconciles the same evidence after owner loss.
        Ok(
            crate::team_context::TeamContextService::new(self.admission.store())
                .reconcile_delivery(self.session, self.target.run_id, self.target.action_id)?
                .is_some_and(|progress| progress.has_more),
        )
    }

    fn persist(&mut self, kind: &str, payload: Value) -> Result<()> {
        if self.pending_commit.is_some() {
            return Err(denied("An earlier native observation is not yet committed"));
        }
        self.pending_commit = Some(PendingCommit::new(
            self.record.clone(),
            kind,
            payload,
            false,
            false,
        ));
        self.flush_pending()
    }

    fn mark_unknown(&self) -> Result<()> {
        let authority = ExecutionAuthority::new(self.admission.store());
        let state = authority.snapshot()?;
        if state.core_instance != Some(self.session.instance())
            || state.core_generation != self.session.generation()
        {
            return Err(denied(
                "Terminal effects require reconciliation by the current core",
            ));
        }
        let action = state
            .runs
            .get(&self.target.run_id)
            .and_then(|run| run.actions.get(&self.target.action_id))
            .ok_or_else(|| denied("Native action disappeared before reconciliation"))?;
        if action.state == ExecutionActionState::Dispatched {
            authority.execute(
                self.session,
                &ExecutionCommand {
                    command_id: format!("native-effects-unknown.{}", self.target.dispatch_id),
                    expected_revision: state.revision,
                    operation: ExecutionOperation::MarkUnknown {
                        target: ActionTarget {
                            run_id: self.target.run_id,
                            action_id: self.target.action_id,
                            writer_generation: self.target.writer_generation,
                            runner_instance: self.target.runner_instance,
                            dispatch_id: Some(self.target.dispatch_id),
                        },
                    },
                },
            )?;
        }
        Ok(())
    }
}

fn next_delivery_sequence(context: &crate::context_delivery::ContextDeliveryRecord) -> u64 {
    context.evidence.last().map_or(1, |e| e.sequence + 1)
}

/// Historical evidence only; the returned record cannot reconnect or dispatch.
pub fn snapshot(
    store: &Store,
    run_id: Uuid,
    action_id: Uuid,
) -> Result<Option<NativeDispatchRecord>> {
    let Some(projection) = store
        .load_projection(&key(run_id, action_id))
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    let record: NativeDispatchRecord =
        serde_json::from_value(projection.value).map_err(persistence)?;
    if record.revision != projection.revision
        || record.binding.run_id != run_id
        || record.binding.action_id != action_id
    {
        return Err(denied(
            "Native dispatch projection identity is inconsistent",
        ));
    }
    Ok(Some(record))
}

fn commit(
    store: &Store,
    session: &CoreSession,
    origin: &inventory::Origin,
    mut record: NativeDispatchRecord,
    kind: &str,
    payload: Value,
) -> Result<NativeDispatchRecord> {
    let gate = store.dispatch_guard().map_err(persistence)?;
    let execution = ExecutionAuthority::new(store).snapshot()?;
    if execution.core_instance != Some(session.instance())
        || execution.core_generation != session.generation()
        || record.binding.core_instance != session.instance()
        || record.binding.core_generation != session.generation()
    {
        return Err(denied(
            "A fenced core cannot record new native observations",
        ));
    }
    let previous = record.revision;
    let previous_digest = record.last_observation_digest.clone();
    record.revision = previous
        .checked_add(1)
        .ok_or_else(|| denied("Native event bound exceeded"))?;
    let payload = redact_value(&payload);
    record.last_observation_digest =
        digest(&serde_json::to_vec(&(kind, &payload, &record)).map_err(persistence)?);
    let value = serde_json::to_value(&record).map_err(persistence)?;
    let key = key(record.binding.run_id, record.binding.action_id);
    let command = format!(
        "native-observation.{}.{}",
        record.binding.dispatch_id, record.revision
    );
    // An uncertain acknowledgment retries the immutable observation. Historical
    // receipt validation is independent of other current execution revisions;
    // it never creates new authority or rewrites a companion projection.
    if let Some(receipt) = store
        .load_command_projection(&key, &command)
        .map_err(persistence)?
    {
        if receipt != value {
            return Err(denied(
                "Native observation identity was reused with different facts",
            ));
        }
        let current = store
            .load_projection(&key)
            .map_err(persistence)?
            .ok_or_else(|| denied("Native observation receipt has no current projection"))?;
        if current.revision != record.revision || current.value != value {
            return Err(denied(
                "Native observation was superseded by another writer",
            ));
        }
        return Ok(record);
    }
    let events = [NewEvent::new(
        &record.project_id,
        "nativeDispatchObserved",
        json!({
            "dispatchId":record.binding.dispatch_id,"runId":record.binding.run_id,
            "actionId":record.binding.action_id,"revision":record.revision,
            "kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload,
        }),
    )];
    let guards = [ProjectionGuard {
        key: crate::execution::KEY.into(),
        expected_revision: execution.revision,
    }];
    // The old producer fixture deliberately bypasses both new authentication
    // and attribution, while retaining the original current-core/ACK/CAS path.
    #[cfg(test)]
    if inventory_tests::legacy() {
        store
            .commit_guarded_with_dispatch(&gate, &key, previous, &command, &value, &events, &guards)
            .map_err(persistence)?;
        return Ok(record);
    }
    let metadata = inventory::for_commit(store, origin, &record, &previous_digest)?;
    #[cfg(test)]
    let (metadata, guards) = inventory_tests::before_commit(metadata, guards)?;
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            &key,
            previous,
            &command,
            &value,
            &events,
            &[],
            &guards,
            &metadata,
        )
        .map_err(persistence)?;
    #[cfg(test)]
    inventory_tests::after_commit()?;
    Ok(record)
}
fn key(run: Uuid, action: Uuid) -> String {
    format!("native.dispatch.v1.{run}.{action}")
}
fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn transport_error(error: TransportError) -> Error {
    Error::InvalidState(error.to_string())
}

#[cfg(test)]
mod retention_tests {
    use super::*;

    #[test]
    fn partial_nonterminal_retained_batch_keeps_capacity_for_actual_terminal_batch() {
        let mut retained = RetainedNativeObservations::default();
        retained.append_batch(vec![TransportEvent::Started { process_id: 7 }]);
        assert!(retained.can_poll());
        assert!(!retained.terminal_observed());
        retained.append_batch(vec![TransportEvent::Terminal(Box::new(
            TerminalObservation {
                binding: None,
                reason: codeswitch_runner::StopReason::ProcessExited,
                process_id: Some(7),
                exit_code: Some(0),
                signal: None,
                effect_outcome: codeswitch_runner::EffectOutcome::Unknown,
                cleanup: codeswitch_runner::CleanupObservation::ProcessGroupStopCompleted,
                descendant_quiescence_verified: false,
                workspace_reconciled: false,
                output: Default::default(),
                stream: None,
            },
        ))]);
        assert_eq!(retained.events.len(), 2);
        assert!(matches!(
            retained.events[0],
            TransportEvent::Started { process_id: 7 }
        ));
        assert!(retained.terminal_observed());
        let TransportEvent::Terminal(terminal) = &retained.events[1] else {
            unreachable!()
        };
        assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
    }

    #[test]
    fn retained_capacity_reserves_full_batch_and_stops_without_discarding_any_fact() {
        let mut retained = RetainedNativeObservations::default();
        for n in 0..2 {
            assert!(retained.can_poll());
            retained.append_batch(
                (0..MAX_PENDING_OBSERVATIONS)
                    .map(|i| TransportEvent::Started {
                        process_id: (n * MAX_PENDING_OBSERVATIONS + i) as u32,
                    })
                    .collect(),
            );
        }
        assert_eq!(retained.events.len(), 2 * MAX_PENDING_OBSERVATIONS);
        assert!(!retained.can_poll());
        assert!(!retained.terminal_observed());
        assert!(matches!(
            retained.events.first(),
            Some(TransportEvent::Started { process_id: 0 })
        ));
        assert!(matches!(
            retained.events.last(),
            Some(TransportEvent::Started { process_id: 511 })
        ));
    }
}
