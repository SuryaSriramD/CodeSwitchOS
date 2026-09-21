//! Selected-team, read-only decision/proposal history. No decision, receipt or
//! admission state is advanced by these reads. Prior-source guidance is data.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    plan_desktop::ProductionSelectionRequest,
    service::CoordinatorService,
    supervisor_instructions::{
        SupervisorDecisionEvidence, SupervisorDecisionKind, SupervisorDecisionProgress,
        SupervisorDecisionRecord, SupervisorDecisionSource, SupervisorInstructionRecord,
        SupervisorInstructionService,
    },
    team_inbox::{InboxRecipient, InboxRole, TeamInboxService},
    Error, Result,
};
use codeswitch_storage::Store;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PREFIX: &str = "supervisor.decision.v1:";
const SCAN_LIMIT: usize = 64;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorInstructionsRequest {
    pub selection: ProductionSelectionRequest,
    pub expected_team_revision: u64,
    /// None selects decision history; a current assignment selects its proposals.
    pub target_assignment_id: Option<Uuid>,
    pub after: Option<String>,
    pub limit: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorInstructionsBinding {
    pub selection_revision: u64,
    pub team_revision: u64,
    pub supervisor: InboxRecipient,
    pub workers: Vec<InboxRecipient>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorDecisionSummary {
    pub decision_id: Uuid,
    pub command_id: String,
    pub source: SupervisorDecisionSource,
    pub kind: SupervisorDecisionKind,
    pub note: String,
    pub evidence: Vec<SupervisorDecisionEvidence>,
    pub proposed_instruction_ids: Vec<Uuid>,
    pub recorded_at: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorInstructionItem {
    pub record: SupervisorInstructionRecord,
    pub source: SupervisorDecisionSource,
    pub decision_recorded_at: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorInstructionsPage {
    pub request: SupervisorInstructionsRequest,
    pub binding: SupervisorInstructionsBinding,
    pub captured_at: String,
    pub progress: SupervisorDecisionProgress,
    pub decisions: Vec<SupervisorDecisionSummary>,
    pub instructions: Vec<SupervisorInstructionItem>,
    pub proposed_through: Option<u64>,
    pub scanned_records: usize,
    pub next_cursor: Option<String>,
    pub read_only: bool,
    pub execution_available: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum Position {
    Decisions {
        after: String,
        upper: String,
    },
    Instructions {
        after: u64,
        instruction_id: Uuid,
        through: u64,
    },
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    version: u8,
    binding: SupervisorInstructionsBinding,
    core_instance: Uuid,
    core_generation: u64,
    decision_revision: u64,
    target_assignment_id: Option<Uuid>,
    position: Position,
}

impl CoordinatorService {
    pub fn supervisor_instructions_history(
        &self,
        session: &CoreSession,
        request: &SupervisorInstructionsRequest,
    ) -> Result<SupervisorInstructionsPage> {
        // Do not expose source/provider/persistence error strings to the renderer.
        self.read_supervisor_instructions(session, request, || {})
            .map_err(|_| unavailable())
    }
    fn read_supervisor_instructions(
        &self,
        session: &CoreSession,
        request: &SupervisorInstructionsRequest,
        between: impl FnOnce(),
    ) -> Result<SupervisorInstructionsPage> {
        if !(1..=16).contains(&request.limit)
            || request.expected_team_revision == 0
            || request.target_assignment_id.is_some_and(|id| id.is_nil())
            || request
                .after
                .as_ref()
                .is_some_and(|c| c.is_empty() || c.len() > 8192)
        {
            return Err(unavailable());
        }
        let binding = self.instruction_selection(session, request)?;
        let page = read_page(&self.store, session, request, binding.clone())?;
        between();
        if self.instruction_selection(session, request)? != binding {
            return Err(unavailable());
        }
        Ok(page)
    }
    fn instruction_selection(
        &self,
        session: &CoreSession,
        request: &SupervisorInstructionsRequest,
    ) -> Result<SupervisorInstructionsBinding> {
        let core = ExecutionAuthority::new(&self.store).snapshot()?;
        if core.core_instance != Some(session.instance())
            || core.core_generation != session.generation()
        {
            return Err(unavailable());
        }
        let view = self.production_plan_snapshot()?;
        let selection = view.selection.ok_or_else(unavailable)?;
        let team = view.team.ok_or_else(unavailable)?;
        if view.project_id != Some(request.selection.expected_project_id)
            || selection.project_id != request.selection.expected_project_id
            || selection.revision != request.selection.expected_selection_revision
            || selection.team_id != request.selection.expected_team_id
            || team.team_id != selection.team_id
            || team.revision != request.expected_team_revision
            || team.supervisor_id != selection.supervisor_id
        {
            return Err(unavailable());
        }
        let roster = TeamInboxService::new(&self.store).recipients(session, team.team_id)?;
        if roster.team_revision != team.revision {
            return Err(unavailable());
        }
        let supervisor = roster
            .recipients
            .iter()
            .find(|r| r.role == InboxRole::Supervisor)
            .cloned()
            .ok_or_else(unavailable)?;
        let workers: Vec<_> = roster
            .recipients
            .into_iter()
            .filter(|r| r.role == InboxRole::Worker)
            .collect();
        if request
            .target_assignment_id
            .is_some_and(|id| !workers.iter().any(|w| w.assignment_id == Some(id)))
        {
            return Err(unavailable());
        }
        Ok(SupervisorInstructionsBinding {
            selection_revision: selection.revision,
            team_revision: team.revision,
            supervisor,
            workers,
        })
    }
}

// Shared read algorithm; the only public desktop entry derives this binding
// from the current registered selection before and after the read.
fn read_page(
    store: &Store,
    session: &CoreSession,
    request: &SupervisorInstructionsRequest,
    binding: SupervisorInstructionsBinding,
) -> Result<SupervisorInstructionsPage> {
    if !(1..=16).contains(&request.limit) {
        return Err(unavailable());
    }
    if !recipient_bounded(&binding.supervisor)
        || binding.workers.len() > 2
        || binding
            .workers
            .iter()
            .any(|worker| !recipient_bounded(worker))
    {
        return Err(unavailable());
    }
    let service = SupervisorInstructionService::new(store);
    let progress = service.progress(&binding.supervisor)?;
    let cursor: Option<Cursor> = request
        .after
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|_| unavailable())?;
    if cursor.as_ref().is_some_and(|c| {
        c.version != 1
            || c.binding != binding
            || c.core_instance != session.instance()
            || c.core_generation != session.generation()
            || c.decision_revision != progress.revision
            || c.target_assignment_id != request.target_assignment_id
    }) {
        return Err(unavailable());
    }
    let mut decisions = Vec::new();
    let mut instructions = Vec::new();
    let proposed_through;
    let scanned_records;
    let next;
    if let Some(assignment) = request.target_assignment_id {
        let target = binding
            .workers
            .iter()
            .find(|w| w.assignment_id == Some(assignment))
            .ok_or_else(unavailable)?;
        let after = match cursor.as_ref().map(|c| &c.position) {
            Some(Position::Instructions {
                after,
                instruction_id,
                through,
            }) => {
                let anchor = service
                    .instruction(*instruction_id)?
                    .ok_or_else(unavailable)?;
                if *after == 0
                    || *after >= *through
                    || anchor.sequence != *after
                    || anchor.target != *target
                {
                    return Err(unavailable());
                }
                *after
            }
            None => 0,
            _ => return Err(unavailable()),
        };
        let page = service.pending(target, after, request.limit)?;
        if let Some(Cursor {
            position: Position::Instructions { through, .. },
            ..
        }) = &cursor
        {
            if *through != page.proposed_through {
                return Err(unavailable());
            }
        }
        proposed_through = Some(page.proposed_through);
        scanned_records = page.entries.len();
        for record in page.entries {
            let decision = service
                .decision(record.decision_id)?
                .ok_or_else(unavailable)?;
            if decision.supervisor != binding.supervisor
                || !binding.workers.contains(&record.target)
            {
                return Err(unavailable());
            }
            validate_decision(&decision)?;
            validate_instruction(&record)?;
            instructions.push(SupervisorInstructionItem {
                record,
                source: decision.source,
                decision_recorded_at: decision.recorded_at,
            });
        }
        next = page.next_after.map(|after| Position::Instructions {
            after,
            instruction_id: instructions
                .last()
                .expect("pending page has entries")
                .record
                .instruction_id,
            through: page.proposed_through,
        });
        if service
            .pending(target, page.proposed_through, 1)?
            .proposed_through
            != page.proposed_through
        {
            return Err(unavailable());
        }
    } else {
        let (after, upper) = match cursor.as_ref().map(|c| &c.position) {
            Some(Position::Decisions { after, upper }) if after < upper => {
                // Cursor positions are authenticated existing keys, not source authority.
                for key in [after, upper] {
                    service
                        .decision(decision_id(key)?)?
                        .ok_or_else(unavailable)?;
                }
                (Some(after.as_str()), Some(upper.as_str()))
            }
            None => (None, None),
            _ => return Err(unavailable()),
        };
        let page = store
            .projection_keys_page(PREFIX, after, upper, SCAN_LIMIT)
            .map_err(|_| unavailable())?;
        let mut scanned = 0;
        for key in &page.keys {
            let decision = service
                .decision(decision_id(key)?)?
                .ok_or_else(unavailable)?;
            scanned += 1;
            if decision.supervisor == binding.supervisor {
                validate_decision(&decision)?;
                decisions.push(summary(decision));
                if decisions.len() == request.limit {
                    break;
                }
            }
        }
        scanned_records = scanned;
        proposed_through = None;
        next = if scanned < page.keys.len() || page.has_more {
            Some(Position::Decisions {
                after: page
                    .keys
                    .get(scanned.saturating_sub(1))
                    .ok_or_else(unavailable)?
                    .clone(),
                upper: page.upper_bound.ok_or_else(unavailable)?,
            })
        } else {
            None
        };
    }
    if service.progress(&binding.supervisor)? != progress {
        return Err(unavailable());
    }
    let next_cursor = next
        .map(|position| {
            serde_json::to_string(&Cursor {
                version: 1,
                binding: binding.clone(),
                core_instance: session.instance(),
                core_generation: session.generation(),
                decision_revision: progress.revision,
                target_assignment_id: request.target_assignment_id,
                position,
            })
        })
        .transpose()
        .map_err(|_| unavailable())?;
    Ok(SupervisorInstructionsPage {
        request: request.clone(),
        binding,
        captured_at: chrono::Utc::now().to_rfc3339(),
        progress,
        decisions,
        instructions,
        proposed_through,
        scanned_records,
        next_cursor,
        read_only: true,
        execution_available: false,
    })
}
fn recipient_bounded(recipient: &InboxRecipient) -> bool {
    !recipient.project_id.is_nil()
        && !recipient.team_id.is_nil()
        && !recipient.conversation_id.is_nil()
        && !recipient.agent_id.is_nil()
        && recipient.generation > 0
        && recipient.approved_plan_revision > 0
        && recipient.approved_plan_hash.len() == 64
        && recipient
            .approved_plan_hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
}
fn text_bound(value: &str, max: usize) -> bool {
    !value.is_empty() && value.len() <= max && !value.contains('\0')
}
fn validate_decision(record: &SupervisorDecisionRecord) -> Result<()> {
    let source = &record.source;
    if record.decision_id.is_nil()
        || !text_bound(&record.command_id, 256)
        || source.run_id.is_nil()
        || source.action_id.is_nil()
        || source.run_generation == 0
        || [
            &source.context_receipt_command_id,
            &source.admission_command_id,
            &source.result_command_id,
        ]
        .iter()
        .any(|s| !text_bound(s, 256))
        || !text_bound(&record.note, 2048)
        || !text_bound(&record.recorded_at, 64)
        || record.evidence.is_empty()
        || record.evidence.len() > 16
        || record.instructions.len() > 2
        || record.evidence.iter().any(|e| {
            e.sequence == 0
                || !text_bound(&e.update_id, 512)
                || !text_bound(&e.source.projection_key, 512)
                || !text_bound(&e.source.command_id, 256)
                || e.source.event_id.is_nil()
                || !text_bound(&e.source.event_kind, 128)
                || !text_bound(&e.source.recorded_at, 64)
                || e.source.event_digest.len() != 64
                || e.source.projection_digest.len() != 64
                || e.source.revision == 0
                || e.source.event_sequence == 0
        })
    {
        return Err(unavailable());
    }
    for instruction in &record.instructions {
        validate_instruction(instruction)?;
    }
    Ok(())
}
fn validate_instruction(record: &SupervisorInstructionRecord) -> Result<()> {
    if record.instruction_id.is_nil()
        || record.decision_id.is_nil()
        || record.sequence == 0
        || !recipient_bounded(&record.target)
        || record.execution_available
        || record.delivery_status != "notQueued"
        || !text_bound(&record.guidance, 8192)
        || record.approved_scope.is_empty()
        || record.approved_scope.len() > 16
        || record.approved_scope.iter().any(|s| !text_bound(s, 4096))
    {
        return Err(unavailable());
    }
    Ok(())
}
fn summary(record: SupervisorDecisionRecord) -> SupervisorDecisionSummary {
    SupervisorDecisionSummary {
        decision_id: record.decision_id,
        command_id: record.command_id,
        source: record.source,
        kind: record.kind,
        note: record.note,
        evidence: record.evidence,
        proposed_instruction_ids: record
            .instructions
            .iter()
            .map(|i| i.instruction_id)
            .collect(),
        recorded_at: record.recorded_at,
    }
}
fn decision_id(key: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(key.strip_prefix(PREFIX).ok_or_else(unavailable)?)
        .map_err(|_| unavailable())?;
    if id.is_nil() || key != format!("{PREFIX}{id}") {
        return Err(unavailable());
    }
    Ok(id)
}
fn unavailable() -> Error {
    Error::Permission("Supervisor history could not be verified for the current production selection. Refresh the plan and try again.".into())
}

#[cfg(test)]
#[path = "supervisor_instructions_desktop_tests.rs"]
mod tests;
