//! Bounded untrusted result reduction. Only an original native owner can issue a
//! completion token; serialized provider or historical data cannot issue one.
use crate::native_transport::TransportEvent;
use crate::{
    supervisor_request::{denied, persist, Record, SupervisorPurpose},
    Error, Result,
};
use codeswitch_providers::{
    protocol::{EventBody, TurnStatus},
    session::{OutboundFrame, OutboundOperation, SessionEvent, TurnBinding},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
const MAX_RESULT: usize = 64 * 1024;
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum SupervisorOutput {
    Planning {
        version: u32,
        workers: Vec<crate::plan_desktop::UserAuthoredWorker>,
    },
    Review {
        version: u32,
        note: String,
        instructions: Vec<ReviewInstruction>,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewInstruction {
    pub target_slot: usize,
    pub guidance: String,
}
/// Not Clone/Deserialize. Created after original input, acceptance, successful
/// completion and immutable native observations have all been retained.
pub(crate) struct CompletedSupervisorResult {
    pub(crate) request_id: Uuid,
    pub(crate) core_instance: Uuid,
    pub(crate) core_generation: u64,
    pub(crate) output: SupervisorOutput,
    pub(crate) output_digest: String,
    pub(crate) observation_command: String,
    pub(crate) result_command: String,
}
pub(crate) struct ResultReducer {
    binding: TurnBinding,
    wire_digest: String,
    input_digest: String,
    session_id: String,
    pub(crate) included: bool,
    pub(crate) accepted: Option<String>,
    text: Option<String>,
    completed: bool,
    failed: bool,
    delta_bytes: usize,
    events: usize,
}
impl ResultReducer {
    pub(crate) fn new(frame: &OutboundFrame, session_id: &str) -> Result<Self> {
        if frame.operation() != OutboundOperation::StartTurn
            || session_id.is_empty()
            || session_id.len() > 256
        {
            return Err(invalid());
        }
        Ok(Self {
            binding: frame.binding().cloned().ok_or_else(invalid)?,
            wire_digest: frame.digest(),
            input_digest: frame.input_digest().ok_or_else(invalid)?.into(),
            session_id: session_id.into(),
            included: false,
            accepted: None,
            text: None,
            completed: false,
            failed: false,
            delta_bytes: 0,
            events: 0,
        })
    }
    /// Inspect facts only; the caller first preserves the entire original batch.
    /// A failure is sticky and no subsequent observation repairs it.
    pub(crate) fn observe(&mut self, event: &TransportEvent) -> Result<()> {
        self.events += 1;
        if self.failed || self.events > 512 {
            self.failed = true;
            return Err(invalid());
        }
        let result = self.observe_inner(event);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    /// Binding check for typed facts which the original read router must also account for.
    /// It consumes observation budget without changing input/output completion.
    pub(crate) fn observe_accounted_read(&mut self, event: &TransportEvent) -> Result<()> {
        self.events += 1;
        let valid = if !self.included || self.accepted.is_none() || self.failed || self.events > 512
        {
            false
        } else {
            match event {
                TransportEvent::Session {
                    event: SessionEvent::SupervisorRead(e),
                    ..
                } => {
                    e.call().binding() == &self.binding
                        && e.call().session_id() == self.session_id
                        && Some(e.call().turn_id()) == self.accepted.as_deref()
                }
                TransportEvent::FrameWritten(f) => {
                    f.operation == OutboundOperation::SupervisorReadReply
                        && f.binding.as_ref() == Some(&self.binding)
                        && f.input_digest.is_none()
                        && f.approval_reply.is_none()
                }
                _ => false,
            }
        };
        if !valid {
            self.failed = true;
            return Err(invalid());
        }
        Ok(())
    }
    fn observe_inner(&mut self, event: &TransportEvent) -> Result<()> {
        match event {
            TransportEvent::Started { .. } | TransportEvent::Stderr { .. } => Ok(()),
            TransportEvent::FrameWritten(frame)
                if !self.included
                    && !self.completed
                    && frame.operation == OutboundOperation::StartTurn
                    && frame.binding.as_ref() == Some(&self.binding)
                    && frame.wire_digest == self.wire_digest
                    && frame.input_digest.as_ref() == Some(&self.input_digest)
                    && frame.approval_reply.is_none() =>
            {
                self.included = true;
                Ok(())
            }
            TransportEvent::Session {
                event:
                    SessionEvent::ProviderAccepted {
                        binding,
                        native_turn_id,
                        input_digest,
                    },
                ..
            } if self.included
                && self.accepted.is_none()
                && !self.completed
                && binding == &self.binding
                && input_digest == &self.input_digest
                && !native_turn_id.is_empty()
                && native_turn_id.len() <= 256 =>
            {
                self.accepted = Some(native_turn_id.clone());
                Ok(())
            }
            TransportEvent::Session {
                event:
                    SessionEvent::InputEchoed {
                        binding,
                        input_digest,
                    },
                ..
            } if self.included
                && !self.completed
                && binding == &self.binding
                && input_digest == &self.input_digest =>
            {
                Ok(())
            }
            TransportEvent::Session {
                event: SessionEvent::Observed { binding, event },
                ..
            } if binding == &self.binding
                && event.native_session_id.as_deref() == Some(self.session_id.as_str())
                && event.native_turn_id.as_ref() == self.accepted.as_ref()
                && self.accepted.is_some()
                && !self.completed =>
            {
                match &event.body {
                    EventBody::TurnStarted => Ok(()),
                    EventBody::MessageStarted
                        if event
                            .native_item_id
                            .as_ref()
                            .is_some_and(|id| !id.is_empty() && id.len() <= 256) =>
                    {
                        Ok(())
                    }
                    EventBody::TextDelta { text } => {
                        self.delta_bytes = self
                            .delta_bytes
                            .checked_add(text.len())
                            .ok_or_else(invalid)?;
                        if self.delta_bytes > MAX_RESULT {
                            Err(invalid())
                        } else {
                            Ok(())
                        }
                    }
                    EventBody::MessageCompleted { text }
                        if self.text.is_none() && !text.is_empty() && text.len() <= MAX_RESULT =>
                    {
                        self.text = Some(text.clone());
                        Ok(())
                    }
                    EventBody::TurnCompleted {
                        status: TurnStatus::Completed,
                        ..
                    } if self.text.is_some() => {
                        self.completed = true;
                        Ok(())
                    }
                    _ => Err(invalid()),
                }
            }
            // Terminal is process evidence, never completion or quiescence.
            TransportEvent::Terminal(_) => Err(invalid()),
            _ => Err(invalid()),
        }
    }
    pub(crate) fn output(
        &self,
        purpose: &SupervisorPurpose,
    ) -> Result<Option<(SupervisorOutput, String)>> {
        if self.failed {
            return Err(invalid());
        }
        if !self.completed {
            return Ok(None);
        }
        let text = self.text.as_deref().ok_or_else(invalid)?;
        let output = parse_output(text, purpose)?;
        Ok(Some((
            output,
            format!("{:x}", sha2::Sha256::digest(text.as_bytes())),
        )))
    }
}
use sha2::Digest;
fn parse_output(text: &str, purpose: &SupervisorPurpose) -> Result<SupervisorOutput> {
    if text.len() > MAX_RESULT {
        return Err(invalid());
    }
    let value: serde_json::Value = serde_json::from_str(text).map_err(|_| invalid())?;
    fn bounds(v: &serde_json::Value, depth: usize) -> bool {
        if depth > 8 {
            return false;
        }
        match v {
            serde_json::Value::String(s) => s.len() <= 8192,
            serde_json::Value::Array(a) => a.len() <= 32 && a.iter().all(|v| bounds(v, depth + 1)),
            serde_json::Value::Object(o) => {
                o.len() <= 16 && o.iter().all(|(k, v)| k.len() <= 64 && bounds(v, depth + 1))
            }
            _ => true,
        }
    }
    if !bounds(&value, 0) {
        return Err(invalid());
    }
    // Deserialize from original text so duplicate fields are rejected.
    let output: SupervisorOutput = serde_json::from_str(text).map_err(|_| invalid())?;
    match (&output, purpose) {
        (
            SupervisorOutput::Planning {
                version: 1,
                workers,
            },
            SupervisorPurpose::Planning { .. },
        ) if workers.len() == 2 => {
            for (slot, worker) in workers.iter().enumerate() {
                if worker.title.trim().is_empty()
                    || worker.title.len() > 256
                    || worker.scope.is_empty()
                    || worker.scope.len() > 16
                    || worker.deliverables.len() > 16
                    || worker.acceptance_checks.len() > 16
                    || worker.depends_on.len() > 1
                    || worker.depends_on.iter().any(|i| *i >= 2 || *i == slot)
                {
                    return Err(invalid());
                }
                if worker
                    .scope
                    .iter()
                    .chain(&worker.deliverables)
                    .chain(&worker.acceptance_checks)
                    .any(|s| s.trim().is_empty() || s.len() > 2048)
                {
                    return Err(invalid());
                }
            }
        }
        (
            SupervisorOutput::Review {
                version: 1,
                note,
                instructions,
            },
            SupervisorPurpose::Review { .. },
        ) if !note.trim().is_empty() && note.len() <= 8192 && instructions.len() <= 2 => {
            let mut slots = std::collections::BTreeSet::new();
            if instructions.iter().any(|i| {
                i.target_slot >= 2
                    || !slots.insert(i.target_slot)
                    || i.guidance.trim().is_empty()
                    || i.guidance.len() > 8192
            }) {
                return Err(invalid());
            }
        }
        _ => return Err(invalid()),
    }
    Ok(output)
}
fn invalid() -> Error {
    denied("Supervisor output did not establish one bounded, accepted successful result")
}

pub(crate) fn apply_result(
    service: &crate::service::CoordinatorService,
    session: &crate::execution::CoreSession,
    record: &Record,
    result: &CompletedSupervisorResult,
) -> Result<()> {
    use crate::{
        plans::PlanRegistry,
        supervisor_instructions::{
            RecordSupervisorDecisionCommand, ScopedInstructionProposal, SupervisorDecisionKind,
            SupervisorDecisionSource, SupervisorInstructionService,
        },
        team_context::TeamContextService,
        team_inbox::{InboxRole, TeamInboxService},
    };
    if result.request_id != record.view.request_id
        || result.core_instance != session.instance()
        || result.core_generation != session.generation()
    {
        return Err(invalid());
    }
    let evidence = service
        .store
        .load_command_evidence(
            &format!("supervisor.native.evidence.v1.{}", record.view.request_id),
            &result.observation_command,
        )
        .map_err(persist)?
        .ok_or_else(invalid)?;
    if evidence
        .projection
        .get("outputDigest")
        .and_then(|v| v.as_str())
        != Some(result.output_digest.as_str())
    {
        return Err(invalid());
    }
    let authority = crate::execution::ExecutionAuthority::new(&service.store);
    let execution = authority.snapshot()?;
    let run = execution
        .supervisor_runs
        .get(&record.view.run_id)
        .ok_or_else(invalid)?;
    let action = run
        .actions
        .get(&record.view.action_id)
        .ok_or_else(invalid)?;
    let result_proof = service
        .store
        .load_command_evidence(crate::execution::KEY, &result.result_command)
        .map_err(persist)?
        .ok_or_else(invalid)?;
    let original: crate::execution::ExecutionSnapshot =
        serde_json::from_value(result_proof.projection["snapshot"].clone()).map_err(persist)?;
    let original_run = original
        .supervisor_runs
        .get(&record.view.run_id)
        .ok_or_else(invalid)?;
    if execution.core_instance != Some(session.instance())
        || execution.core_generation != session.generation()
        || run.state != crate::execution::SupervisorRunState::Active
        || run.bindings != record.bindings
        || run.generation != record.view.run_generation
        || action.state != crate::execution::ExecutionActionState::Succeeded
        || action.dispatch_id != Some(record.view.dispatch_id)
        || original_run.bindings != run.bindings
        || original_run.generation != run.generation
        || serde_json::to_value(original_run.actions.get(&record.view.action_id))
            .map_err(persist)?
            != serde_json::to_value(Some(action)).map_err(persist)?
    {
        return Err(invalid());
    }
    match &result.output {
        SupervisorOutput::Planning { workers, .. } => {
            service.apply_supervisor_draft(session, record, result, workers)
        }
        SupervisorOutput::Review {
            note, instructions, ..
        } => {
            let team = PlanRegistry::new(&service.store)
                .snapshot(record.view.team_id)?
                .ok_or_else(invalid)?;
            let sealed = TeamContextService::new(&service.store)
                .supervisor_snapshot(record.view.run_id, record.view.action_id)?
                .ok_or_else(invalid)?;
            let recipients =
                TeamInboxService::new(&service.store).recipients(session, team.team_id)?;
            let approved = team.approved.as_ref().ok_or_else(invalid)?;
            let mapped = instructions
                .iter()
                .enumerate()
                .map(|(index, i)| {
                    let assignment = approved
                        .assignments
                        .get(i.target_slot)
                        .ok_or_else(invalid)?;
                    let target = recipients
                        .recipients
                        .iter()
                        .find(|r| {
                            r.role == InboxRole::Worker
                                && r.agent_id == assignment.worker_id
                                && r.assignment_id == Some(assignment.id)
                        })
                        .cloned()
                        .ok_or_else(invalid)?;
                    Ok(ScopedInstructionProposal {
                        instruction_id: crate::supervisor_request::id(
                            &record.command.command_id,
                            &format!("instruction{index}"),
                        ),
                        target,
                        approved_scope: assignment.scope.clone(),
                        guidance: i.guidance.clone(),
                    })
                })
                .collect::<Result<Vec<_>>>()?;
            let SupervisorPurpose::Review {
                expected_decision_revision,
                ..
            } = record.command.purpose
            else {
                return Err(invalid());
            };
            SupervisorInstructionService::new(&service.store).record_decision(
                session,
                &RecordSupervisorDecisionCommand {
                    command_id: crate::supervisor_request::child(
                        record.view.request_id,
                        "decision",
                    ),
                    decision_id: crate::supervisor_request::id(
                        &record.command.command_id,
                        "decision",
                    ),
                    expected_decision_revision,
                    expected_team_revision: record.command.expected_team_revision,
                    supervisor: sealed.recipient.ok_or_else(invalid)?,
                    source: SupervisorDecisionSource {
                        run_id: record.view.run_id,
                        action_id: record.view.action_id,
                        run_generation: record.view.run_generation,
                        context_receipt_command_id: crate::supervisor_request::child(
                            record.view.request_id,
                            "accepted",
                        ),
                        admission_command_id: record.admit_request().command_id,
                        result_command_id: result.result_command.clone(),
                    },
                    evidence_sequences: record.sequences.clone(),
                    kind: if mapped.is_empty() {
                        SupervisorDecisionKind::NoChange
                    } else {
                        SupervisorDecisionKind::ProposeInstructions
                    },
                    note: note.clone(),
                    instructions: mapped,
                },
            )?;
            Ok(())
        }
    }
}
#[cfg(test)]
#[path = "supervisor_result_tests.rs"]
mod tests;
