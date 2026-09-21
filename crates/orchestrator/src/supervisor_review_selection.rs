//! Authenticated, current-selection-bound trigger discovery. This read cannot
//! select evidence, admit inference, acknowledge charges or reconstruct an owner.
use crate::{
    execution::{CoreSession, ExecutionAuthority},
    plan_desktop::ProductionSelectionRequest,
    plans::{PlanRegistry, TeamPlanStatus},
    service::{projects::authenticated_current_project, CoordinatorService},
    supervisor_instructions::{SupervisorDecisionProgress, SupervisorInstructionService},
    supervisor_triggers::{
        SupervisorTriggerEvidence, SupervisorTriggerScanProgress, SupervisorTriggerService,
    },
    team_inbox::{InboxRecipient, InboxRole, TeamInboxService},
    Error, Result,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const PAGE_LIMIT: usize = 16;
const OUTPUT_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorReviewSelectionRequest {
    pub selection: ProductionSelectionRequest,
    pub expected_team_revision: u64,
    pub cursor: Option<SupervisorReviewCursor>,
    pub limit: usize,
}
impl SupervisorReviewSelectionRequest {
    /// Shape checks only. Expected fields are constraints, never authority.
    pub fn validate_shape(&self) -> Result<()> {
        if self.selection.expected_project_id.is_nil()
            || self.selection.expected_team_id.is_nil()
            || self.selection.expected_selection_revision == 0
            || self.expected_team_revision == 0
            || !(1..=PAGE_LIMIT).contains(&self.limit)
            || self.cursor.as_ref().is_some_and(|c| {
                c.core_instance.is_nil()
                    || c.core_generation == 0
                    || c.selection_revision != self.selection.expected_selection_revision
                    || c.team_revision != self.expected_team_revision
                    || c.after == 0
                    || c.after >= c.registered_through
            })
        {
            return Err(unavailable());
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SupervisorReviewCursor {
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub selection_revision: u64,
    pub team_revision: u64,
    pub trigger_revision: u64,
    pub decision_revision: u64,
    pub registered_through: u64,
    pub after: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReviewAttemptReference {
    pub attempt: u64,
    pub admission_command_id: String,
    pub dispatch_id: Uuid,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReviewSelectionEntry {
    pub trigger_id: String,
    pub ordinal: u64,
    pub source_team_revision: u64,
    pub source_core_instance: Uuid,
    pub source_core_generation: u64,
    pub recorded_at: String,
    pub evidence: Vec<SupervisorTriggerEvidence>,
    pub unresolved_sequences: Vec<u64>,
    pub latest_attempt: Option<SupervisorReviewAttemptReference>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SupervisorReviewSelectionPage {
    pub request: SupervisorReviewSelectionRequest,
    pub recipient: InboxRecipient,
    pub trigger_progress: SupervisorTriggerScanProgress,
    pub decision_progress: SupervisorDecisionProgress,
    pub entries: Vec<SupervisorReviewSelectionEntry>,
    pub next_cursor: Option<SupervisorReviewCursor>,
    pub coverage: String,
    pub read_only: bool,
    pub execution_available: bool,
}
#[derive(PartialEq, Eq)]
struct Binding {
    core_instance: Uuid,
    core_generation: u64,
    project_revision: u64,
    selection_revision: u64,
    team_revision: u64,
    recipient: InboxRecipient,
}
impl CoordinatorService {
    pub fn supervisor_review_selection(
        &self,
        session: &CoreSession,
        request: &SupervisorReviewSelectionRequest,
    ) -> Result<SupervisorReviewSelectionPage> {
        self.read_supervisor_review_selection(session, request)
            .map_err(|_| unavailable())
    }
    fn review_selection_binding(
        &self,
        session: &CoreSession,
        request: &SupervisorReviewSelectionRequest,
    ) -> Result<Binding> {
        let core = ExecutionAuthority::new(&self.store).snapshot()?;
        if core.core_instance != Some(session.instance())
            || core.core_generation != session.generation()
        {
            return Err(unavailable());
        }
        let (_, original_project) =
            authenticated_current_project(&self.store, request.selection.expected_project_id)?;
        let (selection, guards) = self.selected_plan_bounded(&request.selection)?;
        if guards.first() != Some(&original_project) {
            return Err(unavailable());
        }
        // The legacy selection loader checks shape only. Bind the complete
        // selected IDs and registration data to their original immutable receipt.
        let selected_guard = guards.get(1).ok_or_else(unavailable)?;
        let (authenticated_selection, authenticated_guard, source) = self
            .authenticated_plan_selection(selection.project_id)?
            .ok_or_else(unavailable)?;
        if serde_json::to_value(&authenticated_selection).map_err(persist)?
            != serde_json::to_value(&selection).map_err(persist)?
            || &authenticated_guard != selected_guard
        {
            return Err(unavailable());
        }
        if source == crate::conversations::PlanSelectionSource::LegacyPrimary {
            let selected_head = self
                .store
                .load_projection(&selected_guard.key)
                .map_err(persist)?
                .ok_or_else(unavailable)?;
            let selected_command = self
                .store
                .latest_command_id(&selected_guard.key)
                .map_err(persist)?
                .ok_or_else(unavailable)?;
            let selected_evidence = self
                .store
                .load_command_evidence(&selected_guard.key, &selected_command)
                .map_err(persist)?
                .ok_or_else(unavailable)?;
            let selected_event = selected_evidence.events.first().ok_or_else(unavailable)?;
            if selected_head.revision != selected_guard.expected_revision
                || selected_head.value != serde_json::to_value(&selection).map_err(persist)?
                || selected_evidence.projection != selected_head.value
                || selected_evidence.result.revision != selection.revision
                || selected_evidence.events.len() != 1
                || selected_event.kind != "productionPlanSelectionReserved"
                || selected_event.project_id != selection.project_id.to_string()
                || selected_event.sequence == 0
                || Uuid::parse_str(&selected_event.id).is_err()
                || selected_event.payload
                    != serde_json::json!({"teamId":selection.team_id,"conversationId":selection.conversation_id,"actor":"user"})
            {
                return Err(unavailable());
            }
        }
        let team = PlanRegistry::new(&self.store)
            .authenticated_snapshot(selection.team_id)?
            .ok_or_else(unavailable)?;
        let approved = team.approved.as_ref().ok_or_else(unavailable)?;
        if team.status != TeamPlanStatus::Approved
            || team.revision != request.expected_team_revision
            || team.project_id != selection.project_id
            || team.conversation_id != selection.conversation_id
            || team.supervisor_id != selection.supervisor_id
            || team.team_id != selection.team_id
        {
            return Err(unavailable());
        }
        let roster = TeamInboxService::new(&self.store).recipients(session, selection.team_id)?;
        let supervisor = roster
            .recipients
            .into_iter()
            .find(|r| r.role == InboxRole::Supervisor)
            .ok_or_else(unavailable)?;
        if roster.team_revision != team.revision
            || supervisor.project_id != team.project_id
            || supervisor.conversation_id != team.conversation_id
            || supervisor.team_id != team.team_id
            || supervisor.agent_id != team.supervisor_id
            || supervisor.generation != team.supervisor_generation
            || supervisor.approved_plan_revision != approved.revision
            || supervisor.approved_plan_hash != approved.content_hash
            || supervisor.assignment_id.is_some()
            || supervisor.parent_agent_id.is_some()
            || supervisor.parent_generation.is_some()
        {
            return Err(unavailable());
        }
        Ok(Binding {
            core_instance: session.instance(),
            core_generation: session.generation(),
            project_revision: original_project.expected_revision,
            selection_revision: selection.revision,
            team_revision: team.revision,
            recipient: supervisor,
        })
    }
    fn read_supervisor_review_selection(
        &self,
        session: &CoreSession,
        request: &SupervisorReviewSelectionRequest,
    ) -> Result<SupervisorReviewSelectionPage> {
        request.validate_shape()?;
        // All work in this gate is bounded Store metadata/receipt reading. No
        // process, external file read, provider call or write occurs here.
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        let binding = self.review_selection_binding(session, request)?;
        let triggers = SupervisorTriggerService::new(&self.store);
        let instructions = SupervisorInstructionService::new(&self.store);
        let trigger_progress = triggers.progress(&binding.recipient)?;
        let decision_progress = instructions.progress(&binding.recipient)?;
        let cursor = |after| SupervisorReviewCursor {
            core_instance: binding.core_instance,
            core_generation: binding.core_generation,
            selection_revision: binding.selection_revision,
            team_revision: binding.team_revision,
            trigger_revision: trigger_progress.revision,
            decision_revision: decision_progress.revision,
            registered_through: trigger_progress.trigger_count,
            after,
        };
        let after = request.cursor.as_ref().map_or(0, |c| c.after);
        if request.cursor.as_ref().is_some_and(|c| c != &cursor(after)) {
            return Err(unavailable());
        }
        let page = triggers.list(&binding.recipient, after, request.limit)?;
        if page.recipient != binding.recipient
            || page.registered_through != trigger_progress.trigger_count
            || page.entries.len() > request.limit
            || page.execution_available
        {
            return Err(unavailable());
        }
        let mut entries = Vec::with_capacity(page.entries.len());
        for (offset, view) in page.entries.into_iter().enumerate() {
            let record = view.trigger;
            if record.recipient != binding.recipient
                || record.ordinal != after + offset as u64 + 1
                || record.evidence.is_empty()
                || record.evidence.len() > 16
                || view.unresolved_sequences.len() > record.evidence.len()
                || view.execution_available
                || record.execution_available
            {
                return Err(unavailable());
            }
            entries.push(SupervisorReviewSelectionEntry {
                trigger_id: record.trigger_id,
                ordinal: record.ordinal,
                source_team_revision: record.team_revision,
                source_core_instance: record.core_instance,
                source_core_generation: record.core_generation,
                recorded_at: record.recorded_at,
                evidence: record.evidence,
                unresolved_sequences: view.unresolved_sequences,
                latest_attempt: view
                    .latest_attempt
                    .map(|a| SupervisorReviewAttemptReference {
                        attempt: a.binding.attempt,
                        admission_command_id: a.admission_command_id,
                        dispatch_id: a.admitted.dispatch_id,
                    }),
            });
        }
        let next_cursor = page.next_after.map(cursor);
        if self.review_selection_binding(session, request)? != binding
            || triggers.progress(&binding.recipient)? != trigger_progress
            || instructions.progress(&binding.recipient)? != decision_progress
        {
            return Err(unavailable());
        }
        let result = SupervisorReviewSelectionPage {
            request: request.clone(),
            recipient: binding.recipient,
            trigger_progress,
            decision_progress,
            entries,
            next_cursor,
            coverage: page.coverage,
            read_only: true,
            execution_available: false,
        };
        bound_output(&result)?;
        Ok(result)
    }
}
fn bound_output(value: &impl Serialize) -> Result<()> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_add(bytes.len())
                .filter(|n| *n <= OUTPUT_LIMIT)
                .ok_or_else(|| std::io::Error::other("Supervisor review page exceeds bound"))?;
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Count(0), value).map_err(persist)
}
fn unavailable() -> Error {
    Error::Permission("Review triggers could not be verified for the current plan. Refresh the plan and trigger list.".into())
}
fn persist(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
#[cfg(test)]
#[path = "supervisor_review_selection_tests.rs"]
mod tests;
