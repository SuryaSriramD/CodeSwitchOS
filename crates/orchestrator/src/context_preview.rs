//! Read-only preview over the existing simulation project. Real execution must assemble
//! the same compiler input from its approved run bindings and authorized retrieval.
use crate::{
    context::{
        self, ContextAuthority, ContextBinding, ContextEvidence, ContextInput, ContextOptions,
        ContextPackage, ContextParticipant,
    },
    service::CoordinatorService,
    AgentRole, Error, Result,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPreviewRequest {
    pub recipient_id: String,
    pub expected_revision: u64,
    pub max_bytes: usize,
    pub excluded_event_ids: BTreeSet<String>,
}

impl CoordinatorService {
    pub fn preview_context(&self, request: &ContextPreviewRequest) -> Result<ContextPackage> {
        let snapshot = self.snapshot()?;
        if snapshot.revision != request.expected_revision {
            return Err(Error::StaleRevision {
                expected: request.expected_revision,
                actual: snapshot.revision,
            });
        }
        let project = snapshot.project.as_ref().ok_or_else(|| {
            Error::InvalidState("Open a project before previewing context".into())
        })?;
        let team = snapshot.team.as_ref().ok_or_else(|| {
            Error::InvalidState("Create a team plan before previewing context".into())
        })?;
        let agents: Vec<_> = std::iter::once(&team.supervisor)
            .chain(team.workers.iter())
            .collect();
        let recipient = agents
            .iter()
            .find(|agent| agent.id == request.recipient_id)
            .ok_or_else(|| {
                Error::InvalidInput("Context recipient does not belong to this team".into())
            })?;
        let conversation_id = format!("simulation:{}", team.id);
        ensure_delivery_provenance(&snapshot, &team.id, &conversation_id)?;
        let routed: BTreeSet<_> = snapshot
            .deliveries
            .iter()
            .filter(|delivery| delivery.target_agent_id == recipient.id)
            .map(|delivery| delivery.source_event_id.as_str())
            .collect();
        let evidence: Vec<_> = snapshot
            .events
            .iter()
            .filter(|event| {
                event.team_id.as_deref() == Some(&team.id)
                    && event.conversation_id.as_deref() == Some(&conversation_id)
                    && event.source_revision.is_some()
                    && (recipient.role == AgentRole::Supervisor
                        || event.actor_id == recipient.id
                        || event.actor_id == team.supervisor.id
                        || event.actor_id == "core"
                        || event.required_context
                        || routed.contains(event.id.as_str()))
            })
            .map(|event| ContextEvidence {
                event_id: event.id.clone(),
                project_id: project.id.clone(),
                conversation_id: event
                    .conversation_id
                    .clone()
                    .expect("filtered source conversation"),
                actor_id: event.actor_id.clone(),
                sequence: event.sequence,
                source_revision: event.source_revision.expect("filtered source revision"),
                kind: event.kind,
                title: event.title.clone(),
                detail: event.detail.clone(),
                simulation: event.simulation,
                required: event.required_context,
                priority: u8::from(routed.contains(event.id.as_str())),
            })
            .collect();
        let assignments: Vec<_> = team
            .plan
            .assignments
            .iter()
            .filter(|assignment| {
                recipient.role == AgentRole::Supervisor || assignment.worker_id == recipient.id
            })
            .cloned()
            .collect();
        let scope = assignments
            .iter()
            .flat_map(|assignment| assignment.scope.clone())
            .collect();
        let input = ContextInput {
            binding: ContextBinding {
                phase: context::ContextPhase::Simulation,
                project_id: project.id.clone(), conversation_id: conversation_id.clone(), team_id: team.id.clone(),
                recipient_id: recipient.id.clone(), assignment_id: recipient.assignment_id.clone(),
                supervisor_generation: team.supervisor.generation,
                assignment_generation: recipient.assignment_id.as_ref().map(|_| recipient.generation),
                account_binding_id: None, account_generation: None, workspace_id: None, workspace_generation: None,
                policy_revision: 0, approved_plan_revision: if team.plan.status == crate::PlanStatus::Approved { team.plan.revision } else { 0 },
                source_revision: snapshot.revision, evidence_watermark: snapshot.events.last().map_or(0, |event| event.sequence), simulation: true,
            },
            authority: ContextAuthority {
                objective: team.objective.clone(), scope,
                constraints: vec!["Simulation only; native execution and repository changes are unavailable.".into(),
                    "Supervisor instructions cannot approve their own plan, broaden permissions, or grant spending.".into(),
                    "Current status and received watermarks in the roster are retained even when optional evidence is omitted.".into(),
                    "Older records without original team/conversation provenance are omitted; they are not relabeled as current-conversation evidence.".into()],
                denials: vec!["No provider inference, shell, repository writes, or main-checkout application from this preview.".into()],
                skill_pins: vec![], artifact_pins: vec![], assignments,
            },
            roster: agents.into_iter().map(|agent| ContextParticipant {
                agent_id: agent.id.clone(), parent_agent_id: (agent.role == AgentRole::Worker).then(|| team.supervisor.id.clone()),
                assignment_id: agent.assignment_id.clone(), generation: agent.generation,
                status: format!("{:?}", agent.status).to_lowercase(), declared_task: agent.current_task.clone(),
                last_received_watermark: agent.context_watermark, observation_coverage: "simulation".into(),
            }).collect(),
            authorized_conversation_ids: BTreeSet::from([conversation_id]),
            authorized_event_ids: evidence.iter().map(|event| event.event_id.clone()).collect(), evidence,
        };
        context::compile(
            input,
            &ContextOptions {
                max_bytes: request.max_bytes,
                excluded_event_ids: request.excluded_event_ids.clone(),
            },
        )
    }
}

fn ensure_delivery_provenance(
    snapshot: &crate::AppSnapshot,
    team_id: &str,
    conversation_id: &str,
) -> Result<()> {
    // A migration gap cannot silently remove a required dependency from live context.
    if snapshot.deliveries.iter().any(|delivery| {
        !snapshot.events.iter().any(|event| {
            event.id == delivery.source_event_id
                && event.team_id.as_deref() == Some(team_id)
                && event.conversation_id.as_deref() == Some(conversation_id)
                && event.source_revision.is_some()
        })
    }) {
        return Err(Error::InvalidState("This team has older dependency evidence without source provenance. Start a new simulation to preview scoped context; existing history is preserved.".into()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{coordinator, Actor, AppSnapshot, Command, Operation, Provider};

    #[test]
    fn legacy_dependency_receipts_cannot_silently_lose_their_source_context() {
        let directory = tempfile::tempdir().unwrap();
        let mut snapshot = AppSnapshot::default();
        for operation in [
            Operation::CreateProject {
                name: "Fixture".into(),
                root_path: directory.path().to_string_lossy().into_owned(),
            },
            Operation::ProposeDemoPlan {
                objective: "Fixture objective".into(),
                supervisor_provider: Provider::Claude,
                worker_providers: [Provider::Claude, Provider::Codex],
            },
            Operation::ConfirmPlan,
            Operation::AdvanceSimulation,
            Operation::AdvanceSimulation,
        ] {
            snapshot = coordinator::transition(
                &snapshot,
                &Command {
                    command_id: uuid::Uuid::new_v4().to_string(),
                    expected_revision: snapshot.revision,
                    actor: Actor::User,
                    operation,
                },
            )
            .unwrap();
        }
        let team = snapshot.team.as_ref().unwrap().id.clone();
        let conversation = format!("simulation:{team}");
        ensure_delivery_provenance(&snapshot, &team, &conversation).unwrap();
        let source_id = snapshot.deliveries[0].source_event_id.clone();
        snapshot
            .events
            .iter_mut()
            .find(|event| event.id == source_id)
            .unwrap()
            .source_revision = None;
        assert!(matches!(
            ensure_delivery_provenance(&snapshot, &team, &conversation),
            Err(Error::InvalidState(_))
        ));
        assert!(snapshot.events.iter().any(|event| event.id == source_id));
        assert_eq!(snapshot.deliveries.len(), 2);
    }
}
