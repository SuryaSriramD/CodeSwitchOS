//! One original retained supervisor transport, including post-spawn setup errors.
//! No deserialization, clone, retry-launch, writer grant or reconciliation producer.
use crate::{
    admission::{supervisor_admission::SupervisorAdmission, AdmissionService, AdmitRequest},
    context_delivery::{
        ContextDeliveryService, DeliveryEvidenceKind, ObserveSupervisorContextCommand,
        SupervisorContextDeliveryObservation, SupervisorContextDeliveryTarget,
    },
    execution::{
        CoreSession, ExecutionAuthority, ExecutionCommand, ExecutionOperation, ObservedOutcome,
        SupervisorActionResultProof, SupervisorActionTarget,
    },
    native_transport::{NativeProtocol, NativeTransport, TransportError, TransportEvent},
    qualification::QualifiedSupervisorRegistration,
    supervisor_read_tools::LiveSupervisorReads,
    supervisor_request::{
        self, check_stop, child, denied, persist, value, PreparedSupervisorRequest, Record,
    },
    supervisor_result::{CompletedSupervisorResult, ResultReducer},
    Error, Result,
};
use codeswitch_providers::session::{
    CodexSession, OutboundFrame, OutboundOperation, SessionEvent, TurnIntent,
};
use codeswitch_runner::{RunnerBinding, RunnerClient, RunnerLaunch, RunnerScope, PROTOCOL_VERSION};
use codeswitch_storage::{CommitInventory, DispatchGuard, NewEvent};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
// Keep the original final authority gate through the bounded launch and owner
// handback, then release it before protocol attachment/polling. The closure must
// retain any actual returned runner on both success and setup failure.
fn with_prepared_launch_guard<T>(
    guard: DispatchGuard<'_>,
    stop: &AtomicBool,
    launch_and_retain: impl FnOnce() -> Result<T>,
) -> Result<T> {
    check_stop(stop)?;
    let result = launch_and_retain();
    drop(guard);
    result
}
#[path = "native_supervisor_reads.rs"]
mod read_router;
use read_router::ReadRouter;

const MAX_PENDING: usize = 512;
const TICK: Duration = Duration::from_millis(5);
/// Original owner. Ready is separate from the existence of this object.
pub struct PreparedNativeSupervisorTurn<'store, 'core> {
    admission: SupervisorAdmission<'store>,
    session: &'core CoreSession,
    record: Record,
    request: AdmitRequest,
    runner: Option<Box<RunnerClient>>,
    transport: Option<NativeTransport>,
    frame: Option<OutboundFrame>,
    stop: Arc<AtomicBool>,
    fenced: bool,
    drain_until: Option<Instant>,
    error: Option<String>,
    pending: VecDeque<TransportEvent>,
    pending_note: Option<Value>,
    ordinal: u64,
    reducer: Option<ResultReducer>,
    reads: Option<LiveSupervisorReads<'store, 'core>>,
    read_router: ReadRouter,
    pending_context: Option<ObserveSupervisorContextCommand>,
    pending_result: Option<ExecutionCommand>,
    pending_fence: Option<ExecutionCommand>,
    runner_pending:
        Option<std::result::Result<codeswitch_runner::ClientPoll, codeswitch_runner::ClientError>>,
    completed: Option<CompletedSupervisorResult>,
    result_recorded: bool,
}
impl<'store, 'core> PreparedNativeSupervisorTurn<'store, 'core> {
    pub(crate) fn prepare(
        service: AdmissionService<'store>,
        session: &'core CoreSession,
        prepared: &PreparedSupervisorRequest,
        registration: QualifiedSupervisorRegistration,
        stop: Arc<AtomicBool>,
    ) -> Result<Self> {
        let store = service.store_ref();
        check_stop(&stop)?;
        let configuration = registration.launch().clone();
        let admission = SupervisorAdmission::new(service, session, registration)?;
        let request = prepared.admit_request();
        let input = admission.prepare_turn(session, &request)?;
        if configuration.handshake_timeout.is_zero()
            || configuration.handshake_timeout > Duration::from_secs(30)
            || input.profile_hash != configuration.profile.digest()
        {
            return Err(denied("Invalid exact supervisor setup configuration"));
        }
        let protocol = CodexSession::new(configuration.profile.clone())
            .map_err(|_| denied("Supervisor protocol unavailable"))?;
        let launch = RunnerLaunch {
            protocol_version: PROTOCOL_VERSION,
            binding: RunnerBinding {
                core_instance: session.instance(),
                core_generation: session.generation(),
                run_id: prepared.record.view.run_id,
                action_id: prepared.record.view.action_id,
                dispatch_id: request.dispatch_id,
                runner_instance: prepared.record.view.runner_instance,
                scope: RunnerScope::Supervisor {
                    generation: prepared.record.view.run_generation,
                },
                authority_digest: input.binding.authority_digest.clone(),
            },
            command: configuration.command.clone(),
            policy: configuration.policy.clone(),
        };
        {
            let guard = admission.prepared_control_guard(session, &request, &launch)?;
            check_stop(&stop)?;
            let intent = json!({"requestId":prepared.record.view.request_id,"coreInstance":session.instance(),"coreGeneration":session.generation(),"launchDigest":supervisor_request::digest(&launch)?,"stage":"setupIntent","spawnObserved":false});
            let receipt = persist_setup_intent(
                store,
                &guard,
                prepared.record.view.project_id,
                prepared.record.view.request_id,
                &intent,
            )
            .map_err(persist)?;
            if receipt.duplicate {
                return Err(denied(
                    "Saved setup cannot recreate its original native owner",
                ));
            }
        }
        let mut owner = Self {
            admission,
            session,
            record: prepared.record.clone(),
            request,
            runner: None,
            transport: None,
            frame: None,
            stop,
            fenced: false,
            drain_until: None,
            error: None,
            pending: VecDeque::new(),
            pending_note: None,
            ordinal: 0,
            reducer: None,
            reads: None,
            read_router: ReadRouter::default(),
            pending_context: None,
            pending_result: None,
            pending_fence: None,
            runner_pending: None,
            completed: None,
            result_recorded: false,
        };
        // The owner is established before any process effect. Every subsequent
        // error or unwind is caught without dropping its actual runner/transport.
        let setup = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<()> {
            let guard = owner
                .admission
                .prepared_control_guard(session, &owner.request, &launch)?;
            with_prepared_launch_guard(guard, &owner.stop, || {
                match RunnerClient::launch_anchored_retained(
                    &configuration.helper_path,
                    launch,
                    owner.admission.directory_fd(),
                ) {
                    Ok(runner) => owner.runner = Some(Box::new(runner)),
                    Err((_error, runner)) => {
                        owner.runner = runner;
                        return Err(denied("Supervisor helper setup failed; process ownership is retained where obtained"));
                    }
                }
                Ok(())
            })?;
            let runner = owner.runner.take().expect("original launch owner");
            match NativeTransport::attach_retained(*runner, protocol.into()) {
                Ok(transport) => owner.transport = Some(transport),
                Err((_error, runner)) => {
                    owner.runner = Some(runner);
                    return Err(denied("Supervisor transport attachment failed"));
                }
            }
            let deadline = Instant::now() + configuration.handshake_timeout;
            for step in 0..3 {
                let NativeProtocol::Codex(protocol) = owner
                    .transport
                    .as_mut()
                    .expect("attached")
                    .protocol_mut()
                    .map_err(transport_error)?
                else {
                    return Err(denied("Unexpected supervisor protocol"));
                };
                let frame = match step {
                    0 => protocol.initialize(&configuration.app_version),
                    1 => protocol.initialized_notification(),
                    _ => protocol.open_session(None),
                }
                .map_err(|_| denied("Supervisor initialization frame unavailable"))?;
                owner.handshake(frame, deadline)?;
            }
            check_stop(&owner.stop)?;
            let frame = owner
                .transport
                .as_mut()
                .expect("attached")
                .prepare_turn(
                    TurnIntent::new(
                        input.binding,
                        &configuration.profile,
                        input.input,
                        supervisor_request::id(&owner.record.command.command_id, "clientMessage")
                            .to_string(),
                    )
                    .map_err(|_| denied("Supervisor input cannot be framed"))?,
                )
                .map_err(transport_error)?;
            owner.reducer = Some(ResultReducer::new(
                &frame,
                owner
                    .transport
                    .as_ref()
                    .expect("attached")
                    .native_session_id()
                    .ok_or_else(|| denied("Missing native session"))?,
            )?);
            owner.note("ready",json!({"frameDigest":frame.digest(),"nativeSessionId":owner.transport.as_ref().expect("attached").native_session_id()}))?;
            owner.frame = Some(frame);
            Ok(())
        }));
        match setup {
            Ok(Ok(())) => {}
            Ok(Err(error)) => owner.fail(error),
            Err(_) => owner.fail(denied("Supervisor setup owner caught an unwind")),
        }
        Ok(owner)
    }
    pub(crate) fn ready(&self) -> bool {
        !self.fenced
            && self.error.is_none()
            && self.frame.is_some()
            && !self.stop.load(Ordering::Acquire)
    }
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }
    pub(crate) fn persistence_pending(&self) -> bool {
        self.pending_note.is_some()
            || self.pending_context.is_some()
            || self.pending_result.is_some()
    }
    pub(crate) fn record(&self) -> &Record {
        &self.record
    }
    pub(crate) fn frame_digest(&self) -> Result<String> {
        Ok(self
            .frame
            .as_ref()
            .ok_or_else(|| denied("No original frame"))?
            .digest())
    }
    pub(crate) fn input(&self) -> Result<String> {
        Ok(self
            .admission
            .prepare_turn(self.session, &self.request)?
            .input)
    }
    pub(crate) fn remaining_runtime(&self) -> Duration {
        self.transport
            .as_ref()
            .map(|t| t.remaining_runtime())
            .unwrap_or(Duration::ZERO)
    }
    pub(crate) fn stop_control(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.stop)
    }
    pub(crate) fn poll_waiting(&mut self) -> Result<()> {
        if !self.ready() {
            return Err(denied("Supervisor owner cannot execute"));
        }
        self.collect()?;
        while let Some(event) = self.pending.front() {
            self.persist_event(event_summary(event))?;
            let event = self.pending.pop_front().expect("retained");
            if !matches!(
                event,
                TransportEvent::Started { .. } | TransportEvent::Stderr { .. }
            ) {
                return Err(denied(
                    "Unexpected supervisor event while awaiting User confirmation",
                ));
            }
        }
        let transport = self.transport.as_ref().expect("ready");
        let _guard = self.admission.prepared_control_guard(
            self.session,
            &self.request,
            transport.launch_spec(),
        )?;
        check_stop(&self.stop)
    }
    pub(crate) fn submit(&mut self, revision: u64, ack: Uuid) -> Result<()> {
        self.poll_waiting()?;
        self.request.expected_revision = revision;
        self.request.acknowledgment_id = Some(ack);
        let frame = self.frame.as_ref().expect("ready");
        let service = self.admission.service();
        let receipt = if let supervisor_request::SupervisorPurpose::Review { trigger_id, .. } =
            &self.record.command.purpose
        {
            let selection =
                crate::supervisor_triggers::SupervisorTriggerService::new(self.admission.store())
                    .select_review(
                    self.session,
                    trigger_id,
                    self.record.view.run_id,
                    self.record.view.action_id,
                )?;
            service.admit_triggered_review(self.session, &self.request, frame, &selection)?
        } else {
            service.admit(self.session, &self.request, frame)?
        };
        let permit = receipt
            .permit
            .ok_or_else(|| denied("Historical admission cannot recreate a submission permit"))?;
        let transport = self.transport.as_mut().expect("ready");
        let stop = &self.stop;
        self.reads =
            Some(
                service.submit_supervisor_with_reads(self.session, permit, frame, |bytes| {
                    check_stop(stop)?;
                    if bytes != frame.bytes() {
                        return Err(denied("Exact supervisor frame changed"));
                    }
                    transport.queue_turn(frame).map_err(transport_error)
                })?,
            );
        Ok(())
    }
    /// One bounded observation/write iteration. Any error leaves all owners and
    /// exact pending persistence commands on this original stack.
    pub(crate) fn drive_once(&mut self) -> Result<bool> {
        check_stop(&self.stop)?;
        if self.fenced || self.reads.is_none() {
            return Err(denied("No claimed supervisor owner"));
        }
        self.sync_context()?;
        self.collect()?;
        while let Some(event) = self.pending.front() {
            self.persist_event(event_summary(event))?;
            let event = self.pending.pop_front().expect("retained");
            if ReadRouter::handles(&event) {
                self.reducer
                    .as_mut()
                    .expect("ready")
                    .observe_accounted_read(&event)?;
                self.read_router.observe(&event)?;
            } else {
                self.reducer.as_mut().expect("ready").observe(&event)?;
            }
            self.sync_context()?;
        }
        if let Some((output, output_digest)) = self
            .reducer
            .as_ref()
            .expect("ready")
            .output(&self.record.command.purpose)?
        {
            if !self.read_router.settled() {
                let guard = self
                    .admission
                    .claimed_write_guard(self.session, &self.request)?;
                self.read_router.observe_only_wait(
                    self.reads
                        .as_ref()
                        .ok_or_else(|| denied("No original read owner"))?,
                    &self.stop,
                    guard,
                    || {
                        self.transport
                            .as_ref()
                            .expect("attached")
                            .remaining_runtime()
                    },
                )?;
                return Ok(false);
            }
            if self.completed.is_none() {
                self.note("result",json!({"outputDigest":output_digest,"output":codeswitch_storage::redact_value(&value(&output)?)}))?;
                self.completed = Some(CompletedSupervisorResult {
                    request_id: self.record.view.request_id,
                    core_instance: self.session.instance(),
                    core_generation: self.session.generation(),
                    output,
                    output_digest,
                    observation_command: child(
                        self.record.view.request_id,
                        &format!("observation{}", self.ordinal),
                    ),
                    result_command: child(self.record.view.request_id, "result"),
                });
            }
            self.persist_result()?;
            return Ok(true);
        }
        if let Some(request) = self.read_router.request_to_prepare().cloned() {
            let response = self
                .reads
                .as_ref()
                .ok_or_else(|| denied("No original read owner"))?
                .read_json(
                    &request
                        .call()
                        .core_request_json()
                        .map_err(|_| denied("Invalid supervisor read"))?,
                )?;
            let reply = self
                .transport
                .as_mut()
                .expect("attached")
                .prepare_supervisor_read_reply(&request, &response)
                .map_err(transport_error)?;
            self.read_router.prepared(reply, &response)?;
        }
        if let Some(intent) = self.read_router.intent() {
            self.note("readPrepared", intent)?;
            self.read_router.mark_persisted()?;
        }
        if let Some(reply) = self.read_router.frame_to_queue() {
            match self
                .transport
                .as_mut()
                .expect("attached")
                .queue_control(reply)
            {
                Ok(()) => self.read_router.mark_queued()?,
                Err(TransportError::Busy) => {}
                Err(e) => return Err(transport_error(e)),
            }
        }
        let transport = self.transport.as_mut().expect("attached");
        let frame = self.frame.as_ref().expect("ready");
        let stop = &self.stop;
        let guard = self
            .admission
            .claimed_write_guard(self.session, &self.request)?;
        check_stop(stop)?;
        self.reads
            .as_ref()
            .ok_or_else(|| denied("No original read owner"))?
            .revalidate_for_delivery(&guard)?;
        let reads = &self.read_router;
        if transport.remaining_runtime().is_zero() {
            return Err(denied("Supervisor turn deadline expired"));
        }
        transport
            .write_next_chunk(|chunk| {
                if stop.load(Ordering::Acquire)
                    || !(if chunk.operation() == OutboundOperation::SupervisorReadReply {
                        reads.validate_chunk(chunk)
                    } else {
                        chunk.operation() == OutboundOperation::StartTurn
                            && chunk.frame_bytes() == frame.bytes()
                            && chunk.binding() == frame.binding()
                            && chunk.wire_digest() == frame.digest()
                    })
                {
                    return Err(TransportError::AuthorityRevoked);
                }
                Ok(guard)
            })
            .map_err(transport_error)?;
        Ok(false)
    }
    pub(crate) fn apply_completed(
        &mut self,
        service: &crate::service::CoordinatorService,
    ) -> Result<()> {
        check_stop(&self.stop)?;
        if !self.result_recorded {
            return Err(denied("Native result receipt is pending"));
        }
        crate::supervisor_result::apply_result(
            service,
            self.session,
            &self.record,
            self.completed
                .as_ref()
                .ok_or_else(|| denied("No authentic completed output"))?,
        )
    }
    pub(crate) fn fail(&mut self, error: Error) {
        self.error = Some(
            match error {
                Error::Persistence(_) => {
                    "Supervisor persistence is unresolved; original owner retained"
                }
                _ => "Supervisor attempt stopped; inspect retained evidence",
            }
            .into(),
        );
        self.fence();
    }
    pub(crate) fn fence(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.fenced = true;
        if self.drain_until.is_none() {
            self.drain_until = Some(Instant::now() + Duration::from_secs(3));
        }
        if let Some(transport) = self.transport.as_mut() {
            let _ = transport.cancel();
        }
        if let Some(runner) = self.runner.as_mut() {
            let _ = runner.cancel();
        }
        // No reconciliation or reservation release. Failure is retained by the
        // broker; this operation is an idempotent safety fence, not cleanup proof.
        let authority = ExecutionAuthority::new(self.admission.store());
        if self.pending_fence.is_none() {
            if let Ok(snapshot) = authority.snapshot() {
                self.pending_fence = Some(ExecutionCommand {
                    command_id: child(self.record.view.request_id, "fence"),
                    expected_revision: snapshot.revision,
                    operation: ExecutionOperation::FenceSupervisor {
                        run_id: self.record.view.run_id,
                        generation: self.record.view.run_generation,
                        runner_instance: self.record.view.runner_instance,
                    },
                });
            }
        }
        if let Some(command) = &self.pending_fence {
            let _ = authority.execute(self.session, command);
        }
    }
    pub(crate) fn poll_stopped(&mut self) {
        if !self.fenced
            || self.pending.len() > MAX_PENDING - 256
            || self.drain_until.is_none_or(|d| Instant::now() >= d)
        {
            return;
        }
        if let Some(note) = self.pending_note.as_ref() {
            let original = note["event"].clone();
            if self.persist_event(original).is_err() {
                return;
            }
        }
        if self.pending.is_empty() {
            if let Some(transport) = self.transport.as_mut() {
                self.pending.extend(transport.poll());
            }
        }
        if self.runner_pending.is_none() {
            if let Some(runner) = self.runner.as_mut() {
                self.runner_pending = Some(runner.poll(Duration::ZERO));
            }
        }
        if let Some(event) = &self.runner_pending {
            if matches!(event, Ok(codeswitch_runner::ClientPoll::Pending)) {
                self.runner_pending = None;
            }
        }
        if let Some(event) = &self.runner_pending {
            let note = runner_summary(event);
            if self.persist_event(note).is_ok() {
                self.runner_pending = None;
            } else {
                return;
            }
        }
        // Never discard pending native facts or turn terminal into quiescence.
        while let Some(event) = self.pending.front() {
            if self.persist_event(event_summary(event)).is_err() {
                break;
            }
            self.pending.pop_front();
        }
    }
    fn handshake(&mut self, frame: OutboundFrame, deadline: Instant) -> Result<()> {
        let operation = frame.operation();
        let wire = frame.digest();
        if !matches!(
            operation,
            OutboundOperation::Initialize
                | OutboundOperation::Initialized
                | OutboundOperation::OpenSession
        ) {
            return Err(denied("Invalid supervisor setup operation"));
        }
        self.transport
            .as_mut()
            .expect("attached")
            .queue_control(&frame)
            .map_err(transport_error)?;
        let (mut written, mut response) = (false, operation == OutboundOperation::Initialized);
        while !(written && response) {
            check_stop(&self.stop)?;
            if Instant::now() >= deadline {
                return Err(denied("Supervisor initialization timed out"));
            }
            self.collect()?;
            while let Some(event) = self.pending.front() {
                self.persist_event(event_summary(event))?;
                match self.pending.pop_front().expect("retained") {
                    TransportEvent::Started { .. } | TransportEvent::Stderr { .. } => {}
                    TransportEvent::FrameWritten(receipt)
                        if receipt.operation == operation && receipt.wire_digest == wire =>
                    {
                        written = true
                    }
                    TransportEvent::Session {
                        event: SessionEvent::Initialized,
                        ..
                    } if operation == OutboundOperation::Initialize => response = true,
                    TransportEvent::Session {
                        event: SessionEvent::SessionOpened { resumed: false, .. },
                        ..
                    } if operation == OutboundOperation::OpenSession => response = true,
                    _ => {
                        return Err(denied(
                            "Supervisor initialization produced an unexpected event",
                        ))
                    }
                }
            }
            let transport = self.transport.as_mut().expect("attached");
            let guard = self.admission.prepared_control_guard(
                self.session,
                &self.request,
                transport.launch_spec(),
            )?;
            check_stop(&self.stop)?;
            if Instant::now() >= deadline {
                return Err(denied("Supervisor initialization timed out"));
            }
            let stop = &self.stop;
            transport
                .write_next_chunk(|chunk| {
                    if stop.load(Ordering::Acquire)
                        || Instant::now() >= deadline
                        || chunk.operation() != operation
                        || chunk.wire_digest() != wire
                    {
                        return Err(TransportError::AuthorityRevoked);
                    }
                    Ok(guard)
                })
                .map_err(transport_error)?;
            if !(written && response) {
                thread::sleep(TICK);
            }
        }
        Ok(())
    }
    fn collect(&mut self) -> Result<()> {
        if self.pending_note.is_some() || !self.pending.is_empty() {
            return Ok(());
        }
        let events = self
            .transport
            .as_mut()
            .ok_or_else(|| denied("No original supervisor transport"))?
            .poll();
        if events.len() > MAX_PENDING {
            return Err(denied("Supervisor observation capacity exceeded"));
        }
        self.pending.extend(events);
        Ok(())
    }
    fn note(&mut self, kind: &str, data: Value) -> Result<()> {
        self.persist_event(json!({"kind":kind,"data":data}))
    }
    fn persist_event(&mut self, event: Value) -> Result<()> {
        if self
            .pending_note
            .as_ref()
            .is_some_and(|pending| pending["event"] != event)
        {
            return Err(denied(
                "A different original observation is pending persistence",
            ));
        }
        if self.pending_note.is_none() {
            if self.ordinal >= 1024 {
                return Err(denied("Supervisor observation journal is full"));
            }
            let mut note = json!({"ordinal":self.ordinal+1,"requestId":self.record.view.request_id,"coreInstance":self.session.instance(),"coreGeneration":self.session.generation(),"event":event});
            if let Some(digest) = note.pointer("/event/data/outputDigest").cloned() {
                note["outputDigest"] = digest;
            }
            self.pending_note = Some(note);
        }
        let note = self.pending_note.as_ref().expect("staged");
        let command = child(
            self.record.view.request_id,
            &format!("observation{}", self.ordinal + 1),
        );
        let key = format!(
            "supervisor.native.evidence.v1.{}",
            self.record.view.request_id
        );
        let result = persist_observation(
            self.admission.store(),
            self.record.view.project_id,
            self.record.view.request_id,
            self.ordinal,
            note,
        );
        if let Err(error) = result {
            if self
                .admission
                .store()
                .load_command_projection(&key, &command)
                .map_err(persist)?
                .as_ref()
                != Some(note)
            {
                return Err(persist(error));
            }
        }
        self.ordinal += 1;
        self.pending_note = None;
        Ok(())
    }
    fn sync_context(&mut self) -> Result<()> {
        let reducer = self.reducer.as_ref().expect("ready");
        if !reducer.included {
            return Ok(());
        }
        let service = ContextDeliveryService::new(self.admission.store());
        if let Some(command) = self.pending_context.as_ref() {
            service.observe_supervisor(self.session, command)?;
            self.pending_context = None;
        }
        for accepted in [false, true] {
            let current = service
                .supervisor_snapshot(self.record.view.run_id, self.record.view.action_id)?
                .ok_or_else(|| denied("Supervisor context disappeared"))?
                .record;
            if (!accepted
                && current
                    .evidence
                    .iter()
                    .any(|e| matches!(e.kind, DeliveryEvidenceKind::Included { .. })))
                || (accepted
                    && (self.reducer.as_ref().expect("ready").accepted.is_none()
                        || current.evidence.iter().any(|e| {
                            matches!(e.kind, DeliveryEvidenceKind::ProviderAccepted { .. })
                        })))
            {
                continue;
            }
            if self.pending_context.is_none() {
                let target = SupervisorContextDeliveryTarget {
                    run_id: self.record.view.run_id,
                    action_id: self.record.view.action_id,
                    dispatch_id: self.request.dispatch_id,
                    runner_instance: self.record.view.runner_instance,
                    run_generation: self.record.view.run_generation,
                    recipient_id: self.record.view.supervisor_id.to_string(),
                    manifest_hash: self.record.view.context_hash.clone(),
                };
                let label = if accepted { "accepted" } else { "included" };
                let evidence = supervisor_request::id(&self.record.command.command_id, label);
                let sequence = current.evidence.last().map_or(1, |e| e.sequence + 1);
                let observation = if accepted {
                    SupervisorContextDeliveryObservation::provider_accepted(
                        self.session,
                        target,
                        self.reducer
                            .as_ref()
                            .expect("ready")
                            .accepted
                            .clone()
                            .expect("accepted"),
                        evidence,
                        sequence,
                    )
                } else {
                    SupervisorContextDeliveryObservation::included(
                        self.session,
                        target,
                        &current.package.provider_input,
                        evidence,
                        sequence,
                    )
                };
                self.pending_context = Some(ObserveSupervisorContextCommand {
                    command_id: child(self.record.view.request_id, label),
                    expected_revision: current.revision,
                    observation,
                });
            }
            service
                .observe_supervisor(self.session, self.pending_context.as_ref().expect("staged"))?;
            self.pending_context = None;
        }
        Ok(())
    }
    fn persist_result(&mut self) -> Result<()> {
        if self.result_recorded {
            return Ok(());
        }
        let authority = ExecutionAuthority::new(self.admission.store());
        if self.pending_result.is_none() {
            self.pending_result = Some(ExecutionCommand {
                command_id: child(self.record.view.request_id, "result"),
                expected_revision: authority.snapshot()?.revision,
                operation: ExecutionOperation::RecordSupervisorResult {
                    proof: SupervisorActionResultProof::observed(
                        self.session,
                        SupervisorActionTarget {
                            run_id: self.record.view.run_id,
                            generation: self.record.view.run_generation,
                            runner_instance: self.record.view.runner_instance,
                            action_id: self.record.view.action_id,
                            dispatch_id: Some(self.request.dispatch_id),
                        },
                        ObservedOutcome::Succeeded,
                        supervisor_request::id(&self.record.command.command_id, "resultEvidence"),
                    ),
                },
            });
        }
        authority.execute(self.session, self.pending_result.as_ref().expect("staged"))?;
        self.pending_result = None;
        self.result_recorded = true;
        Ok(())
    }
}
fn event_summary(event: &TransportEvent) -> Value {
    match event {
        TransportEvent::Started { process_id } => json!({"kind":"started","processId":process_id}),
        TransportEvent::FrameWritten(f) => {
            json!({"kind":"frameWritten","operation":format!("{:?}",f.operation),"binding":f.binding,"wireDigest":f.wire_digest,"inputDigest":f.input_digest,"bytes":f.byte_count,"firstControlSequence":f.first_control_sequence,"lastControlSequence":f.last_control_sequence,"sourceSequence":f.last_result_sequence})
        }
        TransportEvent::Session {
            source_sequence,
            event,
        } => {
            json!({"kind":"session","sourceSequence":source_sequence,"event":session_summary(event)})
        }
        TransportEvent::Stderr {
            source_sequence,
            bytes,
        } => {
            json!({"kind":"stderr","sourceSequence":source_sequence,"bytes":bytes.len(),"rawRetained":false})
        }
        TransportEvent::Fault(error) => json!({"kind":"fault","category":error.to_string()}),
        TransportEvent::Terminal(t) => {
            json!({"kind":"terminal","binding":t.binding,"quiescenceVerified":false})
        }
    }
}
fn session_summary(event: &SessionEvent) -> Value {
    use codeswitch_providers::protocol::EventBody;
    use sha2::{Digest, Sha256};
    match event {
        SessionEvent::Initialized => json!({"kind":"initialized"}),
        SessionEvent::SessionOpened {
            native_session_id,
            resumed,
        } => json!({"kind":"sessionOpened","session":native_session_id,"resumed":resumed}),
        SessionEvent::ProviderAccepted {
            binding,
            native_turn_id,
            input_digest,
        } => {
            json!({"kind":"providerAccepted","binding":binding,"turn":native_turn_id,"inputDigest":input_digest})
        }
        SessionEvent::InputEchoed {
            binding,
            input_digest,
        } => json!({"kind":"inputEchoed","binding":binding,"inputDigest":input_digest}),
        SessionEvent::Observed { binding, event } => {
            let body = match &event.body {
                EventBody::TextDelta { text }
                | EventBody::MessageCompleted { text }
                | EventBody::InputObserved { text } => {
                    json!({"kind":match &event.body {EventBody::TextDelta{..}=>"textDelta",EventBody::MessageCompleted{..}=>"messageCompleted",_=>"inputObserved"},"bytes":text.len(),"sha256":format!("{:x}",Sha256::digest(text.as_bytes())),"rawRetained":false})
                }
                other => codeswitch_storage::redact_value(
                    &serde_json::to_value(other).unwrap_or(Value::Null),
                ),
            };
            json!({"kind":"observed","binding":binding,"session":event.native_session_id,"turn":event.native_turn_id,"item":event.native_item_id,"body":body})
        }
        SessionEvent::SupervisorRead(event) => {
            let c = event.call();
            let phase = match event {
                codeswitch_providers::session::SupervisorReadEvent::Started(_) => "started",
                codeswitch_providers::session::SupervisorReadEvent::Requested(_) => "requested",
                codeswitch_providers::session::SupervisorReadEvent::Completed(_) => "completed",
                codeswitch_providers::session::SupervisorReadEvent::Resolved(_) => "resolved",
            };
            json!({"kind":"supervisorRead","phase":phase,"binding":c.binding(),"session":c.session_id(),"turn":c.turn_id(),"callId":c.call_id(),"tool":c.tool(),"argumentDigest":c.argument_digest(),"rawArgumentsRetained":false})
        }
        SessionEvent::WorkerRead(event) => {
            let call = event.call();
            json!({"kind":"unexpectedWorkerRead","binding":call.binding(),"argumentDigest":call.argument_digest(),"responseAvailable":false})
        }
        SessionEvent::InputRequested(request) => {
            json!({"kind":"unexpectedInputRequest","binding":request.binding(),"requestDigest":request.request_digest(),"responseAvailable":false})
        }
        SessionEvent::InputRequestResolved {
            binding,
            request_digest,
            ..
        } => {
            json!({"kind":"unexpectedInputRequestCleared","binding":binding,"requestDigest":request_digest,"answerSent":false})
        }
        SessionEvent::ApprovalRequested(request) => {
            json!({"kind":"approvalBlocked","binding":request.binding,"requestDigest":request.request_digest})
        }
        SessionEvent::ApprovalResolved { binding, .. } => {
            json!({"kind":"unexpectedApproval","binding":binding})
        }
        SessionEvent::InterruptAccepted { binding } => {
            json!({"kind":"interruptAccepted","binding":binding})
        }
        SessionEvent::RequestFailed { binding, operation } => {
            json!({"kind":"requestFailed","binding":binding,"operation":format!("{operation:?}")})
        }
        SessionEvent::Unsupported {
            event_type,
            request_id,
        } => {
            json!({"kind":"unsupported","nameDigest":format!("{:x}",Sha256::digest(event_type.as_bytes())),"hasRequestId":request_id.is_some()})
        }
    }
}
fn runner_summary(
    event: &std::result::Result<codeswitch_runner::ClientPoll, codeswitch_runner::ClientError>,
) -> Value {
    use codeswitch_runner::ClientPoll;
    match event {
        Ok(ClientPoll::Pending) => json!({"kind":"runnerPending"}),
        Ok(ClientPoll::Started { process_id }) => {
            json!({"kind":"runnerStarted","processId":process_id})
        }
        Ok(ClientPoll::Output {
            sequence,
            stream,
            bytes,
        }) => {
            json!({"kind":"runnerOutput","sequence":sequence,"stream":format!("{stream:?}"),"bytes":bytes.len(),"rawRetained":false})
        }
        Ok(ClientPoll::InputWritten {
            sequence,
            control_sequence,
            byte_count,
        }) => {
            json!({"kind":"runnerInputWritten","sequence":sequence,"controlSequence":control_sequence,"bytes":byte_count})
        }
        Ok(ClientPoll::InputClosed {
            sequence,
            control_sequence,
        }) => {
            json!({"kind":"runnerInputClosed","sequence":sequence,"controlSequence":control_sequence})
        }
        Ok(ClientPoll::Terminal(t)) => {
            json!({"kind":"runnerTerminal","binding":t.binding,"quiescenceVerified":false})
        }
        Err(error) => json!({"kind":"runnerFault","category":error.to_string()}),
    }
}
// Fixed metadata publishers only. Neither original receipt reconstructs the
// native supervisor, dispatches input, or settles its retained effects.
fn persist_setup_intent(
    store: &codeswitch_storage::Store,
    gate: &DispatchGuard<'_>,
    project: Uuid,
    request: Uuid,
    intent: &Value,
) -> codeswitch_storage::Result<codeswitch_storage::CommitResult> {
    store.commit_with_inventory_with_dispatch(
        gate,
        &format!("supervisor.native.setup.v1.{request}"),
        0,
        &child(request, "setup"),
        intent,
        &[NewEvent::new(
            project.to_string(),
            "supervisorSetupIntent",
            intent.clone(),
        )],
        &[],
        &[],
        &CommitInventory::project(&project.to_string(), 1),
    )
}
fn persist_observation(
    store: &codeswitch_storage::Store,
    project: Uuid,
    request: Uuid,
    ordinal: u64,
    note: &Value,
) -> codeswitch_storage::Result<codeswitch_storage::CommitResult> {
    store.commit_with_inventory(
        &format!("supervisor.native.evidence.v1.{request}"),
        ordinal,
        &child(request, &format!("observation{}", ordinal + 1)),
        note,
        &[NewEvent::new(
            project.to_string(),
            "supervisorNativeObserved",
            note.clone(),
        )],
        &[],
        &[],
        &CommitInventory::project(&project.to_string(), 1),
    )
}
fn transport_error(_: TransportError) -> Error {
    denied("Supervisor native transport is unavailable")
}
#[cfg(test)]
#[path = "native_supervisor_tests.rs"]
mod tests;
