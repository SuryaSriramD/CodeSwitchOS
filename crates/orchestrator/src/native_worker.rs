//! Trusted fresh Codex worker setup inside an already prepared workspace scope.
//! Enrollment, plan/run/context creation and User consent are caller responsibilities.
//! This module never enrolls qualification, creates acknowledgment or replays setup.
use crate::{
    admission::{AdmissionService, AdmissionSubject, AdmitRequest, ManagedWorkerAdmission},
    approval_desktop::ApprovalRegistry,
    context_delivery::ContextDeliveryService,
    execution::CoreSession,
    managed_workspace::ManagedWorkspaceExecution,
    native_dispatch::{
        ManagedNativeTurn, NativeSubmission, RetainedNativeObservations, UserApprovalOptions,
    },
    native_transport::{NativeProtocol, NativeTransport, TransportError, TransportEvent},
    Error, Result,
};
use codeswitch_providers::{
    session::{
        CodexSession, OutboundFrame, OutboundOperation, SessionEvent, SessionProfile, TurnIntent,
    },
    InferenceMode, ProviderKind,
};
use codeswitch_runner::{
    RunnerBinding, RunnerClient, RunnerCommand, RunnerLaunch, RunnerPolicy, RunnerScope,
    PROTOCOL_VERSION,
};
use codeswitch_storage::{CommitInventory, NewEvent, Store};
use codeswitch_workspace::VolumeOperationOptions;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

/// Trusted Rust configuration only; no Deserialize or renderer enrollment path.
/// The exact command/policy/profile must already be independently qualified and
/// enrolled for this workspace/account. A helper path is not an authenticity proof.
#[derive(Clone)]
pub struct WorkerLaunchConfiguration {
    pub helper_path: PathBuf,
    pub command: RunnerCommand,
    pub policy: RunnerPolicy,
    pub profile: SessionProfile,
    pub app_version: String,
    pub client_message_id: Uuid,
    pub handshake_timeout: Duration,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkerSetupRecord {
    pub revision: u64,
    pub project_id: Uuid,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub request_digest: String,
    pub launch_digest: String,
    /// Intent before launch; Ready only means an exact frame is retained by its
    /// original live owner. Historical metadata cannot restore that owner.
    pub stage: WorkerSetupStage,
    pub frame_digest: Option<String>,
    pub native_session_id: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkerSetupStage {
    Intent,
    Ready,
}

/// One live frame and transport. Dropping this stops the owned runner through
/// RunnerClient's bounded cleanup, without releasing reservations or claiming
/// quiescence. There is no constructor from WorkerSetupRecord and no Clone.
pub struct PreparedNativeWorkerTurn<'store, 'workspace, 'session> {
    admission: ManagedWorkerAdmission<'store, 'workspace>,
    session: &'session CoreSession,
    request: AdmitRequest,
    transport: NativeTransport,
    frame: OutboundFrame,
    cancellation: Arc<AtomicBool>,
    fenced: bool,
    fenced_at: Option<Instant>,
    #[cfg(feature = "fixture-dispatch")]
    retained_failure: Option<crate::native_dispatch::FixtureDispatchFailure>,
}

/// Opaque original-owner handback. It has no execution/retry/serialization or
/// history constructor. Only bounded stop/drain and inert retention are exposed.
/// Actual terminal receipt never implies descendant quiescence or writer release.
/// ```compile_fail
/// use codeswitch_orchestrator::native_worker::RetainedNativeWorkerTurn;
/// let _: RetainedNativeWorkerTurn<'static, 'static, 'static> = serde_json::from_str("{}").unwrap();
/// ```
pub struct RetainedNativeWorkerTurn<'store, 'workspace, 'session> {
    state: Option<RetainedWorkerState<'store, 'workspace, 'session>>,
    result: Result<()>,
    dispatch_id: Uuid,
    cancellation: Arc<AtomicBool>,
    drain_deadline: Option<Instant>,
    prepared_events: RetainedNativeObservations,
    retained_review: Option<crate::worker_turn_desktop::ReviewRecord>,
    retained_confirmation: Option<crate::worker_turn_desktop::ConfirmationRecord>,
}
enum RetainedWorkerState<'store, 'workspace, 'session> {
    Prepared(Box<PreparedNativeWorkerTurn<'store, 'workspace, 'session>>),
    Submission(Box<NativeSubmission<'store, 'workspace, 'session>>),
}
#[derive(Debug, Clone, Copy)]
pub struct RetainedNativeWorkerState {
    pub dispatch_id: Uuid,
    pub terminal_observed: bool,
    pub persistence_pending: bool,
    pub settlement_available: bool,
    pub execution_available: bool,
    pub quiescence_verified: bool,
}
impl<'store, 'workspace, 'session> RetainedNativeWorkerTurn<'store, 'workspace, 'session> {
    pub(crate) fn new(prepared: PreparedNativeWorkerTurn<'store, 'workspace, 'session>) -> Self {
        Self {
            dispatch_id: prepared.request.dispatch_id,
            cancellation: Arc::clone(&prepared.cancellation),
            state: Some(RetainedWorkerState::Prepared(Box::new(prepared))),
            result: Ok(()),
            drain_deadline: None,
            prepared_events: RetainedNativeObservations::default(),
            retained_review: None,
            retained_confirmation: None,
        }
    }
    pub(crate) fn prepared(
        &mut self,
    ) -> Result<&mut PreparedNativeWorkerTurn<'store, 'workspace, 'session>> {
        match &mut self.state {
            Some(RetainedWorkerState::Prepared(value)) => Ok(value),
            _ => Err(denied("Original prepared frame is no longer available")),
        }
    }
    pub(crate) fn drive_submitted(
        &mut self,
        revision: u64,
        acknowledgment: Option<Uuid>,
        options: UserApprovalOptions,
        registry: &ApprovalRegistry,
    ) -> Result<()> {
        let prepared = self.prepared()?;
        prepared.poll_waiting()?;
        prepared.request.expected_revision = revision;
        prepared.request.acknowledgment_id = acknowledgment;
        check_stop(&prepared.cancellation)?;
        let Some(RetainedWorkerState::Prepared(prepared)) = self.state.take() else {
            unreachable!()
        };
        #[cfg(feature = "fixture-dispatch")]
        let retained_failure = prepared.retained_failure;
        let PreparedNativeWorkerTurn {
            admission,
            session,
            request,
            frame,
            transport,
            ..
        } = *prepared;
        self.state = Some(RetainedWorkerState::Submission(Box::new(
            NativeSubmission::new(admission, session, request, frame, transport),
        )));
        let Some(RetainedWorkerState::Submission(submission)) = &mut self.state else {
            unreachable!()
        };
        #[cfg(feature = "fixture-dispatch")]
        {
            submission.fixture_failure = retained_failure;
        }
        submission.submit()?;
        submission.enable_approvals(options);
        registry.drive_retained(
            submission.turn.as_mut().expect("submitted original turn"),
            &self.cancellation,
        )
    }
    pub(crate) fn hold_confirmation(
        &mut self,
        review: Option<crate::worker_turn_desktop::ReviewRecord>,
        confirmation: Option<crate::worker_turn_desktop::ConfirmationRecord>,
    ) {
        self.retained_review = review;
        self.retained_confirmation = confirmation;
    }
    pub(crate) fn finish(&mut self, result: Result<()>) {
        self.result = result;
        self.request_stop();
    }
    pub fn failed(&self) -> bool {
        self.result.is_err()
    }
    pub fn state(&self) -> RetainedNativeWorkerState {
        let (terminal_observed, persistence_pending) = match &self.state {
            Some(RetainedWorkerState::Submission(value)) => {
                (value.terminal_observed(), value.persistence_pending())
            }
            _ => (self.prepared_events.terminal_observed(), false),
        };
        let can_poll = match &self.state {
            Some(RetainedWorkerState::Submission(value)) => value.can_poll(),
            Some(RetainedWorkerState::Prepared(_)) => self.prepared_events.can_poll(),
            None => false,
        };
        RetainedNativeWorkerState {
            dispatch_id: self.dispatch_id,
            terminal_observed,
            persistence_pending: persistence_pending
                || (matches!(self.result, Err(Error::Persistence(_)))
                    && (self.retained_review.is_some() || self.retained_confirmation.is_some())),
            settlement_available: self.drain_deadline.is_some_and(|d| Instant::now() < d)
                && !terminal_observed
                && can_poll,
            execution_available: false,
            quiescence_verified: false,
        }
    }
    pub fn request_stop(&mut self) {
        self.cancellation.store(true, Ordering::Release);
        let at = match &mut self.state {
            Some(RetainedWorkerState::Prepared(value)) => {
                value.fenced = true;
                let at = *value.fenced_at.get_or_insert_with(Instant::now);
                let _ = value.transport.cancel();
                at
            }
            Some(RetainedWorkerState::Submission(value)) => value.fence(),
            None => return,
        };
        let deadline = at + Duration::from_secs(3);
        self.drain_deadline = Some(
            self.drain_deadline
                .map_or(deadline, |old| old.min(deadline)),
        );
    }
    /// Observations-only settlement. Never retries SQL, queues a frame, creates a
    /// permit, or extends the original stop deadline; pending facts remain held.
    pub fn poll_settlement(&mut self) -> RetainedNativeWorkerState {
        self.request_stop();
        if !self.state().settlement_available {
            return self.state();
        }
        match &mut self.state {
            Some(RetainedWorkerState::Prepared(value)) => {
                self.prepared_events.poll(&mut value.transport);
            }
            Some(RetainedWorkerState::Submission(value)) => value.poll_stopped(),
            _ => {}
        }
        self.state()
    }
    /// Drops the original owner without claiming cleanup or releasing its lease.
    pub fn into_result(self) -> Result<()> {
        self.result
    }
}

impl<'store, 'workspace, 'session> PreparedNativeWorkerTurn<'store, 'workspace, 'session> {
    pub fn prepare(
        store: &'store Store,
        session: &'session CoreSession,
        workspace: &'workspace ManagedWorkspaceExecution<'_>,
        request: AdmitRequest,
        configuration: WorkerLaunchConfiguration,
        options: VolumeOperationOptions,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::prepare_with_admission(
            AdmissionService::new(store),
            session,
            workspace,
            request,
            configuration,
            options,
            cancellation,
        )
    }

    /// Retains the original native admission composition, including its fixed
    /// publisher trust. The default prepare constructor still uses production
    /// trust; no manifest, profile or renderer input supplies a keyring.
    pub fn prepare_with_admission(
        service: AdmissionService<'store>,
        session: &'session CoreSession,
        workspace: &'workspace ManagedWorkspaceExecution<'_>,
        request: AdmitRequest,
        configuration: WorkerLaunchConfiguration,
        options: VolumeOperationOptions,
        cancellation: Arc<AtomicBool>,
    ) -> Result<Self> {
        let store = service.store_ref();
        check_stop(&cancellation)?;
        if configuration.profile.provider() != ProviderKind::Codex
            || request.mode != InferenceMode::DirectedTurn
            || configuration.client_message_id.is_nil()
            || configuration.handshake_timeout.is_zero()
            || configuration.handshake_timeout > Duration::from_secs(30)
            || !configuration.helper_path.is_absolute()
        {
            return Err(denied("A bounded fresh directed Codex setup is required"));
        }
        let AdmissionSubject::Worker {
            run_id,
            action_id,
            generation,
        } = request.subject
        else {
            return Err(denied("A worker action is required"));
        };
        let admission = service.managed_worker(workspace.reborrow(), options)?;
        let input = admission.prepare_turn(session, &request)?;
        if input.profile_hash != configuration.profile.digest() {
            return Err(denied("The enrolled protocol profile does not match setup"));
        }
        let context = ContextDeliveryService::new(store)
            .snapshot(run_id, action_id)?
            .ok_or_else(|| denied("Exact startup context is missing"))?;
        let launch = RunnerLaunch {
            protocol_version: PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: session.instance(),
                core_generation: session.generation(),
                run_id,
                action_id,
                dispatch_id: request.dispatch_id,
                runner_instance: context.record.binding.execution.runner_instance,
                scope: RunnerScope::ProjectWriter { generation },
                authority_digest: input.binding.authority_digest.clone(),
            },
            command: configuration.command,
            policy: configuration.policy,
        };
        let mut record = WorkerSetupRecord {
            revision: 1,
            project_id: context
                .record
                .package
                .manifest
                .binding
                .project_id
                .parse()
                .map_err(|_| denied("Setup project identity is invalid"))?,
            core_instance: session.instance(),
            core_generation: session.generation(),
            run_id,
            action_id,
            dispatch_id: request.dispatch_id,
            request_digest: digest(&request)?,
            launch_digest: digest(&(
                &configuration.helper_path,
                &launch,
                &configuration.profile,
                &configuration.app_version,
                configuration.client_message_id,
                configuration.handshake_timeout.as_millis(),
            ))?,
            stage: WorkerSetupStage::Intent,
            frame_digest: None,
            native_session_id: None,
        };
        {
            let guard = admission.prepared_control_guard(session, &request, &launch)?;
            check_stop(&cancellation)?;
            if setup_snapshot(store, run_id, action_id)?.is_some() {
                return Err(denied("This action already has a native setup owner; reconcile instead of relaunching"));
            }
            let committed = store
                .commit_with_inventory_with_dispatch(
                    &guard,
                    &setup_key(run_id, action_id),
                    0,
                    &setup_command(request.dispatch_id, "intent"),
                    &serde_json::to_value(&record).map_err(persistence)?,
                    &[NewEvent::new(
                        record.project_id.to_string(),
                        "nativeWorkerSetupPrepared",
                        serde_json::to_value(&record).map_err(persistence)?,
                    )],
                    &[],
                    &[],
                    &CommitInventory::project(&record.project_id.to_string(), 1),
                )
                .map_err(persistence)?;
            if committed.duplicate {
                return Err(denied("Native setup cannot be replayed"));
            }
        }
        // Native process setup is outside the shared dispatch gate. No model
        // input exists yet; every subsequent initialization write is guarded.
        admission.verify_launch(session, &request, &launch)?;
        check_stop(&cancellation)?;
        let runner = RunnerClient::launch_anchored(
            &configuration.helper_path,
            launch,
            admission.workspace().directory_fd(),
        )
        .map_err(|_| denied("The qualified worker helper could not be started"))?;
        let protocol = CodexSession::new(configuration.profile.clone()).map_err(protocol_error)?;
        let mut transport =
            NativeTransport::attach(runner, protocol.into()).map_err(transport_error)?;
        let deadline = Instant::now() + configuration.handshake_timeout;
        #[cfg(test)]
        let _diagnostics = handshake_diagnostics::start(deadline - configuration.handshake_timeout);
        let initialization = (|| {
            let NativeProtocol::Codex(protocol) =
                transport.protocol_mut().map_err(transport_error)?
            else {
                unreachable!()
            };
            let initialize = protocol
                .initialize(&configuration.app_version)
                .map_err(protocol_error)?;
            handshake(
                &admission,
                session,
                &request,
                &mut transport,
                initialize,
                deadline,
                &cancellation,
            )?;
            let NativeProtocol::Codex(protocol) =
                transport.protocol_mut().map_err(transport_error)?
            else {
                unreachable!()
            };
            let initialized = protocol
                .initialized_notification()
                .map_err(protocol_error)?;
            handshake(
                &admission,
                session,
                &request,
                &mut transport,
                initialized,
                deadline,
                &cancellation,
            )?;
            let NativeProtocol::Codex(protocol) =
                transport.protocol_mut().map_err(transport_error)?
            else {
                unreachable!()
            };
            let open = protocol.open_session(None).map_err(protocol_error)?;
            handshake(
                &admission,
                session,
                &request,
                &mut transport,
                open,
                deadline,
                &cancellation,
            )
        })();
        if let Err(error) = initialization {
            let _ = transport.cancel();
            return Err(error);
        }
        check_stop(&cancellation)?;
        let frame = transport
            .prepare_turn(
                TurnIntent::new(
                    input.binding,
                    &configuration.profile,
                    input.input,
                    configuration.client_message_id.to_string(),
                )
                .map_err(protocol_error)?,
            )
            .map_err(transport_error)?;
        record.revision = 2;
        record.stage = WorkerSetupStage::Ready;
        record.frame_digest = Some(frame.digest());
        record.native_session_id = transport.native_session_id().map(str::to_owned);
        {
            let guard =
                admission.prepared_control_guard(session, &request, transport.launch_spec())?;
            check_stop(&cancellation)?;
            store
                .commit_with_inventory_with_dispatch(
                    &guard,
                    &setup_key(run_id, action_id),
                    1,
                    &setup_command(request.dispatch_id, "ready"),
                    &serde_json::to_value(&record).map_err(persistence)?,
                    &[NewEvent::new(
                        record.project_id.to_string(),
                        "nativeWorkerFramePrepared",
                        serde_json::to_value(&record).map_err(persistence)?,
                    )],
                    &[],
                    &[],
                    &CommitInventory::project(&record.project_id.to_string(), 1),
                )
                .map_err(persistence)?;
        }
        Ok(Self {
            admission,
            session,
            request,
            transport,
            frame,
            cancellation,
            fenced: false,
            fenced_at: None,
            #[cfg(feature = "fixture-dispatch")]
            retained_failure: None,
        })
    }

    /// Synthetic retained-submission boundary only; absent from ordinary builds.
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_retained_ack_failure(
        &mut self,
        failure: crate::native_dispatch::FixtureDispatchFailure,
    ) {
        self.retained_failure = Some(failure);
    }

    /// Exact bytes' digest for a separately recorded fresh User acknowledgment.
    /// Returning this value creates no acknowledgment or inference permission.
    pub fn frame_digest(&self) -> String {
        self.frame.digest()
    }
    pub fn request(&self) -> &AdmitRequest {
        &self.request
    }
    pub fn native_session_id(&self) -> Option<&str> {
        self.transport.native_session_id()
    }

    pub(crate) fn owner_matches(&self, store: &Store, session: &CoreSession) -> bool {
        self.admission.workspace().belongs_to_store(store)
            && self.session.instance() == session.instance()
            && self.session.generation() == session.generation()
    }

    pub(crate) fn cancellation_control(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancellation)
    }

    pub(crate) fn remaining_runtime(&self) -> Duration {
        self.transport.remaining_runtime()
    }

    /// Keep calling while the user reviews the exact prepared turn. Polling
    /// maintains the watchdog and rejects revoked authority, Stop or unexpected
    /// native events. It does not write any model input or refresh consent.
    pub fn poll_waiting(&mut self) -> Result<()> {
        if self.fenced {
            return Err(denied("This prepared turn is fenced"));
        }
        let result = (|| {
            check_stop(&self.cancellation)?;
            drop(self.admission.prepared_control_guard(
                self.session,
                &self.request,
                self.transport.launch_spec(),
            )?);
            for event in self.transport.poll() {
                match event {
                    TransportEvent::Started { .. } | TransportEvent::Stderr { .. } => {}
                    _ => {
                        return Err(denied(
                            "Native setup ended or changed while awaiting User consent",
                        ))
                    }
                }
            }
            check_stop(&self.cancellation)
        })();
        if result.is_err() {
            self.fenced = true;
            self.fenced_at.get_or_insert_with(Instant::now);
            let _ = self.transport.cancel();
        }
        result
    }

    /// Consume this exact retained frame once. Only the admission projection
    /// revision and fresh acknowledgment reference may change after preview.
    /// Failure destroys the owner; historical state must be reconciled, never
    /// reconstructed into a replacement frame or a second setup attempt.
    fn submit_owned(
        mut self,
        expected_admission_revision: u64,
        acknowledgment_id: Option<Uuid>,
        options: UserApprovalOptions,
    ) -> Result<ManagedNativeTurn<'store, 'workspace, 'session>> {
        self.poll_waiting()?;
        self.request.expected_revision = expected_admission_revision;
        self.request.acknowledgment_id = acknowledgment_id;
        check_stop(&self.cancellation)?;
        ManagedNativeTurn::submit_with_user_approvals(
            self.admission,
            self.session,
            self.request,
            self.frame,
            self.transport,
            options,
        )
    }

    /// Submit and own this turn through completion using the original shared
    /// Stop control. The bare managed turn is never returned: doing so could
    /// separate native writes from this owner's cancellation control.
    pub fn drive(
        self,
        expected_admission_revision: u64,
        acknowledgment_id: Option<Uuid>,
        options: UserApprovalOptions,
        registry: &ApprovalRegistry,
    ) -> Result<()> {
        let cancellation = Arc::clone(&self.cancellation);
        let turn = self.submit_owned(expected_admission_revision, acknowledgment_id, options)?;
        registry.drive_with_cancellation(turn, cancellation)
    }
}

fn handshake(
    admission: &ManagedWorkerAdmission<'_, '_>,
    session: &CoreSession,
    request: &AdmitRequest,
    transport: &mut NativeTransport,
    frame: OutboundFrame,
    deadline: Instant,
    cancellation: &AtomicBool,
) -> Result<()> {
    let operation = frame.operation();
    if !matches!(
        operation,
        OutboundOperation::Initialize
            | OutboundOperation::Initialized
            | OutboundOperation::OpenSession
    ) {
        return Err(denied("Only fresh initialization may use the setup gate"));
    }
    let wire_digest = frame.digest();
    check_stop(cancellation)?;
    transport.queue_control(&frame).map_err(transport_error)?;
    let (mut written, mut response) = (false, operation == OutboundOperation::Initialized);
    while !(written && response) {
        #[cfg(test)]
        handshake_diagnostics::iteration();
        check_stop(cancellation)?;
        if Instant::now() >= deadline {
            #[cfg(test)]
            handshake_diagnostics::timeout(operation, 1, written, response);
            return Err(denied("Native initialization timed out"));
        }
        // Poll only bounded observations outside the dispatch gate. Do not make
        // an already-available reply wait behind a redundant authority read.
        #[cfg(test)]
        let hook_started = Instant::now();
        #[cfg(test)]
        handshake_hooks::checkpoint(
            admission.store(),
            handshake_hooks::Point::BeforePoll,
            operation,
            false,
        );
        #[cfg(test)]
        handshake_diagnostics::measure(handshake_diagnostics::Measure::Hook, hook_started);
        #[cfg(test)]
        let poll_started = Instant::now();
        for event in transport.poll() {
            match event {
                TransportEvent::Started { .. } | TransportEvent::Stderr { .. } => {}
                TransportEvent::FrameWritten(receipt)
                    if receipt.operation == operation && receipt.wire_digest == wire_digest =>
                {
                    written = true;
                    #[cfg(test)]
                    handshake_diagnostics::frame_written();
                }
                TransportEvent::Session {
                    event: SessionEvent::Initialized,
                    ..
                } if operation == OutboundOperation::Initialize => {
                    response = true;
                }
                TransportEvent::Session {
                    event: SessionEvent::SessionOpened { resumed: false, .. },
                    ..
                } if operation == OutboundOperation::OpenSession => {
                    response = true;
                }
                _ => {
                    return Err(denied(
                        "Native initialization failed or produced an unexpected event",
                    ))
                }
            }
        }
        #[cfg(test)]
        handshake_diagnostics::measure(handshake_diagnostics::Measure::Poll, poll_started);
        #[cfg(test)]
        let hook_started = Instant::now();
        #[cfg(test)]
        handshake_hooks::checkpoint(
            admission.store(),
            handshake_hooks::Point::AfterPoll,
            operation,
            written && response,
        );
        #[cfg(test)]
        handshake_diagnostics::measure(handshake_diagnostics::Measure::Hook, hook_started);
        check_stop(cancellation)?;
        if Instant::now() >= deadline {
            #[cfg(test)]
            handshake_diagnostics::timeout(operation, 2, written, response);
            return Err(denied("Native initialization timed out"));
        }
        // Every successful iteration, including silence and completion, freshly
        // authenticates the immutable launch and current authority. Keep this
        // exact lease through at most one write, never through poll or sleep.
        #[cfg(test)]
        let guard_started = Instant::now();
        let guard = admission.prepared_control_guard(session, request, transport.launch_spec())?;
        #[cfg(test)]
        handshake_diagnostics::measure(handshake_diagnostics::Measure::Guard, guard_started);
        #[cfg(test)]
        let hook_started = Instant::now();
        #[cfg(test)]
        handshake_hooks::checkpoint(
            admission.store(),
            handshake_hooks::Point::AfterGuard,
            operation,
            written && response,
        );
        #[cfg(test)]
        handshake_diagnostics::measure(handshake_diagnostics::Measure::Hook, hook_started);
        check_stop(cancellation)?;
        if Instant::now() >= deadline {
            #[cfg(test)]
            handshake_diagnostics::timeout(operation, 3, written, response);
            return Err(denied("Native initialization timed out"));
        }
        let write_outcome = transport
            .write_next_chunk(|chunk| {
                if chunk.operation() != operation
                    || chunk.wire_digest() != wire_digest
                    || cancellation.load(Ordering::Acquire)
                {
                    return Err(TransportError::AuthorityRevoked);
                }
                // launch_spec cannot change between the fresh guard above and
                // this callback; write_next_chunk supplies that same source.
                if Instant::now() >= deadline || cancellation.load(Ordering::Acquire) {
                    return Err(TransportError::AuthorityRevoked);
                }
                #[cfg(test)]
                let hook_started = Instant::now();
                #[cfg(test)]
                handshake_hooks::checkpoint(
                    admission.store(),
                    handshake_hooks::Point::BeforeWrite,
                    operation,
                    written && response,
                );
                #[cfg(test)]
                handshake_diagnostics::measure(handshake_diagnostics::Measure::Hook, hook_started);
                if Instant::now() >= deadline || cancellation.load(Ordering::Acquire) {
                    return Err(TransportError::AuthorityRevoked);
                }
                Ok(guard)
            })
            .map_err(transport_error)?;
        #[cfg(test)]
        handshake_diagnostics::write(write_outcome);
        #[cfg(not(test))]
        let _ = write_outcome;
        if !(written && response) {
            thread::sleep(Duration::from_millis(5));
        }
    }
    check_stop(cancellation)
}

pub fn setup_snapshot(
    store: &Store,
    run_id: Uuid,
    action_id: Uuid,
) -> Result<Option<WorkerSetupRecord>> {
    let Some(saved) = store
        .load_projection(&setup_key(run_id, action_id))
        .map_err(setup_history_read_error)?
    else {
        return Ok(None);
    };
    let record: WorkerSetupRecord = serde_json::from_value(saved.value.clone())
        .map_err(|_| denied("Native setup history schema is invalid"))?;
    if record.revision != saved.revision
        || record.run_id != run_id
        || record.action_id != action_id
        || record.project_id.is_nil()
        || record.dispatch_id.is_nil()
        || record.core_instance.is_nil()
        || record.core_generation == 0
        || !is_digest(&record.request_digest)
        || !is_digest(&record.launch_digest)
    {
        return Err(denied("Native setup history is inconsistent"));
    }
    let mut intent = record.clone();
    intent.revision = 1;
    intent.stage = WorkerSetupStage::Intent;
    intent.frame_digest = None;
    intent.native_session_id = None;
    verify_setup_receipt(store, &intent, "intent", "nativeWorkerSetupPrepared")?;
    match record.stage {
        WorkerSetupStage::Intent
            if record.revision == 1
                && record.frame_digest.is_none()
                && record.native_session_id.is_none() => {}
        WorkerSetupStage::Ready
            if record.revision == 2
                && record.frame_digest.as_deref().is_some_and(is_digest)
                && record
                    .native_session_id
                    .as_deref()
                    .is_some_and(|s| !s.is_empty() && s.len() <= 256) =>
        {
            verify_setup_receipt(store, &record, "ready", "nativeWorkerFramePrepared")?;
        }
        _ => return Err(denied("Native setup history is inconsistent")),
    }
    Ok(Some(record))
}
fn verify_setup_receipt(
    store: &Store,
    record: &WorkerSetupRecord,
    stage: &str,
    kind: &str,
) -> Result<()> {
    let evidence = store
        .load_command_evidence(
            &setup_key(record.run_id, record.action_id),
            &setup_command(record.dispatch_id, stage),
        )
        .map_err(setup_history_read_error)?
        .ok_or_else(|| denied("Native setup receipt is missing"))?;
    let value = serde_json::to_value(record).map_err(persistence)?;
    if evidence.result.revision != record.revision
        || evidence.projection != value
        || evidence.events.len() != 1
        || evidence.events[0].project_id != record.project_id.to_string()
        || evidence.events[0].kind != kind
        || evidence.events[0].payload != value
    {
        return Err(denied("Native setup receipt is inconsistent"));
    }
    Ok(())
}
fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn setup_key(run: Uuid, action: Uuid) -> String {
    format!("native.worker.setup.v1:{run}:{action}")
}
fn setup_command(dispatch: Uuid, stage: &str) -> String {
    format!("native-worker-setup-{stage}.{dispatch}")
}
fn check_stop(cancellation: &AtomicBool) -> Result<()> {
    if cancellation.load(Ordering::Acquire) {
        Err(denied("Worker setup was stopped"))
    } else {
        Ok(())
    }
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn protocol_error(_: codeswitch_providers::session::SessionError) -> Error {
    denied("Native session initialization is unavailable")
}
fn transport_error(_: TransportError) -> Error {
    denied("Native worker transport is unavailable")
}

fn setup_history_read_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::IntegrityFailed
        | codeswitch_storage::Error::Json(_)
        | codeswitch_storage::Error::IdempotencyConflict => {
            denied("Native setup historical evidence is invalid")
        }
        other => persistence(other),
    }
}

#[cfg(test)]
mod handshake_diagnostics {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Timing {
        total_us: u128,
        max_us: u128,
    }

    struct Diagnostics {
        start: Instant,
        iterations: u64,
        write_calls: u64,
        control_sent: u64,
        frame_written: u64,
        poll: Timing,
        hook: Timing,
        guard: Timing,
    }

    pub enum Measure {
        Poll,
        Hook,
        Guard,
    }

    thread_local! {
        static STATE: RefCell<Option<Diagnostics>> = const { RefCell::new(None) };
    }

    pub struct Reset(Option<Diagnostics>);

    impl Drop for Reset {
        fn drop(&mut self) {
            STATE.with_borrow_mut(|state| *state = self.0.take());
        }
    }

    pub fn start(start: Instant) -> Reset {
        Reset(STATE.with_borrow_mut(|state| {
            state.replace(Diagnostics {
                start,
                iterations: 0,
                write_calls: 0,
                control_sent: 0,
                frame_written: 0,
                poll: Timing::default(),
                hook: Timing::default(),
                guard: Timing::default(),
            })
        }))
    }

    pub fn iteration() {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.iterations = state.iterations.saturating_add(1);
            }
        });
    }

    pub fn frame_written() {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.frame_written = state.frame_written.saturating_add(1);
            }
        });
    }

    pub fn write(outcome: crate::native_transport::WriteOutcome) {
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                state.write_calls = state.write_calls.saturating_add(1);
                if matches!(
                    outcome,
                    crate::native_transport::WriteOutcome::ControlSent { .. }
                ) {
                    state.control_sent = state.control_sent.saturating_add(1);
                }
            }
        });
    }

    pub fn measure(measure: Measure, started: Instant) {
        let elapsed_us = started.elapsed().as_micros();
        STATE.with_borrow_mut(|state| {
            if let Some(state) = state {
                let timing = match measure {
                    Measure::Poll => &mut state.poll,
                    Measure::Hook => &mut state.hook,
                    Measure::Guard => &mut state.guard,
                };
                timing.total_us = timing.total_us.saturating_add(elapsed_us);
                timing.max_us = timing.max_us.max(elapsed_us);
            }
        });
    }

    // Phase: 1 Initialize, 2 Initialized, 3 OpenSession. Checkpoint: 1 before
    // poll, 2 after poll/hooks, 3 after fresh guard/hook. Aggregates span the
    // shared original deadline; poll includes event processing. ControlSent
    // counts helper-pipe writes, while FrameWritten counts child-pipe receipts.
    pub fn timeout(operation: OutboundOperation, checkpoint: u8, written: bool, response: bool) {
        STATE.with_borrow(|state| {
            if let Some(state) = state {
                let phase = match operation {
                    OutboundOperation::Initialize => 1,
                    OutboundOperation::Initialized => 2,
                    OutboundOperation::OpenSession => 3,
                    _ => 0,
                };
                let _ = std::io::Write::write_fmt(
                    &mut std::io::stderr(),
                    format_args!(
                        "native initialization timeout: phase={} checkpoint={} elapsed_us={} iterations={} write_calls={} control_sent={} frame_written={} written={} response={} poll_total_us={} poll_max_us={} hook_total_us={} hook_max_us={} guard_total_us={} guard_max_us={}\n",
                        phase,
                        checkpoint,
                        state.start.elapsed().as_micros(),
                        state.iterations,
                        state.write_calls,
                        state.control_sent,
                        state.frame_written,
                        written,
                        response,
                        state.poll.total_us,
                        state.poll.max_us,
                        state.hook.total_us,
                        state.hook.max_us,
                        state.guard.total_us,
                        state.guard.max_us,
                    ),
                );
            }
        });
    }
}

#[cfg(test)]
pub(crate) mod handshake_hooks {
    use super::*;
    use std::cell::RefCell;
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Point {
        BeforePoll,
        AfterPoll,
        AfterGuard,
        BeforeWrite,
    }
    type Hook = Box<dyn FnMut(&Store, Point, OutboundOperation, bool)>;
    thread_local! { pub static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) }; }
    pub fn checkpoint(store: &Store, point: Point, operation: OutboundOperation, complete: bool) {
        HOOK.with_borrow_mut(|hook| {
            if let Some(hook) = hook {
                hook(store, point, operation, complete);
            }
        });
    }
}
