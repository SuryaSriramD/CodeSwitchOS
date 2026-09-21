use crate::model::*;
use crate::{Error, Result};
use chrono::Utc;
use uuid::Uuid;

fn id() -> String {
    Uuid::new_v4().to_string()
}
fn now() -> String {
    Utc::now().to_rfc3339()
}

fn event(
    state: &mut AppSnapshot,
    actor: &Agent,
    kind: EvidenceKind,
    title: &str,
    detail: impl Into<String>,
) -> EvidenceEvent {
    scoped_event(state, actor, kind, title, detail, false)
}

fn required_event(
    state: &mut AppSnapshot,
    actor: &Agent,
    kind: EvidenceKind,
    title: &str,
    detail: impl Into<String>,
) -> EvidenceEvent {
    scoped_event(state, actor, kind, title, detail, true)
}

fn scoped_event(
    state: &mut AppSnapshot,
    actor: &Agent,
    kind: EvidenceKind,
    title: &str,
    detail: impl Into<String>,
    required_context: bool,
) -> EvidenceEvent {
    let event = EvidenceEvent {
        id: id(),
        sequence: state.events.last().map_or(1, |event| event.sequence + 1),
        timestamp: now(),
        actor_id: actor.id.clone(),
        actor_name: actor.name.clone(),
        kind,
        title: title.into(),
        detail: detail.into(),
        simulation: true,
        team_id: state.team.as_ref().map(|team| team.id.clone()),
        conversation_id: state
            .team
            .as_ref()
            .map(|team| format!("simulation:{}", team.id)),
        source_revision: Some(state.revision + 1),
        required_context,
    };
    state.events.push(event.clone());
    event
}

fn system() -> Agent {
    Agent {
        id: "core".into(),
        name: "Coordination core".into(),
        role: AgentRole::Supervisor,
        provider: Provider::Codex,
        status: AgentStatus::Idle,
        generation: 0,
        assignment_id: None,
        current_task: String::new(),
        context_watermark: 0,
    }
}

fn agent(name: &str, role: AgentRole, provider: Provider) -> Agent {
    Agent {
        id: id(),
        name: name.into(),
        role,
        provider,
        status: AgentStatus::Idle,
        generation: 1,
        assignment_id: None,
        current_task: "Waiting for an approved plan".into(),
        context_watermark: 0,
    }
}

fn require_user(actor: &Actor) -> Result<()> {
    if *actor == Actor::User {
        Ok(())
    } else {
        Err(Error::Permission("This operation requires the user".into()))
    }
}

/// Validate provider-originated commands before dispatch. Generation must never be inferred from text.
pub fn validate_supervisor(state: &AppSnapshot, actor: &Actor) -> Result<()> {
    let team = state
        .team
        .as_ref()
        .ok_or_else(|| Error::InvalidState("No team exists".into()))?;
    match actor {
        Actor::Supervisor {
            team_id,
            generation,
        } if *team_id == team.id
            && *generation == team.supervisor.generation
            && team.status != TeamStatus::Stopped =>
        {
            Ok(())
        }
        _ => Err(Error::Permission("Stale or unauthorized supervisor".into())),
    }
}

/// Computes a candidate state; callers must commit it before publishing or acknowledging it.
/// This lane deliberately produces simulated evidence, never real process or artifact claims.
pub fn transition(previous: &AppSnapshot, command: &Command) -> Result<AppSnapshot> {
    if command.command_id.trim().is_empty() || command.command_id.len() > 128 {
        return Err(Error::InvalidInput(
            "A bounded command identity is required".into(),
        ));
    }
    if previous.revision != command.expected_revision {
        return Err(Error::StaleRevision {
            expected: command.expected_revision,
            actual: previous.revision,
        });
    }
    require_user(&command.actor)?;
    let mut next = previous.clone();
    match &command.operation {
        Operation::CreateProject { name, root_path } => {
            if next.project.is_some() {
                return Err(Error::InvalidState(
                    "A project is already open; use Projects to switch directories".into(),
                ));
            }
            let name = name.trim();
            if name.is_empty() || name.len() > 200 {
                return Err(Error::InvalidInput(
                    "Project name must be between 1 and 200 bytes".into(),
                ));
            }
            let path = std::fs::canonicalize(root_path)
                .map_err(|_| Error::InvalidInput("Choose an existing project directory".into()))?;
            if !path.is_dir() {
                return Err(Error::InvalidInput(
                    "The project root must be a directory".into(),
                ));
            }
            next.project = Some(Project {
                id: id(),
                name: name.into(),
                root_path: path.to_string_lossy().into(),
                created_at: now(),
            });
            event(&mut next, &system(), EvidenceKind::System, "Project registered", "The original directory is untouched. Simulation uses no provider inference or repository writes.");
        }
        Operation::ProposeDemoPlan {
            objective,
            supervisor_provider,
            worker_providers,
        } => {
            if next.project.is_none() {
                return Err(Error::InvalidState("Open a project first".into()));
            }
            let objective = objective.trim();
            if objective.is_empty() || objective.len() > 12_000 {
                return Err(Error::InvalidInput(
                    "Objective must be between 1 and 12,000 bytes".into(),
                ));
            }
            if next
                .team
                .as_ref()
                .is_some_and(|team| matches!(team.status, TeamStatus::Running | TeamStatus::Paused))
            {
                return Err(Error::InvalidState(
                    "Stop or finish the current team before proposing a new plan".into(),
                ));
            }
            let mut supervisor = agent("Supervisor", AgentRole::Supervisor, *supervisor_provider);
            supervisor.status = AgentStatus::Planning;
            supervisor.current_task = "Proposing two bounded assignments for review".into();
            let workers = vec![
                agent("Worker A", AgentRole::Worker, worker_providers[0]),
                agent("Worker B", AgentRole::Worker, worker_providers[1]),
            ];
            // Draft identities become approved, stable assignment identities only at user confirmation.
            let backend = Assignment {
                id: id(),
                title: "Define and implement the service contract".into(),
                scope: vec!["service/".into()],
                acceptance_checks: vec![
                    "Contract fixtures pass".into(),
                    "Required interface is documented".into(),
                ],
                depends_on: vec![],
                worker_id: workers[0].id.clone(),
            };
            let frontend = Assignment {
                id: id(),
                title: "Implement the interface using the approved contract".into(),
                scope: vec!["ui/".into()],
                acceptance_checks: vec![
                    "Interface behavior matches the contract".into(),
                    "Combined workflow checks pass".into(),
                ],
                depends_on: vec![backend.id.clone()],
                worker_id: workers[1].id.clone(),
            };
            next.team = Some(TeamSession {
                id: id(),
                status: TeamStatus::Draft,
                objective: objective.into(),
                supervisor: supervisor.clone(),
                workers,
                plan: Plan {
                    revision: previous.revision + 1,
                    status: PlanStatus::Draft,
                    assignments: vec![backend, frontend],
                },
                simulation_step: 0,
            });
            next.deliveries.clear();
            event(&mut next, &supervisor, EvidenceKind::Declared, "Simulated plan ready for review", "A deterministic fixture proposed service and interface assignments. No model analyzed the objective. Confirming authorizes simulation only.");
        }
        Operation::ConfirmPlan => {
            let team = next
                .team
                .as_mut()
                .ok_or_else(|| Error::InvalidState("No plan to approve".into()))?;
            if team.status != TeamStatus::Draft || team.plan.status != PlanStatus::Draft {
                return Err(Error::InvalidState(
                    "Only a draft plan can be confirmed".into(),
                ));
            }
            team.plan.status = PlanStatus::Approved;
            team.status = TeamStatus::Running;
            team.supervisor.status = AgentStatus::Working;
            team.supervisor.current_task = "Collecting progress for the approved plan".into();
            for worker in &mut team.workers {
                let assignment = team
                    .plan
                    .assignments
                    .iter()
                    .find(|a| a.worker_id == worker.id)
                    .ok_or_else(|| Error::InvalidState("Missing worker assignment".into()))?;
                worker.assignment_id = Some(assignment.id.clone());
                worker.status = AgentStatus::Working;
                worker.current_task = assignment.title.clone();
            }
            event(&mut next, &system(), EvidenceKind::System, "Plan approved for simulation", "The exact draft revision is confirmed. Both simulated workers can progress; real execution remains unavailable.");
        }
        Operation::AdvanceSimulation => advance(&mut next)?,
        Operation::StopTeam => {
            let team = next
                .team
                .as_mut()
                .ok_or_else(|| Error::InvalidState("No team to stop".into()))?;
            if team.status == TeamStatus::Stopped {
                return Err(Error::InvalidState("The team is already stopped".into()));
            }
            team.status = TeamStatus::Stopped;
            team.supervisor.generation += 1;
            team.supervisor.status = AgentStatus::Stopped;
            for worker in &mut team.workers {
                worker.generation += 1;
                worker.status = AgentStatus::Stopped;
            }
            event(&mut next, &system(), EvidenceKind::System, "Team stopped and fenced", "Supervisor and worker generations were advanced. This simulation has no native descendants; native process-tree stop remains a separate qualification gate.");
        }
        Operation::RestartSupervisor => {
            let team = next
                .team
                .as_mut()
                .ok_or_else(|| Error::InvalidState("No supervisor to recover".into()))?;
            if !matches!(team.status, TeamStatus::Running | TeamStatus::Paused) {
                return Err(Error::InvalidState(
                    "Recover a supervisor only while a team is active".into(),
                ));
            }
            team.supervisor.generation += 1;
            team.supervisor.status = AgentStatus::Working;
            team.supervisor.context_watermark =
                next.events.last().map_or(0, |event| event.sequence);
            team.supervisor.current_task = "Recovered from committed plan and evidence".into();
            team.status = TeamStatus::Running;
            event(&mut next, &system(), EvidenceKind::System, "Supervisor recovered", "Old command authority is fenced. Existing worker state is preserved; no uncertain instruction was replayed.");
        }
    }
    next.revision += 1;
    Ok(next)
}

fn advance(state: &mut AppSnapshot) -> Result<()> {
    let mut team = state
        .team
        .clone()
        .ok_or_else(|| Error::InvalidState("No team exists".into()))?;
    if team.status != TeamStatus::Running || team.plan.status != PlanStatus::Approved {
        return Err(Error::InvalidState(
            "Approve a plan before advancing its simulation".into(),
        ));
    }
    match team.simulation_step {
        0 => {
            event(
                state,
                &team.workers[0],
                EvidenceKind::Declared,
                "Worker A starts contract work",
                "Simulated intent: define the service interface and contract fixtures.",
            );
            event(state, &team.workers[1], EvidenceKind::Declared, "Worker B starts interface work", "Simulated intent: build the independent interface scaffold while awaiting the required service contract.");
        }
        1 => {
            let report = required_event(state, &team.workers[0], EvidenceKind::Observed, "Contract update published", "Fixture artifact contract-v2 adds an explicit authentication error. It has not been materialized in another workspace.");
            team.workers[1].status = AgentStatus::Blocked;
            team.workers[1].current_task =
                "Required contract changed; awaiting an exact-version refresh".into();
            for target in [&team.supervisor, &team.workers[1]] {
                state.deliveries.push(PeerUpdateDelivery { id: id(), source_agent_id: team.workers[0].id.clone(), target_agent_id: target.id.clone(), source_event_id: report.id.clone(), watermark: report.sequence, status: DeliveryStatus::Queued, summary: "Contract-v2 requires authentication error handling. Context delivery does not install code.".into() });
            }
            required_event(state, &system(), EvidenceKind::System, "Required dependency marked stale", "The simulated consumer is blocked immediately, without waiting for a supervisor turn.");
        }
        2 => {
            for receipt in &mut state.deliveries {
                if receipt.status == DeliveryStatus::Queued {
                    receipt.status = DeliveryStatus::Included;
                    if receipt.target_agent_id == team.supervisor.id {
                        team.supervisor.context_watermark =
                            team.supervisor.context_watermark.max(receipt.watermark);
                    }
                    if receipt.target_agent_id == team.workers[1].id {
                        team.workers[1].context_watermark =
                            team.workers[1].context_watermark.max(receipt.watermark);
                    }
                }
            }
            event(state, &team.supervisor, EvidenceKind::Declared, "Supervisor requests a bounded refresh", "Simulated instruction: consume contract-v2 at the next safe boundary, then update the interface within its approved assignment.");
        }
        3 => {
            for receipt in &mut state.deliveries {
                if receipt.status == DeliveryStatus::Included {
                    receipt.status = DeliveryStatus::Acknowledged;
                }
            }
            team.workers[1].status = AgentStatus::Working;
            team.workers[1].current_task = "Applying the fixture contract update".into();
            required_event(state, &team.workers[1], EvidenceKind::Observed, "Simulated artifact consumption completed", "The fixture consumer now references contract-v2. No files were copied: native artifact materialization is not yet implemented. Receipt acknowledgment is not proof of understanding.");
        }
        4 => {
            for worker in &mut team.workers {
                worker.status = AgentStatus::Completed;
                worker.current_task = "Simulation result collected".into();
            }
            event(state, &system(), EvidenceKind::Validated, "Simulated combined checks passed", "Only deterministic fixture assertions ran. These are not tests of generated code or native runtime behavior.");
            // The final fixture summary receives this bounded evidence snapshot.
            team.supervisor.context_watermark =
                state.events.last().map_or(0, |event| event.sequence);
            event(state, &team.supervisor, EvidenceKind::Declared, "Simulation complete", "The plan, evidence and context receipts are ready for replay. No repository changes or integration candidate were produced.");
            team.status = TeamStatus::Completed;
            team.supervisor.status = AgentStatus::Completed;
            team.supervisor.current_task = "Collected both simulated results".into();
        }
        _ => {
            return Err(Error::InvalidState(
                "The simulation has no additional steps".into(),
            ))
        }
    }
    team.simulation_step += 1;
    state.team = Some(team);
    Ok(())
}
