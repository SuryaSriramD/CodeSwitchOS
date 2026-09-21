//! Same-owner explicit User replies. Legacy observations still take Stop.
use super::input::*;
use super::*;
use crate::{
    admission::{AdmissionService, AdmissionState, ManagedWorkerAdmission},
    native_transport::{ChunkWrite, FrameWritten, NativeProtocol},
};
use codeswitch_providers::session::{
    input_answers_digest, CodexSession, SessionInputRequest, ValidatedInputRequest,
};
use codeswitch_storage::DispatchGuard;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct InputController {
    requests: BTreeMap<Uuid, LiveInput>,
    pending: VecDeque<InputObservation>,
    stopped: bool,
    stop_pending: bool,
    #[cfg(feature = "fixture-dispatch")]
    withhold_writes: bool,
}
struct LiveInput {
    token: ValidatedInputRequest,
    origin: OriginalAdmission,
    id: Uuid,
    deadline: Instant,
    deadline_ms: u64,
    native_revision: u64,
    identity_digest: String,
    frame: Option<OutboundFrame>,
    preparation_started: bool,
    claim_started: bool,
    claim: Option<ReplyClaim>,
}
struct ReplyClaim {
    id: Uuid,
    wire_digest: String,
    byte_count: usize,
    queued: bool,
}
enum InputObservation {
    Requested(Uuid),
    Written(Uuid, Box<FrameWritten>),
    Resolved(Uuid),
}
fn protocol(transport: &mut NativeTransport) -> Result<&mut CodexSession> {
    match transport.protocol_mut().map_err(|_| invalid())? {
        NativeProtocol::Codex(p) => Ok(p),
        _ => Err(invalid()),
    }
}
fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn identity(request: &SessionInputRequest) -> WorkerInputNativeIdentity {
    WorkerInputNativeIdentity {
        request_id: match request.request_id() {
            codeswitch_providers::RequestId::Number(n) => WorkerInputNativeId {
                kind: "number".into(),
                value: n.to_string(),
            },
            codeswitch_providers::RequestId::Text(s) => WorkerInputNativeId {
                kind: "text".into(),
                value: s.clone(),
            },
        },
        native_session_id: request.native_session_id().into(),
        native_turn_id: request.native_turn_id().into(),
        item_id: request.item_id().into(),
    }
}
fn core(store: &Store, session: &CoreSession) -> Result<()> {
    let s = ExecutionAuthority::new(store).snapshot()?;
    if s.core_instance != Some(session.instance()) || s.core_generation != session.generation() {
        return Err(invalid());
    }
    Ok(())
}
fn current<'a>(
    admission: &'a ManagedWorkerAdmission<'_, '_>,
    session: &CoreSession,
    dispatch: Uuid,
    live: &LiveInput,
) -> Result<DispatchGuard<'a>> {
    let gate = admission.claimed_write_guard(session, dispatch)?;
    if Instant::now() >= live.deadline || now() >= live.deadline_ms {
        return Err(denied("Original input answer deadline expired"));
    }
    let s = AdmissionService::new(admission.store()).snapshot()?;
    let a = s.attempts.get(&dispatch).ok_or_else(invalid)?;
    if a.state != AdmissionState::Claimed
        || a.core_instance != session.instance()
        || a.core_generation != session.generation()
        || a.profile_hash != live.token.profile().digest()
        || a.intent_digest != input::hash(live.token.request().binding())?
    {
        return Err(invalid());
    }
    Ok(gate)
}
fn exact_record<'a>(s: &'a InputSnapshot, live: &LiveInput) -> Result<&'a InputRecord> {
    let r = s.requests.get(&live.id).ok_or_else(invalid)?;
    if r.request_digest != live.token.request().request_digest()
        || r.identity_digest != live.identity_digest
        || r.profile_digest != live.token.profile().digest()
        || r.deadline_ms != live.deadline_ms
        || r.identity != identity(live.token.request())
        || input::json(&r.binding.view())? != input::json(live.token.request().binding())?
        || input::json(&s.origin)? != input::json(&live.origin)?
    {
        return Err(invalid());
    }
    Ok(r)
}
fn answerable(r: &InputRecord) -> bool {
    !r.resolved && !r.invalidated && !r.unknown && r.answer.is_none()
}
fn pending(r: &InputRecord) -> bool {
    !r.resolved
        && !r.invalidated
        && !r.unknown
        && r.answer.as_ref().is_none_or(|a| a.written.is_none())
}
fn write_match(live: &LiveInput, r: &InputRecord, claim: &ReplyClaim) -> Result<()> {
    let a = r.answer.as_ref().ok_or_else(invalid)?;
    if a.claim_id != Some(claim.id)
        || a.wire_digest.as_deref() != Some(&claim.wire_digest)
        || a.byte_count != Some(claim.byte_count)
        || a.digest
            != input_answers_digest(live.token.request(), &a.request.answers)
                .map_err(persistence)?
    {
        return Err(invalid());
    }
    Ok(())
}

impl InputController {
    pub(super) fn writes_withheld(&self) -> bool {
        #[cfg(feature = "fixture-dispatch")]
        {
            self.withhold_writes
        }
        #[cfg(not(feature = "fixture-dispatch"))]
        {
            false
        }
    }
    pub(super) fn active(&self) -> bool {
        !self.requests.is_empty()
    }
    pub(super) fn pending(&self) -> bool {
        !self.pending.is_empty() || self.stop_pending
    }
    pub(super) fn stop(&mut self) {
        if !self.stopped {
            self.stop_pending = !self.requests.is_empty();
        }
        self.stopped = true;
    }
}
impl ManagedNativeTurn<'_, '_, '_> {
    /// Negative-only process fixture: no new input bytes, with normal poll,
    /// persistence, current authority and pending-request deadline validation.
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_withhold_input_writes(&mut self, withhold: bool) {
        self.inputs.withhold_writes = withhold;
    }
    /// Only shortens an existing original monotonic deadline; cannot mint a request.
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_expire_input_request(&mut self, id: Uuid) -> Result<()> {
        let live = self.inputs.requests.get_mut(&id).ok_or_else(invalid)?;
        live.deadline = live.deadline.min(Instant::now());
        Ok(())
    }
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_fail_input_once(
        &mut self,
        kind: &str,
        point: FixtureDispatchFailure,
    ) -> Result<()> {
        input::fixture_fail(self.target.dispatch_id, kind, point)
    }
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_input_persistence_pending(&self) -> bool {
        self.inputs.pending()
    }
    #[cfg(feature = "fixture-dispatch")]
    pub fn fixture_original_input_intent_fault(&self, mode: Option<&str>) -> Result<()> {
        input::fixture_intent(self.target.dispatch_id, mode)
    }

    pub(super) fn route_input_observation(
        &mut self,
        event: TransportEvent,
    ) -> Result<Option<TransportEvent>> {
        match event {
            TransportEvent::Session {
                source_sequence,
                event: SessionEvent::InputRequested(request),
            } => {
                self.check_binding(request.binding())?;
                let safe = questions::observed(source_sequence, &request)?;
                if self.stopping
                    || safe["content"] != "fullSafe"
                    || safe["secretQuestionCount"] != 0
                    || self.inputs.requests.len() >= MAX_INPUTS
                {
                    return Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::InputRequested(request),
                    }));
                }
                let captured = (|| {
                    let _gate = self
                        .admission
                        .claimed_write_guard(self.session, self.target.dispatch_id)?;
                    let token = protocol(&mut self.transport)?
                        .inspect_input_request(&request)
                        .map_err(persistence)?;
                    let origin = self.origin.input_source(self.admission.store())?;
                    if token.profile().digest() != origin.attempt.profile_hash
                        || input::hash(request.binding())? != origin.attempt.intent_digest
                    {
                        return Err(invalid());
                    }
                    let admission = AdmissionService::new(self.admission.store()).snapshot()?;
                    let profile = admission
                        .profiles
                        .get(&origin.attempt.profile_id)
                        .ok_or_else(invalid)?;
                    let mut duration = self
                        .transport
                        .remaining_runtime()
                        .min(Duration::from_secs(60))
                        .min(Duration::from_millis(
                            profile.expires_at_ms.saturating_sub(now()),
                        ));
                    let active = admission
                        .attempts
                        .get(&self.target.dispatch_id)
                        .ok_or_else(invalid)?;
                    if let Some(id) = active.acknowledged_by {
                        duration = duration.min(Duration::from_millis(
                            admission
                                .acknowledgments
                                .get(&id)
                                .ok_or_else(invalid)?
                                .expires_at_ms
                                .saturating_sub(now()),
                        ));
                    }
                    if let Some(timeout) = request.auto_resolution_ms() {
                        duration = duration.min(Duration::from_millis(timeout));
                    }
                    if duration.is_zero() {
                        return Err(invalid());
                    }
                    let id_hash = input::hash(&(
                        "worker-input-owner-v1",
                        &request,
                        token.profile().digest(),
                    ))?;
                    let raw = Sha256::digest(id_hash.as_bytes());
                    let id = Uuid::from_slice(&raw[..16]).map_err(persistence)?;
                    let identity_digest = safe["identityDigest"]
                        .as_str()
                        .ok_or_else(invalid)?
                        .to_string();
                    Ok(LiveInput {
                        token,
                        origin,
                        id,
                        deadline: Instant::now() + duration,
                        deadline_ms: now().saturating_add(duration.as_millis() as u64),
                        native_revision: self.record.revision + 1,
                        identity_digest,
                        frame: None,
                        preparation_started: false,
                        claim_started: false,
                        claim: None,
                    })
                })();
                let Ok(live) = captured else {
                    return Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::InputRequested(request),
                    }));
                };
                let id = live.id;
                if self.inputs.requests.contains_key(&id) {
                    return Err(invalid());
                }
                self.inputs.requests.insert(id, live);
                self.inputs
                    .pending
                    .push_back(InputObservation::Requested(id));
                self.pending_commit = Some(PendingCommit::new(
                    self.record.clone(),
                    "workerInputAwaitingUser",
                    safe,
                    false,
                    false,
                ));
                self.flush_pending()?;
                Ok(None)
            }
            TransportEvent::FrameWritten(frame)
                if frame.operation == OutboundOperation::InputReply =>
            {
                let meta = frame.input_reply.as_ref().ok_or_else(invalid)?;
                let id = self
                    .inputs
                    .requests
                    .iter()
                    .find_map(|(id, live)| live.token.matches_reply(meta).then_some(*id))
                    .ok_or_else(invalid)?;
                self.inputs
                    .pending
                    .push_back(InputObservation::Written(id, Box::new(frame)));
                Ok(None)
            }
            TransportEvent::Session {
                source_sequence,
                event:
                    SessionEvent::InputRequestResolved {
                        binding,
                        request_id,
                        request_digest,
                    },
            } => {
                self.check_binding(&binding)?;
                if let Some(id) = self.inputs.requests.iter().find_map(|(id, l)| {
                    (l.token.request().binding() == &binding
                        && l.token.request().request_id() == &request_id
                        && l.token.request().request_digest() == request_digest)
                        .then_some(*id)
                }) {
                    self.inputs
                        .pending
                        .push_back(InputObservation::Resolved(id));
                }
                Ok(Some(TransportEvent::Session {
                    source_sequence,
                    event: SessionEvent::InputRequestResolved {
                        binding,
                        request_id,
                        request_digest,
                    },
                }))
            }
            other => Ok(Some(other)),
        }
    }
    pub(super) fn flush_input_observations(&mut self) -> Result<()> {
        while let Some(observation) = self.inputs.pending.front() {
            let store = self.admission.store();
            let gate = store.dispatch_guard().map_err(persistence)?;
            core(store, self.session)?;
            let id = match observation {
                InputObservation::Requested(id)
                | InputObservation::Written(id, _)
                | InputObservation::Resolved(id) => *id,
            };
            let live = self.inputs.requests.get(&id).ok_or_else(invalid)?;
            let mut next =
                input::read(store, self.target.dispatch_id)?.unwrap_or_else(|| InputSnapshot {
                    revision: 0,
                    command_id: String::new(),
                    command_digest: String::new(),
                    origin: live.origin.clone(),
                    requests: BTreeMap::new(),
                });
            let (command, command_digest) = match observation {
                InputObservation::Requested(_) => {
                    let command = format!("worker-input-observed:{}:{id}", self.target.dispatch_id);
                    let digest = input::hash(&(
                        "observed",
                        id,
                        &live.identity_digest,
                        &live.origin,
                        live.deadline_ms,
                    ))?;
                    if !next.requests.contains_key(&id) {
                        let native_command = format!(
                            "native-observation.{}.{}",
                            self.target.dispatch_id, live.native_revision
                        );
                        let proof = store
                            .load_command_evidence(
                                &super::key(
                                    self.record.binding.run_id,
                                    self.record.binding.action_id,
                                ),
                                &native_command,
                            )
                            .map_err(persistence)?
                            .ok_or_else(invalid)?;
                        let record: NativeDispatchRecord =
                            serde_json::from_value(proof.projection).map_err(persistence)?;
                        let event = proof.events.first().ok_or_else(invalid)?;
                        next.requests.insert(
                            id,
                            InputRecord {
                                id,
                                revision: next.revision + 1,
                                source: NativeSource {
                                    command_id: native_command,
                                    revision: live.native_revision,
                                    event_id: event.id.clone(),
                                    event_sequence: event.sequence,
                                    record,
                                },
                                identity_digest: live.identity_digest.clone(),
                                request_digest: live.token.request().request_digest().into(),
                                profile_digest: live.token.profile().digest(),
                                binding: WorkerInputBinding::observe(
                                    live.token.request().binding(),
                                ),
                                identity: identity(live.token.request()),
                                questions: live.token.request().questions().to_vec(),
                                deadline_ms: live.deadline_ms,
                                answer: None,
                                resolved: false,
                                invalidated: false,
                                unknown: false,
                            },
                        );
                    } else {
                        exact_record(&next, live)?;
                    }
                    (command, digest)
                }
                InputObservation::Resolved(_) => {
                    exact_record(&next, live)?;
                    let r = next.requests.get_mut(&id).ok_or_else(invalid)?;
                    r.resolved = true;
                    r.revision = next.revision + 1;
                    (
                        format!("worker-input-resolved:{}:{id}", self.target.dispatch_id),
                        input::hash(&("resolved", id))?,
                    )
                }
                InputObservation::Written(_, written) => {
                    let r = exact_record(&next, live)?;
                    let claim = live.claim.as_ref().ok_or_else(invalid)?;
                    write_match(live, r, claim)?;
                    let a = r.answer.as_ref().ok_or_else(invalid)?;
                    if !claim.queued
                        || written.binding.as_ref() != Some(live.token.request().binding())
                        || written.wire_digest != claim.wire_digest
                        || written.byte_count != claim.byte_count
                        || !written.input_reply.as_ref().is_some_and(|m| {
                            live.token.matches_reply(m)
                                && m.answer_digest() == a.digest
                                && m.answers() == &a.request.answers
                        })
                        || written.first_control_sequence == 0
                        || written.last_control_sequence < written.first_control_sequence
                        || written.last_result_sequence == 0
                    {
                        return Err(invalid());
                    }
                    let fact = crate::tool_approvals::ResponseWritten {
                        frame_id: written.frame_id,
                        byte_count: written.byte_count,
                        first_control_sequence: written.first_control_sequence,
                        last_control_sequence: written.last_control_sequence,
                        last_result_sequence: written.last_result_sequence,
                    };
                    let r = next.requests.get_mut(&id).ok_or_else(invalid)?;
                    let a = r.answer.as_mut().ok_or_else(invalid)?;
                    if a.written.as_ref().is_some_and(|old| old != &fact) {
                        return Err(invalid());
                    }
                    a.written = Some(fact.clone());
                    r.revision = next.revision + 1;
                    (
                        format!("worker-input-written:{}:{id}", self.target.dispatch_id),
                        input::hash(&("written", id, claim.id, fact))?,
                    )
                }
            };
            input::commit(store, &gate, &command, &command_digest, next)?;
            drop(gate);
            self.inputs.pending.pop_front();
        }
        if self.inputs.stop_pending {
            let store = self.admission.store();
            let gate = store.dispatch_guard().map_err(persistence)?;
            core(store, self.session)?;
            if let Some(mut next) = input::read(store, self.target.dispatch_id)? {
                let mut changed = false;
                for r in next.requests.values_mut() {
                    if !r.invalidated {
                        r.invalidated = true;
                        r.unknown = r
                            .answer
                            .as_ref()
                            .is_some_and(|a| a.claim_id.is_some() && a.written.is_none());
                        r.revision = next.revision + 1;
                        changed = true;
                    }
                }
                if changed {
                    input::commit(
                        store,
                        &gate,
                        &format!("worker-input-stopped:{}", self.target.dispatch_id),
                        &input::hash(&("stopped", self.target.dispatch_id))?,
                        next,
                    )?;
                }
            }
            self.inputs.stop_pending = false;
        }
        Ok(())
    }
    pub fn worker_inputs(&mut self) -> Result<WorkerInputTurnView> {
        let dispatch = self.target.dispatch_id;
        let mut view = WorkerInputTurnView {
            dispatch_id: dispatch,
            project_id: Uuid::parse_str(&self.record.project_id).map_err(persistence)?,
            run_id: self.record.binding.run_id,
            action_id: self.record.binding.action_id,
            revision: 0,
            phase: if self.record.terminal.is_some() {
                WorkerInputTurnPhase::Finished
            } else if self.stopping {
                WorkerInputTurnPhase::Stopping
            } else {
                WorkerInputTurnPhase::Running
            },
            requests: vec![],
            commands: vec![],
            live: !self.stopping && self.record.terminal.is_none(),
        };
        if let Some(s) = input::read(self.admission.store(), dispatch)? {
            view.revision = s.revision;
            for r in s.requests.values() {
                let mut row = input::request_view(r);
                if view.live && answerable(r) {
                    if let Some(live) = self.inputs.requests.get(&r.id) {
                        row.answer_available = (|| {
                            let _gate = current(&self.admission, self.session, dispatch, live)?;
                            protocol(&mut self.transport)?
                                .validate_input_request_current(&live.token)
                                .map_err(persistence)?;
                            exact_record(&s, live)?;
                            Ok::<_, Error>(())
                        })()
                        .is_ok();
                    }
                }
                if r.answer.is_some() {
                    view.commands.push(input::answer_receipt_at(&s, r)?);
                }
                view.requests.push(row);
            }
        }
        Ok(view)
    }
    pub fn answer_worker_input(
        &mut self,
        actor: &crate::Actor,
        answer: &WorkerInputAnswerInput,
    ) -> Result<WorkerInputAnswerReceipt> {
        let result = self.answer_worker_input_inner(actor, answer);
        if matches!(result, Err(Error::Persistence(_))) {
            self.stop_runtime(Some(StopNotice {
                kind: "inputAnswerPersistenceStopRequested",
                fault: Some("Input answer persistence outcome is uncertain".into()),
            }));
        }
        result
    }
    fn answer_worker_input_inner(
        &mut self,
        actor: &crate::Actor,
        answer: &WorkerInputAnswerInput,
    ) -> Result<WorkerInputAnswerReceipt> {
        if *actor != crate::Actor::User {
            return Err(invalid());
        }
        input::validate_answer_shape(answer)?;
        // The registry already performs restart-safe exact receipt lookup. This
        // owner repeats it through the original immutable answer command.
        if let Some(s) = input::read(self.admission.store(), self.target.dispatch_id)? {
            if let Some(r) = s.requests.get(&answer.input_id) {
                if let Some(a) = &r.answer {
                    if a.request == *answer {
                        return input::answer_receipt_at(&s, r);
                    } else {
                        return Err(invalid());
                    }
                }
            }
        }
        if self.stopping || self.record.terminal.is_some() {
            return Err(invalid());
        }
        self.flush_pending()?;
        self.drain_pending_events()?;
        let batch = self.transport.poll();
        if batch.len() > MAX_PENDING_OBSERVATIONS {
            return Err(invalid());
        }
        self.pending_events.extend(batch);
        self.drain_pending_events()?;
        if self.stopping {
            return Err(invalid());
        }
        let live = self
            .inputs
            .requests
            .get(&answer.input_id)
            .ok_or_else(invalid)?;
        let gate = current(&self.admission, self.session, self.target.dispatch_id, live)?;
        protocol(&mut self.transport)?
            .validate_input_request_current(&live.token)
            .map_err(persistence)?;
        let mut next =
            input::read(self.admission.store(), self.target.dispatch_id)?.ok_or_else(invalid)?;
        let r = exact_record(&next, live)?;
        input::validate_answers(r, answer)?;
        if !answerable(r) || next.revision != answer.expected_revision {
            return Err(invalid());
        }
        let hash =
            input_answers_digest(live.token.request(), &answer.answers).map_err(persistence)?;
        let r = next
            .requests
            .get_mut(&answer.input_id)
            .ok_or_else(invalid)?;
        r.revision = next.revision + 1;
        r.answer = Some(AnswerRecord {
            request: answer.clone(),
            digest: hash,
            intent_revision: next.revision + 1,
            claim_id: None,
            wire_digest: None,
            byte_count: None,
            queued: false,
            written: None,
        });
        let saved = input::commit(
            self.admission.store(),
            &gate,
            &input::answer_command(&answer.command_id),
            &input::hash(answer)?,
            next,
        )?;
        input::answer_receipt_at(
            &saved,
            saved.requests.get(&answer.input_id).ok_or_else(invalid)?,
        )
    }
    pub(super) fn prepare_input_responses(&mut self) -> Result<()> {
        self.flush_input_observations()?;
        if self.stopping || self.record.terminal.is_some() {
            return Ok(());
        }
        let dispatch = self.target.dispatch_id;
        let ids: Vec<_> = self.inputs.requests.keys().copied().collect();
        let mut frame_selected = false;
        for id in ids {
            let live = self.inputs.requests.get_mut(&id).ok_or_else(invalid)?;
            let mut snapshot =
                input::read(self.admission.store(), dispatch)?.ok_or_else(invalid)?;
            let r = exact_record(&snapshot, live)?;
            if !pending(r) {
                continue;
            }
            let gate = current(&self.admission, self.session, dispatch, live)?;
            protocol(&mut self.transport)?
                .validate_input_request_current(&live.token)
                .map_err(persistence)?;
            // Even a queued frame cannot hide another original request's
            // shorter deadline or revoked token while the owner waits.
            if frame_selected {
                continue;
            }
            let Some(answer) = &r.answer else { continue };
            frame_selected = true;
            if answer.written.is_some() {
                continue;
            }
            if live.frame.is_none() {
                if live.preparation_started {
                    return Err(invalid());
                }
                live.preparation_started = true;
                live.frame = Some(
                    protocol(&mut self.transport)?
                        .prepare_input_reply(live.token.request(), &answer.request.answers)
                        .map_err(persistence)?,
                );
            }
            let frame = live.frame.as_ref().ok_or_else(invalid)?;
            if !frame.input_reply().is_some_and(|m| {
                live.token.matches_reply(m)
                    && m.answer_digest() == answer.digest
                    && m.answers() == &answer.request.answers
            }) {
                return Err(invalid());
            }
            if live.claim.is_none() {
                if live.claim_started {
                    return Err(invalid());
                }
                live.claim_started = true;
                if answer.claim_id.is_some() {
                    return Err(invalid());
                }
                let claim = ReplyClaim {
                    id: Uuid::new_v4(),
                    wire_digest: frame.digest(),
                    byte_count: frame.bytes().len(),
                    queued: false,
                };
                let r = snapshot.requests.get_mut(&id).ok_or_else(invalid)?;
                let a = r.answer.as_mut().ok_or_else(invalid)?;
                a.claim_id = Some(claim.id);
                a.wire_digest = Some(claim.wire_digest.clone());
                a.byte_count = Some(claim.byte_count);
                r.revision = snapshot.revision + 1;
                input::commit(
                    self.admission.store(),
                    &gate,
                    &format!("worker-input-claim:{dispatch}:{id}"),
                    &input::hash(&("claim", id, claim.id, &claim.wire_digest, claim.byte_count))?,
                    snapshot,
                )?;
                live.claim = Some(claim);
            }
            let claim = live.claim.as_mut().ok_or_else(invalid)?;
            if !claim.queued {
                match self.transport.queue_control(frame) {
                    Ok(()) => claim.queued = true,
                    Err(TransportError::Busy) => continue,
                    Err(_) => return Err(invalid()),
                }
                let mut next =
                    input::read(self.admission.store(), dispatch)?.ok_or_else(invalid)?;
                let r = next.requests.get_mut(&id).ok_or_else(invalid)?;
                r.answer.as_mut().ok_or_else(invalid)?.queued = true;
                r.revision = next.revision + 1;
                input::commit(
                    self.admission.store(),
                    &gate,
                    &format!("worker-input-queued:{dispatch}:{id}"),
                    &input::hash(&("queued", id, claim.id))?,
                    next,
                )?;
            }
            // Keep validating later waiting requests; select at most one frame.
        }
        Ok(())
    }
}

pub(super) fn input_write_guard<'a>(
    admission: &'a ManagedWorkerAdmission<'_, '_>,
    session: &CoreSession,
    dispatch: Uuid,
    controller: &InputController,
    chunk: &ChunkWrite<'_>,
) -> Result<DispatchGuard<'a>> {
    if controller.stopped || chunk.operation() != OutboundOperation::InputReply {
        return Err(invalid());
    }
    let metadata = chunk.input_reply().ok_or_else(invalid)?;
    let live = controller
        .requests
        .values()
        .find(|l| l.token.matches_reply(metadata))
        .ok_or_else(invalid)?;
    let gate = current(admission, session, dispatch, live)?;
    let next = input::read(admission.store(), dispatch)?.ok_or_else(invalid)?;
    let r = exact_record(&next, live)?;
    if !pending(r) {
        return Err(invalid());
    }
    let claim = live.claim.as_ref().ok_or_else(invalid)?;
    write_match(live, r, claim)?;
    if !claim.queued
        || !r.answer.as_ref().is_some_and(|a| {
            a.queued
                && a.digest == metadata.answer_digest()
                && a.request.answers == *metadata.answers()
        })
        || chunk.wire_digest() != claim.wire_digest
        || digest(chunk.frame_bytes()) != claim.wire_digest
        || chunk.binding() != Some(live.token.request().binding())
        || chunk.source().binding.dispatch_id != dispatch
        || input::hash(chunk.source())? != r.source.record.launch_digest
    {
        return Err(invalid());
    }
    Ok(gate)
}
