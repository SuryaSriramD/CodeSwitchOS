//! Same-turn worker reads. Only the original successful submission owns this
//! controller; durable observations cannot recreate its reader, capsule or frame.
use super::*;
use crate::{
    admission::{
        worker_context_reads::{LiveWorkerReads, PreparedWorkerRead},
        AdmissionService,
    },
    native_transport::{ChunkWrite, FrameWritten},
};
use codeswitch_providers::session::{
    WorkerReadCall, WorkerReadEvent, WorkerReadRequest, MAX_WORKER_READ_CALLS,
};
use codeswitch_storage::DispatchGuard;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

pub(super) struct ReadController<'store, 'core> {
    owner: LiveWorkerReads<'store, 'core>,
    queue: ReadQueue,
    prepared: Option<PreparedReply>,
    _failed_preparation: Option<PreparedWorkerRead>,
    observations: VecDeque<ReadObservation>,
    stopped: bool,
    stop_pending: bool,
    order: ControlOrder,
}
/// Priority follows actual queue acquisitions, not polling cadence. Retaining
/// this state while Busy prevents a fixed-duration frame from phase-locking all
/// free opportunities onto the same lane.
#[derive(Default)]
struct ControlOrder {
    next: u8,
}
impl ControlOrder {
    fn first(&self) -> u8 {
        self.next
    }
    fn selected(&mut self, before: Option<OutboundOperation>, after: Option<OutboundOperation>) {
        if before.is_some() {
            return;
        }
        self.next = match after {
            Some(OutboundOperation::WorkerReadReply) => 1,
            Some(OutboundOperation::ApprovalReply) => 2,
            Some(OutboundOperation::InputReply) => 0,
            _ => return,
        };
    }
}
#[derive(Default)]
struct ReadQueue {
    calls: BTreeMap<String, ReadCall>,
    waiting: VecDeque<String>,
}
struct ReadCall {
    call: WorkerReadCall,
    request: Option<WorkerReadRequest>,
    deadline: Instant,
    deadline_ms: u64,
    queued: bool,
    written: bool,
    completed: bool,
    resolved: bool,
}
struct PreparedReply {
    capsule: PreparedWorkerRead,
    frame: OutboundFrame,
    prepared: Option<ReadProof>,
    queued: Option<ReadProof>,
}
struct ReadProof {
    revision: u64,
    kind: &'static str,
    payload: Value,
}
struct ReadObservation {
    kind: &'static str,
    payload: Value,
    effect: ReadEffect,
    revision: Option<u64>,
}
#[derive(Clone)]
enum ReadEffect {
    None,
    Prepared,
    Queued,
    Written(String),
    Stopped,
}
impl<'store, 'core> ReadController<'store, 'core> {
    pub(super) fn new(owner: LiveWorkerReads<'store, 'core>) -> Self {
        Self {
            owner,
            queue: ReadQueue::default(),
            prepared: None,
            _failed_preparation: None,
            observations: VecDeque::new(),
            stopped: false,
            stop_pending: false,
            order: ControlOrder::default(),
        }
    }
    pub(super) fn pending(&self) -> bool {
        !self.observations.is_empty() || self.stop_pending
    }
    pub(super) fn stop(&mut self) {
        if !self.stopped {
            self.stop_pending = !self.queue.calls.is_empty();
        }
        self.stopped = true;
    }
    pub(super) fn first_lane(&self) -> u8 {
        self.order.first()
    }
    pub(super) fn queue_selected(
        &mut self,
        before: Option<OutboundOperation>,
        after: Option<OutboundOperation>,
    ) {
        self.order.selected(before, after);
    }
    fn note(&mut self, kind: &'static str, payload: Value, effect: ReadEffect) -> Result<()> {
        if self.observations.len() >= MAX_PENDING_OBSERVATIONS {
            return Err(invalid());
        }
        self.observations.push_back(ReadObservation {
            kind,
            payload,
            effect,
            revision: None,
        });
        Ok(())
    }
}
impl ReadQueue {
    fn current(&self) -> Result<()> {
        for call in self.calls.values() {
            if !(call.written && call.completed)
                && (Instant::now() >= call.deadline || now() >= call.deadline_ms)
            {
                return Err(denied("Original worker read deadline expired"));
            }
        }
        Ok(())
    }
    fn request(&self) -> Option<&WorkerReadRequest> {
        self.waiting
            .front()
            .and_then(|id| self.calls.get(id))
            .and_then(|c| c.request.as_ref())
    }
    fn started(&mut self, call: WorkerReadCall, duration: Duration) -> Result<()> {
        if duration.is_zero()
            || self.calls.len() >= MAX_WORKER_READ_CALLS
            || self.calls.contains_key(call.call_id())
        {
            return Err(invalid());
        }
        self.calls.insert(
            call.call_id().into(),
            ReadCall {
                call,
                request: None,
                deadline: Instant::now() + duration,
                deadline_ms: now().saturating_add(duration.as_millis() as u64),
                queued: false,
                written: false,
                completed: false,
                resolved: false,
            },
        );
        Ok(())
    }
    fn requested(&mut self, request: WorkerReadRequest) -> Result<()> {
        let call = self
            .calls
            .get_mut(request.call().call_id())
            .ok_or_else(invalid)?;
        if call.call != *request.call() || call.request.is_some() || call.completed || call.resolved
        {
            return Err(invalid());
        }
        self.waiting.push_back(call.call.call_id().into());
        call.request = Some(request);
        Ok(())
    }
    fn completed(&mut self, call: WorkerReadCall) -> Result<()> {
        let saved = self.calls.get_mut(call.call_id()).ok_or_else(invalid)?;
        if saved.call != call || !saved.queued || saved.completed {
            return Err(invalid());
        }
        saved.completed = true;
        Ok(())
    }
    fn resolved(&mut self, request: &WorkerReadRequest) -> Result<()> {
        let saved = self
            .calls
            .get_mut(request.call().call_id())
            .ok_or_else(invalid)?;
        if saved.call != *request.call()
            || saved.resolved
            || !saved
                .request
                .as_ref()
                .is_some_and(|r| same_request(r, request))
        {
            return Err(invalid());
        }
        saved.resolved = true;
        Ok(())
    }
    fn written(&mut self, id: &str) -> Result<()> {
        if self.waiting.front().map(String::as_str) != Some(id) {
            return Err(invalid());
        }
        let call = self.calls.get_mut(id).ok_or_else(invalid)?;
        if !call.queued || call.written {
            return Err(invalid());
        }
        call.written = true;
        self.waiting.pop_front();
        Ok(())
    }
}

impl ManagedNativeTurn<'_, '_, '_> {
    fn read_duration(&self) -> Result<Duration> {
        let _gate = self
            .admission
            .claimed_write_guard(self.session, self.target.dispatch_id)?;
        let snapshot = AdmissionService::new(self.admission.store()).snapshot()?;
        let attempt = snapshot
            .attempts
            .get(&self.target.dispatch_id)
            .ok_or_else(invalid)?;
        let profile = snapshot
            .profiles
            .get(&attempt.profile_id)
            .ok_or_else(invalid)?;
        let mut remaining = self
            .transport
            .remaining_runtime()
            .min(Duration::from_secs(60))
            .min(Duration::from_millis(
                profile.expires_at_ms.saturating_sub(now()),
            ));
        if let Some(id) = attempt.acknowledged_by {
            remaining = remaining.min(Duration::from_millis(
                snapshot
                    .acknowledgments
                    .get(&id)
                    .ok_or_else(invalid)?
                    .expires_at_ms
                    .saturating_sub(now()),
            ));
        }
        if remaining.is_zero() {
            return Err(denied("Original worker read deadline expired"));
        }
        Ok(remaining)
    }
    pub(super) fn route_read_observation(
        &mut self,
        event: TransportEvent,
    ) -> Result<Option<TransportEvent>> {
        match event {
            TransportEvent::Session {
                source_sequence,
                event: SessionEvent::WorkerRead(event),
            } => {
                self.check_binding(event.call().binding())?;
                if self.reads.is_none() {
                    return Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::WorkerRead(event),
                    }));
                }
                // Mint the monotonic budget once at the first actual started
                // notification. Waiting for Requested or another reply never renews it.
                let duration = if matches!(&event, WorkerReadEvent::Started(_)) {
                    Some(self.read_duration()?)
                } else {
                    None
                };
                let reads = self.reads.as_mut().expect("checked");
                let mut payload = call_evidence(event.call());
                payload["sourceSequence"] = json!(source_sequence);
                let kind = match event {
                    WorkerReadEvent::Started(call) => {
                        if reads.stopped {
                            return Err(invalid());
                        }
                        let id = call.call_id().to_owned();
                        reads.queue.started(call, duration.expect("started"))?;
                        payload["deadlineMs"] = json!(reads.queue.calls[&id].deadline_ms);
                        "workerReadStarted"
                    }
                    WorkerReadEvent::Requested(request) => {
                        if reads.stopped {
                            return Err(invalid());
                        }
                        payload["rpcId"] = json!(request.request_id());
                        reads.queue.requested(request)?;
                        "workerReadRequested"
                    }
                    WorkerReadEvent::Completed(call) => {
                        reads.queue.completed(call)?;
                        "workerReadCompleted"
                    }
                    WorkerReadEvent::Resolved(request) => {
                        reads.queue.resolved(&request)?;
                        payload["rpcId"] = json!(request.request_id());
                        "workerReadResolved"
                    }
                };
                reads.note(kind, payload, ReadEffect::None)?;
                Ok(None)
            }
            TransportEvent::FrameWritten(written)
                if written.operation == OutboundOperation::WorkerReadReply =>
            {
                let reads = self.reads.as_mut().ok_or_else(invalid)?;
                let prepared = reads.prepared.as_ref().ok_or_else(invalid)?;
                let request = reads.queue.request().ok_or_else(invalid)?;
                validate_written(prepared, request, &written)?;
                let id = request.call().call_id().to_owned();
                reads.note("workerReadWritten", json!({
                    "callId":id,"frameId":written.frame_id,"wireDigest":written.wire_digest,
                    "bytes":written.byte_count,"firstControlSequence":written.first_control_sequence,
                    "lastControlSequence":written.last_control_sequence,"sourceSequence":written.last_result_sequence,
                    "inputWritten":true,"providerAccepted":false,"startupContextChanged":false,
                }), ReadEffect::Written(id))?;
                Ok(None)
            }
            other => Ok(Some(other)),
        }
    }
    pub(super) fn flush_read_observations(&mut self) -> Result<()> {
        loop {
            let Some(reads) = self.reads.as_mut() else {
                return Ok(());
            };
            if reads.observations.is_empty() && reads.stop_pending {
                reads.note("workerReadsStopped", json!({"invalidated":true,"effects":"unknown",
                    "writtenCalls":reads.queue.calls.iter().filter_map(|(id,c)|c.written.then_some(id)).collect::<Vec<_>>(),
                    "unwrittenCalls":reads.queue.calls.iter().filter_map(|(id,c)|(!c.written).then_some(id)).collect::<Vec<_>>(),
                    "executionAvailable":false,"quiescenceObserved":false}), ReadEffect::Stopped)?;
            }
            let Some(observation) = reads.observations.front_mut() else {
                return Ok(());
            };
            if observation.revision.is_none() {
                observation.revision =
                    Some(self.record.revision.checked_add(1).ok_or_else(invalid)?);
                let kind = observation.kind;
                let payload = observation.payload.clone();
                // Mark begun before the real commit. A lost ACK keeps both the
                // exact native pending commit and this original effect retained.
                self.persist(kind, payload)?;
            } else {
                self.flush_pending()?;
            }
            let reads = self.reads.as_mut().expect("retained");
            let observation = reads.observations.front().expect("retained");
            let proof = ReadProof {
                revision: observation.revision.ok_or_else(invalid)?,
                kind: observation.kind,
                payload: redact_value(&observation.payload),
            };
            authenticate(self.admission.store(), &self.record, &proof)?;
            let effect = observation.effect.clone();
            match effect {
                ReadEffect::None => {}
                ReadEffect::Prepared => {
                    reads.prepared.as_mut().ok_or_else(invalid)?.prepared = Some(proof)
                }
                ReadEffect::Queued => {
                    reads.prepared.as_mut().ok_or_else(invalid)?.queued = Some(proof)
                }
                ReadEffect::Written(id) => {
                    let pending = reads.prepared.as_ref().ok_or_else(invalid)?;
                    reads.owner.record_written(&pending.capsule)?;
                    reads.queue.written(&id)?;
                    reads.prepared = None;
                }
                ReadEffect::Stopped => reads.stop_pending = false,
            }
            reads.observations.pop_front();
        }
    }
    pub(super) fn prepare_read_responses(&mut self) -> Result<()> {
        self.flush_read_observations()?;
        if self.stopping || self.record.terminal.is_some() {
            return Ok(());
        }
        let Some(reads) = self.reads.as_mut() else {
            return Ok(());
        };
        if reads.stopped {
            return Err(invalid());
        }
        reads.queue.current()?;
        for call in reads.queue.calls.values().filter(|c| !c.written) {
            if call.resolved || call.completed {
                if !call.queued {
                    return Err(invalid());
                }
            } else if let Some(request) = &call.request {
                self.transport
                    .validate_worker_read_request_current(request)
                    .map_err(transport_error)?;
            }
        }
        if self.transport.remaining_runtime().is_zero() {
            return Err(denied("Original worker read deadline expired"));
        }
        let Some(request) = reads.queue.request().cloned() else {
            return Ok(());
        };
        let call = reads
            .queue
            .calls
            .get(request.call().call_id())
            .ok_or_else(invalid)?;
        // A completed/resolved queued request can only await its original late receipt.
        // No fresh frame/claim is prepared and no historical receipt is inferred.
        if call.resolved || call.completed {
            if !call.queued {
                return Err(invalid());
            }
            let guard = self
                .admission
                .claimed_write_guard(self.session, self.target.dispatch_id)?;
            let prepared = reads.prepared.as_ref().ok_or_else(invalid)?;
            reads
                .owner
                .revalidate_for_delivery(&guard, &prepared.capsule)?;
            authenticate(
                self.admission.store(),
                &self.record,
                prepared.prepared.as_ref().ok_or_else(invalid)?,
            )?;
            authenticate(
                self.admission.store(),
                &self.record,
                prepared.queued.as_ref().ok_or_else(invalid)?,
            )?;
            return Ok(());
        }
        if reads.prepared.is_none() {
            let capsule = reads.owner.prepare(&self.admission, &request)?;
            let frame = match self
                .transport
                .prepare_worker_read_reply(&request, capsule.response_json())
            {
                Ok(frame) => frame,
                Err(error) => {
                    reads._failed_preparation = Some(capsule);
                    return Err(transport_error(error));
                }
            };
            // Retain the actual capsule/frame even if a subsequent identity or
            // persistence check fails. Stop must not turn an uncertain sample
            // into permission to prepare the same request again.
            reads.prepared = Some(PreparedReply {
                capsule,
                frame,
                prepared: None,
                queued: None,
            });
            let prepared = reads.prepared.as_ref().expect("retained");
            let capsule = &prepared.capsule;
            let frame = &prepared.frame;
            let metadata = frame.worker_read_reply().ok_or_else(invalid)?;
            if !capsule.matches_request(&request)
                || !same_request(metadata.request(), &request)
                || capsule.response_digest() != metadata.response_digest()
                || metadata.response_digest() != wrapped_digest(capsule.response_json())?
            {
                return Err(invalid());
            }
            let mut payload = call_evidence(request.call());
            payload["rpcId"] = json!(request.request_id());
            payload["responseDigest"] = json!(capsule.response_digest());
            payload["wireDigest"] = json!(frame.digest());
            payload["wireBytes"] = json!(frame.bytes().len());
            payload["profileDigest"] = json!(frame.profile_digest());
            payload["readEvidence"] = capsule.evidence().clone();
            payload["inputWritten"] = json!(false);
            payload["providerAccepted"] = json!(false);
            reads.note("workerReadPrepared", payload, ReadEffect::Prepared)?;
        }
        self.flush_read_observations()?;
        let reads = self.reads.as_mut().expect("retained");
        reads.queue.current()?;
        let prepared = reads.prepared.as_ref().ok_or_else(invalid)?;
        let call = reads
            .queue
            .calls
            .get_mut(request.call().call_id())
            .ok_or_else(invalid)?;
        let guard = self
            .admission
            .claimed_write_guard(self.session, self.target.dispatch_id)?;
        reads
            .owner
            .revalidate_for_delivery(&guard, &prepared.capsule)?;
        authenticate(
            self.admission.store(),
            &self.record,
            prepared.prepared.as_ref().ok_or_else(invalid)?,
        )?;
        if !call.queued {
            match self.transport.queue_control(&prepared.frame) {
                Ok(()) => call.queued = true,
                Err(TransportError::Busy) => return Ok(()),
                Err(e) => return Err(transport_error(e)),
            }
            reads.note(
                "workerReadQueued",
                json!({"callId":request.call().call_id(),
                "rpcId":request.request_id(),"wireDigest":prepared.frame.digest(),
                "inputWritten":false,"providerAccepted":false}),
                ReadEffect::Queued,
            )?;
        }
        drop(guard);
        self.flush_read_observations()
    }
}

pub(super) fn read_write_guard<'a>(
    admission: &'a ManagedWorkerAdmission<'_, '_>,
    session: &CoreSession,
    dispatch: Uuid,
    reads: Option<&ReadController<'_, '_>>,
    record: &NativeDispatchRecord,
    chunk: &ChunkWrite<'_>,
) -> Result<DispatchGuard<'a>> {
    let reads = reads.ok_or_else(invalid)?;
    if reads.stopped || chunk.operation() != OutboundOperation::WorkerReadReply {
        return Err(invalid());
    }
    reads.queue.current()?;
    let request = reads.queue.request().ok_or_else(invalid)?;
    let call = reads
        .queue
        .calls
        .get(request.call().call_id())
        .ok_or_else(invalid)?;
    let prepared = reads.prepared.as_ref().ok_or_else(invalid)?;
    let metadata = chunk.worker_read_reply().ok_or_else(invalid)?;
    if !call.queued
        || call.resolved
        || call.completed
        || call.written
        || !prepared.capsule.matches_request(request)
        || !same_request(metadata.request(), request)
        || chunk.frame_bytes() != prepared.frame.bytes()
        || chunk.wire_digest() != prepared.frame.digest()
        || chunk.binding() != prepared.frame.binding()
        || chunk.profile_digest() != prepared.frame.profile_digest()
        || metadata.response_digest() != wrapped_digest(prepared.capsule.response_json())?
    {
        return Err(invalid());
    }
    let guard = admission.claimed_write_guard(session, dispatch)?;
    reads
        .owner
        .revalidate_for_delivery(&guard, &prepared.capsule)?;
    authenticate(
        admission.store(),
        record,
        prepared.prepared.as_ref().ok_or_else(invalid)?,
    )?;
    authenticate(
        admission.store(),
        record,
        prepared.queued.as_ref().ok_or_else(invalid)?,
    )?;
    Ok(guard)
}
fn validate_written(
    prepared: &PreparedReply,
    request: &WorkerReadRequest,
    written: &FrameWritten,
) -> Result<()> {
    let frame = &prepared.frame;
    if prepared.prepared.is_none()
        || prepared.queued.is_none()
        || written.operation != OutboundOperation::WorkerReadReply
        || written.binding.as_ref() != frame.binding()
        || written.wire_digest != frame.digest()
        || written.profile_digest.as_deref() != frame.profile_digest()
        || written.byte_count != frame.bytes().len()
        || written.input_digest.is_some()
        || written.approval_reply.is_some()
        || written.input_reply.is_some()
        || written.first_control_sequence == 0
        || written.last_control_sequence < written.first_control_sequence
        || written.last_result_sequence == 0
        || !written.worker_read_reply.as_ref().is_some_and(|m| {
            same_request(m.request(), request)
                && Some(m.profile_digest()) == frame.profile_digest()
                && wrapped_digest(prepared.capsule.response_json())
                    .is_ok_and(|d| d == m.response_digest())
        })
    {
        return Err(invalid());
    }
    Ok(())
}
fn authenticate(
    store: &Store,
    original: &NativeDispatchRecord,
    expected: &ReadProof,
) -> Result<()> {
    let proof = store
        .load_command_evidence(
            &key(original.binding.run_id, original.binding.action_id),
            &format!(
                "native-observation.{}.{}",
                original.binding.dispatch_id, expected.revision
            ),
        )
        .map_err(persistence)?
        .ok_or_else(invalid)?;
    let record: NativeDispatchRecord =
        serde_json::from_value(proof.projection).map_err(persistence)?;
    if proof.result.revision != expected.revision
        || record.revision != expected.revision
        || record.binding != original.binding
        || record.project_id != original.project_id
        || record.wire_digest != original.wire_digest
        || record.input_digest != original.input_digest
        || record.launch_digest != original.launch_digest
        || proof.events.len() != 1
    {
        return Err(invalid());
    }
    let event = &proof.events[0];
    if proof.result.first_sequence != Some(event.sequence)
        || proof.result.last_sequence != Some(event.sequence)
        || event.project_id != original.project_id
        || event.kind != "nativeDispatchObserved"
        || event.payload
            != json!({"dispatchId":record.binding.dispatch_id,"runId":record.binding.run_id,
            "actionId":record.binding.action_id,"revision":expected.revision,"kind":expected.kind,
            "evidenceKind":"observed","simulation":false,"payload":expected.payload})
    {
        return Err(invalid());
    }
    Ok(())
}
fn call_evidence(call: &WorkerReadCall) -> Value {
    json!({"callId":call.call_id(),"tool":call.tool(),"argumentDigest":call.argument_digest(),
        "nativeSessionId":call.session_id(),"nativeTurnId":call.turn_id(),"binding":call.binding()})
}
fn same_request(a: &WorkerReadRequest, b: &WorkerReadRequest) -> bool {
    a.call() == b.call() && a.request_id() == b.request_id()
}
fn wrapped_digest(text: &str) -> Result<String> {
    Ok(digest(
        &serde_json::to_vec(
            &json!({"contentItems":[{"type":"inputText","text":text}],"success":true}),
        )
        .map_err(persistence)?,
    ))
}
fn now() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}
fn invalid() -> Error {
    denied("Original worker read is unavailable or unresolved")
}

#[cfg(test)]
#[path = "native_dispatch_reads_tests.rs"]
mod tests;
