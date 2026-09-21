//! One-owner managed waiting and response lifecycle. No desktop IPC or implicit
//! approval policy. Exact live objects stay here across bounded polling/retries.
use super::*;
use crate::native_transport::{ChunkWrite, FrameWritten, NativeProtocol};
use crate::{
    tool_approvals::{
        LiveToolApproval, RequestValidity, ToolApprovalService, ToolApprovalSnapshot, ToolDecision,
        ToolResponseClaim,
    },
    Actor,
};
use codeswitch_providers::session::{ApprovalKind, CodexSession, SessionApproval};
use codeswitch_storage::DispatchGuard;
use std::{collections::BTreeMap, time::Duration};

const MAX_LIVE_REQUESTS: usize = 64;

/// Trusted constructor setting, not a permission grant or renderer input. The
/// native watchdog and effective profile/ack expiry remain independent limits.
#[derive(Debug)]
pub struct UserApprovalOptions {
    max_wait: Duration,
}
impl UserApprovalOptions {
    pub fn bounded(max_wait: Duration) -> Result<Self> {
        if max_wait.is_zero() || max_wait > Duration::from_secs(60) {
            return Err(denied("Approval wait must be between zero and 60 seconds"));
        }
        Ok(Self { max_wait })
    }
}
pub(super) struct ApprovalController {
    options: UserApprovalOptions,
    requests: BTreeMap<Uuid, LiveRequest>,
    pending: VecDeque<ToolObservation>,
}
struct LiveRequest {
    live: LiveToolApproval,
    frame: Option<OutboundFrame>,
    claim: Option<ToolResponseClaim>,
    preparation_started: bool,
    claim_started: bool,
    queued: bool,
    interrupted: bool,
}
enum ToolObservation {
    Requested {
        id: Uuid,
        source_sequence: u64,
    },
    Written {
        id: Uuid,
        frame: FrameWritten,
    },
    Resolved {
        id: Uuid,
        source_sequence: u64,
        binding: TurnBinding,
        request_id: codeswitch_providers::RequestId,
    },
}
impl ApprovalController {
    pub(super) fn new(options: UserApprovalOptions) -> Self {
        Self {
            options,
            requests: BTreeMap::new(),
            pending: VecDeque::new(),
        }
    }
    fn find(&self, request: &SessionApproval) -> Option<Uuid> {
        self.requests
            .iter()
            .find_map(|(id, entry)| (entry.live.request() == request).then_some(*id))
    }
}
fn protocol(transport: &mut NativeTransport) -> Result<&mut CodexSession> {
    match transport.protocol_mut().map_err(transport_error)? {
        NativeProtocol::Codex(protocol) => Ok(protocol),
        NativeProtocol::Claude(_) => Err(denied(
            "Native approval responses are unsupported for this protocol",
        )),
    }
}
fn command(kind: &str, dispatch: Uuid, id: Uuid) -> String {
    format!("tool-{kind}.{dispatch}.{id}")
}

impl ManagedNativeTurn<'_, '_, '_> {
    /// Historical redacted core view, not a renderer execution capability. A
    /// desktop broker must project only review/decision fields, not admission data.
    pub fn tool_approvals(&self) -> Result<Option<ToolApprovalSnapshot>> {
        ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id).snapshot()
    }
    /// Read-only display eligibility from the retained callback and current core
    /// ceiling. This does not authorize a tool, prepare bytes or issue a claim.
    pub fn approve_once_available(&mut self, approval_id: Uuid) -> Result<bool> {
        if self.stopping || self.record.terminal.is_some() {
            return Ok(false);
        }
        let Some(entry) = self
            .approvals
            .as_ref()
            .and_then(|c| c.requests.get(&approval_id))
        else {
            return Ok(false);
        };
        ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id)
            .approve_once_available(protocol(&mut self.transport)?, &entry.live)
    }
    /// Trusted User route only. The eventual broker assigns Actor::User; no
    /// renderer/provider may supply an actor or call arbitrary protocol methods.
    /// This records one decision; actual response IO occurs only during tick.
    #[allow(clippy::too_many_arguments)]
    pub fn decide_tool(
        &mut self,
        actor: &Actor,
        command_id: &str,
        expected_revision: u64,
        approval_id: Uuid,
        expected_identity_digest: &str,
        choice: ToolDecision,
    ) -> Result<ToolApprovalSnapshot> {
        let result = self.decide_tool_inner(
            actor,
            command_id,
            expected_revision,
            approval_id,
            expected_identity_digest,
            choice,
        );
        if matches!(&result, Err(Error::Persistence(_))) {
            self.stop_runtime(Some(StopNotice {
                kind: "toolDecisionPersistenceStopRequested",
                fault: Some(
                    "Tool decision or observations could not be durably acknowledged".into(),
                ),
            }));
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn decide_tool_inner(
        &mut self,
        actor: &Actor,
        command_id: &str,
        expected_revision: u64,
        approval_id: Uuid,
        expected_identity_digest: &str,
        choice: ToolDecision,
    ) -> Result<ToolApprovalSnapshot> {
        if *actor != Actor::User {
            return Err(denied(
                "Only the user can decide a managed native tool request",
            ));
        }
        let entry = self
            .approvals
            .as_ref()
            .and_then(|c| c.requests.get(&approval_id))
            .ok_or_else(|| denied("No live owner for this approval"))?;
        if let Some(receipt) =
            ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id)
                .decision_receipt(
                    command_id,
                    expected_revision,
                    &entry.live,
                    expected_identity_digest,
                    choice,
                )?
        {
            return Ok(receipt);
        }
        if self.stopping || self.record.terminal.is_some() {
            return Err(denied("Managed task is already stopping"));
        }
        // Drain real lifecycle data before checking the callback. No reply write
        // occurs here, and any earlier persistence backlog must settle first.
        self.flush_pending()?;
        self.drain_pending_events()?;
        let batch = self.transport.poll();
        if batch.len() > MAX_PENDING_OBSERVATIONS {
            return Err(denied("Native observation bound exceeded"));
        }
        self.pending_events.extend(batch);
        self.drain_pending_events()?;
        if self.stopping {
            return Err(denied("Managed task stopped before its decision"));
        }
        let controller = self
            .approvals
            .as_ref()
            .ok_or_else(|| denied("User-decision handling was not enabled"))?;
        let entry = controller
            .requests
            .get(&approval_id)
            .ok_or_else(|| denied("No live owner for this approval"))?;
        let service =
            ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id);
        let result = service.decide(
            command_id,
            expected_revision,
            actor,
            protocol(&mut self.transport)?,
            &entry.live,
            expected_identity_digest,
            choice,
        );
        match result {
            Ok(snapshot) => {
                if choice == ToolDecision::Stop {
                    self.stop_runtime(Some(StopNotice {
                        kind: "userToolStopRequested",
                        fault: None,
                    }));
                    self.flush_pending()?;
                }
                Ok(snapshot)
            }
            Err(error) => {
                if matches!(error, Error::Persistence(_)) {
                    self.stop_runtime(Some(StopNotice {
                        kind: "toolDecisionPersistenceStopRequested",
                        fault: Some("Tool decision could not be durably acknowledged".into()),
                    }));
                }
                Err(error)
            }
        }
    }

    pub(super) fn route_tool_observation(
        &mut self,
        event: TransportEvent,
    ) -> Result<Option<TransportEvent>> {
        let Some(controller) = self.approvals.as_mut() else {
            return Ok(Some(event));
        };
        if controller.pending.len() >= MAX_PENDING_OBSERVATIONS {
            return Err(denied("Pending approval observations exceeded their bound"));
        }
        match event {
            TransportEvent::Session {
                source_sequence,
                event: SessionEvent::ApprovalRequested(request),
            } => {
                if !matches!(
                    request.kind,
                    ApprovalKind::Command | ApprovalKind::FileChange
                ) || controller.requests.len() >= MAX_LIVE_REQUESTS
                {
                    return Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::ApprovalRequested(request),
                    }));
                }
                let remaining = self
                    .transport
                    .remaining_runtime()
                    .min(controller.options.max_wait);
                let service = ToolApprovalService::new(
                    &self.admission,
                    self.session,
                    self.target.dispatch_id,
                );
                let inspected = protocol(&mut self.transport)
                    .and_then(|p| service.inspect(p, &request, remaining));
                let Ok(live) = inspected else {
                    // Already invalidated/unsupported callbacks keep the default
                    // durable blocked-and-stop behavior; no replacement token.
                    return Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::ApprovalRequested(request),
                    }));
                };
                let id = live.id();
                if controller.requests.contains_key(&id) {
                    return Err(denied("Duplicate managed approval identity"));
                }
                controller.requests.insert(
                    id,
                    LiveRequest {
                        live,
                        frame: None,
                        claim: None,
                        preparation_started: false,
                        claim_started: false,
                        queued: false,
                        interrupted: false,
                    },
                );
                controller.pending.push_back(ToolObservation::Requested {
                    id,
                    source_sequence,
                });
                Ok(None)
            }
            TransportEvent::FrameWritten(frame)
                if frame.operation == OutboundOperation::ApprovalReply =>
            {
                let request = frame
                    .approval_reply
                    .as_ref()
                    .ok_or_else(|| denied("Approval receipt lacks sealed correlation"))?
                    .request();
                let id = controller
                    .find(request)
                    .ok_or_else(|| denied("No retained claim for approval receipt"))?;
                controller
                    .pending
                    .push_back(ToolObservation::Written { id, frame });
                Ok(None)
            }
            TransportEvent::Session {
                source_sequence,
                event:
                    SessionEvent::ApprovalResolved {
                        binding,
                        request_id,
                    },
            } => {
                let id = controller.requests.iter().find_map(|(id, entry)| {
                    let request = entry.live.request();
                    (request.binding == binding && request.request_id == request_id).then_some(*id)
                });
                if let Some(id) = id {
                    controller.pending.push_back(ToolObservation::Resolved {
                        id,
                        source_sequence,
                        binding,
                        request_id,
                    });
                    Ok(None)
                } else {
                    Ok(Some(TransportEvent::Session {
                        source_sequence,
                        event: SessionEvent::ApprovalResolved {
                            binding,
                            request_id,
                        },
                    }))
                }
            }
            other => Ok(Some(other)),
        }
    }

    pub(super) fn flush_tool_observations(&mut self) -> Result<()> {
        loop {
            let Some(observation) = self.approvals.as_ref().and_then(|c| c.pending.front()) else {
                return Ok(());
            };
            let kind = match observation {
                ToolObservation::Requested { .. } => "toolRequestObserved",
                ToolObservation::Written { .. } => "toolResponseWritten",
                ToolObservation::Resolved { .. } => "toolRequestResolved",
            };
            #[cfg(feature = "fixture-dispatch")]
            self.fixture_check(kind, FixtureDispatchFailure::BeforeCommit)?;
            let controller = self.approvals.as_ref().expect("checked");
            let observation = controller.pending.front().expect("retained");
            let service =
                ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id);
            let (id, source_sequence, snapshot) = match observation {
                ToolObservation::Requested {
                    id,
                    source_sequence,
                } => {
                    let live = &controller.requests[id].live;
                    let snapshot = if self.stopping {
                        service.record_interrupted_request(
                            &command("interrupted", self.target.dispatch_id, *id),
                            live,
                        )?
                    } else {
                        service.observe(
                            &command("observe", self.target.dispatch_id, *id),
                            protocol(&mut self.transport)?,
                            live,
                        )?
                    };
                    (*id, *source_sequence, snapshot)
                }
                ToolObservation::Written { id, frame } => {
                    let entry = &controller.requests[id];
                    let claim = entry.claim.as_ref().ok_or_else(|| {
                        denied("Actual approval receipt has no retained durable claim")
                    })?;
                    let snapshot = service.record_written(
                        &format!(
                            "{}.{}",
                            command("written", self.target.dispatch_id, *id),
                            frame.last_result_sequence
                        ),
                        &entry.live,
                        claim,
                        frame,
                    )?;
                    (*id, frame.last_result_sequence, snapshot)
                }
                ToolObservation::Resolved {
                    id,
                    source_sequence,
                    binding,
                    request_id,
                } => {
                    let snapshot = service.record_resolved(
                        &format!(
                            "{}.{}",
                            command("resolved", self.target.dispatch_id, *id),
                            source_sequence
                        ),
                        &controller.requests[id].live,
                        binding,
                        request_id,
                    )?;
                    (*id, *source_sequence, snapshot)
                }
            };
            #[cfg(feature = "fixture-dispatch")]
            self.fixture_check(kind, FixtureDispatchFailure::AfterCommit)?;
            let record = &snapshot.requests[&id];
            if kind == "toolRequestResolved"
                && !self.approvals.as_ref().expect("checked").requests[&id].queued
            {
                self.stop_runtime(Some(StopNotice {
                    kind: "unsentToolRequestInvalidated",
                    fault: Some(
                        "Native request resolved before any authorized response was queued".into(),
                    ),
                }));
            }
            let mut next = self.record.clone();
            if kind != "toolRequestObserved" {
                if let Some(review) = next.approval_request.as_mut() {
                    if review["approvalId"] == json!(id) {
                        review["userDecisionAvailable"] = json!(false);
                    }
                }
            }
            if kind == "toolRequestObserved" {
                next.approval_request = Some(
                    json!({"approvalId":id,"identityDigest":record.identity_digest,"deadlineMs":record.deadline_ms,"review":record.review,"userDecisionAvailable":!self.stopping,"approveRequiresQualifiedCeiling":true}),
                );
            }
            self.pending_commit = Some(PendingCommit::new(
                next,
                kind,
                json!({"approvalId":id,"sourceSequence":source_sequence,"toolRevision":snapshot.revision,"response":record.response,"nativeResolved":record.native_resolved,"startupIncluded":false}),
                false,
                false,
            ));
            self.approvals
                .as_mut()
                .expect("checked")
                .pending
                .pop_front();
            self.flush_pending()?;
        }
    }

    pub(super) fn prepare_tool_responses(&mut self) -> Result<()> {
        if self.stopping || self.record.terminal.is_some() {
            return Ok(());
        }
        let Some(controller) = self.approvals.as_mut() else {
            return Ok(());
        };
        let service =
            ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id);
        let Some(snapshot) = service.snapshot()? else {
            return Ok(());
        };
        for (id, entry) in &mut controller.requests {
            let record = snapshot
                .requests
                .get(id)
                .ok_or_else(|| denied("Live request lost durable observation"))?;
            if record.validity != RequestValidity::Pending {
                continue;
            }
            // Both waiting and response submission retain the original deadline.
            service.validate_pending(protocol(&mut self.transport)?, &entry.live)?;
            let Some(decision) = record.decision else {
                continue;
            };
            if decision == ToolDecision::Stop {
                return Err(denied("User requested tool task cancellation"));
            }
            if entry.frame.is_none() {
                if entry.preparation_started {
                    return Err(denied("Uncertain reply preparation cannot be repeated"));
                }
                entry.preparation_started = true;
                entry.frame =
                    Some(service.prepare_response(protocol(&mut self.transport)?, &entry.live)?);
            }
            if entry.claim.is_none() {
                if entry.claim_started {
                    return Err(denied("Uncertain response claim cannot be repeated"));
                }
                entry.claim_started = true;
                entry.claim = service.claim_response(
                    &command("claim", self.target.dispatch_id, *id),
                    protocol(&mut self.transport)?,
                    &entry.live,
                    entry.frame.as_ref().expect("prepared"),
                )?;
                if entry.claim.is_none() {
                    return Err(denied("A receipt cannot replace a live response claim"));
                }
            }
            if !entry.queued {
                entry.queued = service.queue_response(
                    &entry.live,
                    entry.claim.as_mut().expect("claimed"),
                    entry.frame.as_ref().expect("prepared"),
                    &mut self.transport,
                )?;
            }
        }
        Ok(())
    }

    pub(super) fn interrupt_tool_requests(&mut self) -> Result<()> {
        if !self.stopping {
            return Ok(());
        }
        let Some(controller) = self.approvals.as_mut() else {
            return Ok(());
        };
        let service =
            ToolApprovalService::new(&self.admission, self.session, self.target.dispatch_id);
        for (id, entry) in &mut controller.requests {
            if !entry.interrupted {
                service.record_interrupted_request(
                    &command("interrupted", self.target.dispatch_id, *id),
                    &entry.live,
                )?;
                entry.interrupted = true;
            }
        }
        Ok(())
    }
}

pub(super) fn approval_write_guard<'a>(
    admission: &'a ManagedWorkerAdmission<'_, '_>,
    session: &'a CoreSession,
    dispatch: Uuid,
    controller: Option<&'a ApprovalController>,
    chunk: &ChunkWrite<'_>,
) -> Result<DispatchGuard<'a>> {
    let controller = controller.ok_or_else(|| denied("Approval writes were not enabled"))?;
    let metadata = chunk
        .approval_reply()
        .ok_or_else(|| denied("Approval write lacks sealed metadata"))?;
    let id = controller
        .find(metadata.request())
        .ok_or_else(|| denied("Approval write has no retained owner"))?;
    let entry = &controller.requests[&id];
    let claim = entry
        .claim
        .as_ref()
        .ok_or_else(|| denied("Approval write has no durable claim"))?;
    // The returned guard borrows the managed Store, not a temporary service.
    ToolApprovalService::new(admission, session, dispatch).write_guard(&entry.live, claim, chunk)
}
