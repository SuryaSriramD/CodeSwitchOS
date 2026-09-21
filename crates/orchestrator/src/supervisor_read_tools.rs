//! Restricted model reads for one freshly submitted supervisor action.
//!
//! The original managed supervisor retains this owner; the Codex read router
//! calls it only for typed requests in the same admitted action. This module
//! exposes no desktop IPC, generic retrieval or production enrollment.
use super::*;
use crate::{
    context::ContextParticipant,
    plans::TeamPlanSnapshot,
    team_context::{self, SupervisorTeamContextSnapshot, TeamContextService},
    team_context_preview::{
        TeamContextPreviewService, TeamEvidenceDetailAccess, TeamEvidenceReadRequest,
    },
    team_inbox::{InboxAuthor, InboxRole, InboxSourceReference, TeamInboxService},
    EvidenceKind,
};
use codeswitch_storage::redact_text;

const MAX_REQUEST_BYTES: usize = 1024;
const MAX_RESPONSE_BYTES: usize = 65_536;
const MAX_HANDLES: usize = 16;

/// Arguments select only a tool and an exact handle already sealed to this action.
/// They cannot supply an actor, recipient, project, run, filesystem path or query.
#[derive(Debug, Deserialize)]
#[serde(tag = "tool", deny_unknown_fields)]
pub enum SupervisorReadRequest {
    #[serde(rename = "team.snapshot")]
    TeamSnapshot {},
    #[serde(rename = "evidence.read", rename_all = "camelCase")]
    EvidenceRead { sequence: u64, update_id: String },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BoundedReadText {
    pub text: String,
    pub truncated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorEvidenceHandle {
    pub sequence: u64,
    pub update_id: String,
    pub event_id: Uuid,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReadObservation {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub team_id: Uuid,
    pub supervisor_id: Uuid,
    pub supervisor_generation: u64,
    pub run_id: Uuid,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub run_generation: u64,
    pub core_generation: u64,
    pub team_revision: u64,
    pub phase: SupervisorRunPhase,
    pub manifest_hash: String,
    pub context_captured_at: String,
    pub observed_at: String,
    pub read_only: bool,
    pub execution_available: bool,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReadMember {
    pub agent_id: String,
    pub parent_agent_id: Option<String>,
    pub assignment_id: Option<String>,
    pub generation: u64,
    pub status: BoundedReadText,
    pub declared_task: BoundedReadText,
    pub observation_coverage: BoundedReadText,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorTeamRead {
    pub observation: SupervisorReadObservation,
    pub objective: BoundedReadText,
    pub objective_revision: u64,
    pub draft_revision: u64,
    pub roster: Vec<SupervisorReadMember>,
    pub sealed_evidence: Vec<SupervisorEvidenceHandle>,
    pub coverage: &'static str,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorEvidenceRead {
    pub observation: SupervisorReadObservation,
    pub handle: SupervisorEvidenceHandle,
    pub source: InboxSourceReference,
    pub author: InboxAuthor,
    pub evidence_kind: EvidenceKind,
    pub title: BoundedReadText,
    pub detail: BoundedReadText,
    pub detail_access: TeamEvidenceDetailAccess,
    pub untrusted_data: bool,
}
#[derive(Debug, Serialize)]
#[serde(tag = "tool", content = "result")]
pub enum SupervisorReadResponse {
    #[serde(rename = "team.snapshot")]
    TeamSnapshot(Box<SupervisorTeamRead>),
    #[serde(rename = "evidence.read")]
    EvidenceRead(Box<SupervisorEvidenceRead>),
}

/// A non-Clone, non-serializable borrow, minted only after a fresh permit's one
/// submission succeeds. Neither an admitted record nor a claimed UUID can mint it.
/// Read calls do not claim/submit again. Drop this owner when its transport ends.
///
/// ```compile_fail
/// use codeswitch_orchestrator::supervisor_read_tools::LiveSupervisorReads;
/// let owner: LiveSupervisorReads<'_, '_> = serde_json::from_str("{}").unwrap();
/// ```
pub struct LiveSupervisorReads<'store, 'core> {
    store: &'store Store,
    session: &'core CoreSession,
    dispatch_id: Uuid,
    attempt_digest: String,
    sealed: SupervisorTeamContextSnapshot,
}

struct Observation {
    admission_revision: u64,
    execution: ExecutionSnapshot,
    guards: Vec<ProjectionGuard>,
    team: TeamPlanSnapshot,
}

impl<'store> AdmissionService<'store> {
    /// Variant of the existing trusted submission entry, not a model tool.
    /// Consumes the same fresh permit, calls the same claim gates and invokes the
    /// supplied existing transport callback exactly once. A callback failure
    /// returns no owner and leaves the claimed attempt for normal reconciliation.
    pub fn submit_supervisor_with_reads<'core>(
        &self,
        session: &'core CoreSession,
        permit: DispatchPermit,
        frame: &OutboundFrame,
        submit: impl FnOnce(&[u8]) -> Result<()>,
    ) -> Result<LiveSupervisorReads<'store, 'core>> {
        let snapshot = self.snapshot()?;
        let mut attempt = snapshot
            .attempts
            .get(&permit.dispatch_id)
            .cloned()
            .ok_or_else(unavailable)?;
        let AdmissionSubject::Supervisor {
            run_id,
            action_id,
            generation,
        } = attempt.subject
        else {
            return Err(unavailable());
        };
        let sealed = TeamContextService::new(self.store)
            .supervisor_snapshot(run_id, action_id)?
            .ok_or_else(unavailable)?;
        if attempt.state != AdmissionState::Reserved
            || attempt.core_instance != session.instance()
            || attempt.core_generation != session.generation()
            || sealed.core_instance != session.instance()
            || sealed.core_generation != session.generation()
            || sealed.run_generation != generation
            || sealed.project_id != attempt.project_id
            || sealed.conversation_id != attempt.conversation_id
            || sealed.package.manifest.content_hash != attempt.context_hash
            || sealed.entries.len() > MAX_HANDLES
            || sealed.captured_at.len() > 64
        {
            return Err(unavailable());
        }
        // Pin the exact expected claim. This token cannot be reconstructed from
        // this digest; all fields and its Store/CoreSession borrows are private.
        attempt.state = AdmissionState::Claimed;
        let owner = LiveSupervisorReads {
            store: self.store,
            session,
            dispatch_id: attempt.dispatch_id,
            attempt_digest: attempt_digest(&attempt)?,
            sealed,
        };
        self.submit_once(session, permit, frame, submit)?;
        {
            let _gate = self.store.dispatch_guard().map_err(|_| unavailable())?;
            owner.current()?;
        }
        Ok(owner)
    }
}

impl LiveSupervisorReads<'_, '_> {
    /// Bounded wire entry for the original trusted provider-tool router. The live
    /// owner, not these JSON arguments, chooses the action and all authority.
    pub fn read_json(&self, input: &str) -> Result<String> {
        if input.len() > MAX_REQUEST_BYTES {
            return Err(unavailable());
        }
        let request = serde_json::from_str(input).map_err(|_| unavailable())?;
        let result = self.read(&request)?;
        serde_json::to_string(&result).map_err(|_| unavailable())
    }
    pub fn read(&self, request: &SupervisorReadRequest) -> Result<SupervisorReadResponse> {
        self.read_inner(request, || {}).map_err(|_| unavailable())
    }
    fn read_inner(
        &self,
        request: &SupervisorReadRequest,
        between: impl FnOnce(),
    ) -> Result<SupervisorReadResponse> {
        let gate = self.store.dispatch_guard().map_err(|_| unavailable())?;
        let before = self.current()?;
        let response = match request {
            SupervisorReadRequest::TeamSnapshot {} => self.team_snapshot(&before)?,
            SupervisorReadRequest::EvidenceRead {
                sequence,
                update_id,
            } => self.evidence_read(&before, *sequence, update_id)?,
        };
        if serde_json::to_vec(&response)
            .map_err(|_| unavailable())?
            .len()
            > MAX_RESPONSE_BYTES
        {
            return Err(unavailable());
        }
        drop(gate);
        between();
        let _gate = self.store.dispatch_guard().map_err(|_| unavailable())?;
        let after = self.current()?;
        if before.admission_revision != after.admission_revision
            || before.execution.revision != after.execution.revision
            || before.guards != after.guards
            || before.team != after.team
        {
            return Err(unavailable());
        }
        Ok(response)
    }
    /// Caller keeps the same original Store dispatch guard through the next
    /// bounded write. This rechecks authority, not the truth of later activity.
    pub(crate) fn revalidate_for_delivery(
        &self,
        _gate: &codeswitch_storage::DispatchGuard<'_>,
    ) -> Result<()> {
        self.current().map(|_| ())
    }
    fn current(&self) -> Result<Observation> {
        let admission = AdmissionService::new(self.store);
        let snapshot = admission.snapshot()?;
        let attempt = snapshot
            .attempts
            .get(&self.dispatch_id)
            .ok_or_else(unavailable)?;
        if attempt.state != AdmissionState::Claimed
            || attempt.core_instance != self.session.instance()
            || attempt.core_generation != self.session.generation()
            || attempt_digest(attempt)? != self.attempt_digest
        {
            return Err(unavailable());
        }
        let current = admission.current_run(
            self.session,
            &attempt.subject,
            DispatchPhase::Claimed(self.dispatch_id),
            None,
            None,
        )?;
        let profile = eligible_profile(
            self.store,
            &snapshot,
            attempt.profile_id,
            &current.connection,
            AdmissionRole::Supervisor,
        )?;
        validate_profile_scope(profile, &current)?;
        validate_admitted_context(self.session, attempt, profile, &current)?;
        eligible_policy(
            &snapshot,
            current.project_id,
            current.policy_revision,
            attempt.profile_id,
            attempt.mode,
        )?;
        check_reserved_capacity(&snapshot, attempt)?;
        validate_claimed_ack(&snapshot, attempt)?;
        let execution = admission.current_core(self.session)?;
        if execution.revision != current.execution_revision {
            return Err(unavailable());
        }
        let run = execution
            .supervisor_runs
            .get(&self.sealed.run_id)
            .ok_or_else(unavailable)?;
        let team = PlanRegistry::new(self.store)
            .authenticated_snapshot(run.bindings.team_id)?
            .ok_or_else(unavailable)?;
        if run.bindings.team_id != self.sealed.team_id
            || run.bindings.supervisor_id != self.sealed.supervisor_id
            || run.bindings.supervisor_generation != self.sealed.supervisor_generation
            || run.bindings.phase != self.sealed.phase
            || team.revision != self.sealed.team_revision
            || current.context_hash != self.sealed.package.manifest.content_hash
        {
            return Err(unavailable());
        }
        // Reauthenticate the immutable original seal, not a replacement context
        // projection that happens to contain a previously known source handle.
        let sealed = TeamContextService::new(self.store)
            .supervisor_snapshot(self.sealed.run_id, self.sealed.action_id)?
            .ok_or_else(unavailable)?;
        if serde_json::to_value(&sealed).map_err(|_| unavailable())?
            != serde_json::to_value(&self.sealed).map_err(|_| unavailable())?
        {
            return Err(unavailable());
        }
        Ok(Observation {
            admission_revision: snapshot.revision,
            execution,
            guards: current.guards,
            team,
        })
    }
    fn header(&self, observed: &Observation) -> SupervisorReadObservation {
        SupervisorReadObservation {
            project_id: self.sealed.project_id,
            conversation_id: self.sealed.conversation_id,
            team_id: self.sealed.team_id,
            supervisor_id: self.sealed.supervisor_id,
            supervisor_generation: self.sealed.supervisor_generation,
            run_id: self.sealed.run_id,
            action_id: self.sealed.action_id,
            dispatch_id: self.dispatch_id,
            run_generation: self.sealed.run_generation,
            core_generation: self.session.generation(),
            team_revision: observed.team.revision,
            phase: self.sealed.phase.clone(),
            manifest_hash: self.sealed.package.manifest.content_hash.clone(),
            context_captured_at: self.sealed.captured_at.clone(),
            observed_at: chrono::Utc::now().to_rfc3339(),
            read_only: true,
            execution_available: false,
        }
    }
    fn team_snapshot(&self, observed: &Observation) -> Result<SupervisorReadResponse> {
        let members = match self.sealed.phase {
            SupervisorRunPhase::Planning { .. } => vec![ContextParticipant {
                agent_id: self.sealed.supervisor_id.to_string(),
                parent_agent_id: None,
                assignment_id: None,
                generation: self.sealed.supervisor_generation,
                status: "Active admitted planning action".into(),
                declared_task: observed.team.objective.clone(),
                last_received_watermark: 0,
                observation_coverage:
                    "Planning metadata only; no approved worker authority or evidence handles."
                        .into(),
            }],
            SupervisorRunPhase::Review { .. } => {
                let recipients = TeamInboxService::new(self.store)
                    .recipients(self.session, self.sealed.team_id)?;
                if recipients.team_revision != observed.team.revision
                    || recipients.recipients.len() > 3
                    || !recipients.recipients.iter().any(|r| {
                        Some(r) == self.sealed.recipient.as_ref() && r.role == InboxRole::Supervisor
                    })
                {
                    return Err(unavailable());
                }
                let mut roster = team_context::roster(
                    self.store,
                    &observed.team,
                    &observed.execution,
                    &recipients.recipients,
                )?;
                for member in &mut roster {
                    if member.agent_id == self.sealed.supervisor_id.to_string() {
                        member.status = "Active admitted supervisor review action".into();
                    }
                }
                roster
            }
        };
        let roster = members
            .into_iter()
            .map(|m| SupervisorReadMember {
                agent_id: m.agent_id,
                parent_agent_id: m.parent_agent_id,
                assignment_id: m.assignment_id,
                generation: m.generation,
                status: bounded(&m.status, 2048),
                declared_task: bounded(&m.declared_task, 2048),
                observation_coverage: bounded(&m.observation_coverage, 2048),
            })
            .collect();
        let handles = self
            .sealed
            .entries
            .iter()
            .map(|e| SupervisorEvidenceHandle {
                sequence: e.sequence,
                update_id: e.update.update_id.clone(),
                event_id: e.update.source.event_id,
            })
            .collect();
        Ok(SupervisorReadResponse::TeamSnapshot(Box::new(SupervisorTeamRead {
            observation: self.header(observed),
            objective: bounded(&observed.team.objective, 4096),
            objective_revision: observed.team.objective_revision,
            draft_revision: observed.team.draft_revision,
            roster,
            sealed_evidence: handles,
            coverage: "Current durable core activity within this action's approved scope. Evidence handles are limited to its original sealed input; this read does not ingest, deliver, acknowledge or establish comprehension. Unrecorded native activity is unavailable.",
        })))
    }
    fn evidence_read(
        &self,
        observed: &Observation,
        sequence: u64,
        update_id: &str,
    ) -> Result<SupervisorReadResponse> {
        if sequence == 0
            || update_id.len() != 64
            || !update_id.bytes().all(|b| b.is_ascii_hexdigit())
            || !matches!(self.sealed.phase, SupervisorRunPhase::Review { .. })
        {
            return Err(unavailable());
        }
        let sealed = self
            .sealed
            .entries
            .iter()
            .find(|e| e.sequence == sequence && e.update.update_id == update_id)
            .ok_or_else(unavailable)?;
        let recipient = self.sealed.recipient.clone().ok_or_else(unavailable)?;
        if sealed.recipient != recipient {
            return Err(unavailable());
        }
        let result = TeamContextPreviewService::new(self.store).read_evidence(
            self.session,
            &TeamEvidenceReadRequest {
                recipient,
                expected_team_revision: observed.team.revision,
                sequence,
                update_id: update_id.into(),
            },
        )?;
        if result.entry.recipient != sealed.recipient
            || result.entry.sequence != sealed.sequence
            || result.entry.update.update_id != sealed.update.update_id
            || result.entry.update.source != sealed.update.source
            || result.entry.update.author != sealed.update.author
            || result.entry.update.instruction
            || result.entry.update.simulation
            || result.execution_available
            || !result.preview_only
        {
            return Err(unavailable());
        }
        validate_source(&result.entry.update.source)?;
        let mut detail = bounded(&result.entry.update.detail, 8192);
        detail.truncated |= result.entry.update.detail_truncated;
        Ok(SupervisorReadResponse::EvidenceRead(Box::new(
            SupervisorEvidenceRead {
                observation: self.header(observed),
                handle: SupervisorEvidenceHandle {
                    sequence,
                    update_id: update_id.into(),
                    event_id: sealed.update.source.event_id,
                },
                source: result.entry.update.source,
                author: result.entry.update.author,
                evidence_kind: result.entry.update.evidence_kind,
                title: bounded(&result.entry.update.title, 2048),
                detail,
                detail_access: result.detail_access,
                untrusted_data: true,
            },
        )))
    }
}
fn attempt_digest(record: &AdmittedAttempt) -> Result<String> {
    Ok(hash(
        &serde_json::to_vec(record).map_err(|_| unavailable())?,
    ))
}
fn bounded(text: &str, max: usize) -> BoundedReadText {
    let mut text = redact_text(text);
    let truncated = text.len() > max;
    if truncated {
        let mut end = max;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    BoundedReadText { text, truncated }
}
fn validate_source(source: &InboxSourceReference) -> Result<()> {
    if source.projection_key.len() > 512
        || source.command_id.len() > 256
        || source.event_kind.len() > 128
        || source.recorded_at.len() > 64
        || source.event_digest.len() != 64
        || source.projection_digest.len() != 64
        || source.event_id.is_nil()
        || source.revision == 0
        || source.event_sequence == 0
    {
        return Err(unavailable());
    }
    Ok(())
}
fn unavailable() -> Error {
    Error::Permission(
        "Supervisor read tool is unavailable for this live action or sealed evidence handle."
            .into(),
    )
}

#[cfg(test)]
#[path = "supervisor_read_tools_tests.rs"]
mod tests;
