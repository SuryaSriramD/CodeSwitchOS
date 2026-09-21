//! Durable production team plans. Approval is exact user consent to assignment metadata;
//! it is never a process, shell, spending, workspace, or provider permission.
//! Commands and actor inputs are Rust-only and must be built by the trusted broker.
use crate::{
    execution::{
        CoreSession, ExecutionAuthority, RunBindings, SupervisorRunBindings, SupervisorRunPhase,
    },
    Error, Result,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{redact_text, CommitInventory, NewEvent, ProjectionGuard, Store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use uuid::Uuid;

const EXECUTION_KEY: &str = "execution.authority.v1";
const MAX_RECORD_BYTES: usize = 1024 * 1024;
const MAX_ASSIGNMENT_HISTORY: usize = 256;

pub fn projection_key(team_id: Uuid) -> String {
    format!("plans.team.v1.{team_id}")
}

/// Never obtain this authority from renderer JSON, provider tool arguments, or evidence prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlanActor {
    User,
    Supervisor {
        supervisor_id: Uuid,
        generation: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum RecordedPlanActor {
    User,
    Supervisor {
        supervisor_id: Uuid,
        generation: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanProvenance {
    pub actor: RecordedPlanActor,
    pub core_instance: Uuid,
    pub core_generation: u64,
    pub redacted: bool,
}

/// These bounded strings are plan metadata, not executable commands or permission scopes.
/// IDs are generated/selected by the broker and are stable across draft revisions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentProposal {
    pub id: Uuid,
    pub worker_id: Uuid,
    pub provider: ProviderKind,
    pub title: String,
    pub scope: Vec<String>,
    pub deliverables: Vec<String>,
    pub acceptance_checks: Vec<String>,
    pub depends_on: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedAssignment {
    pub id: Uuid,
    pub generation: u64,
    pub worker_id: Uuid,
    pub provider: ProviderKind,
    pub title: String,
    pub scope: Vec<String>,
    pub deliverables: Vec<String>,
    pub acceptance_checks: Vec<String>,
    pub depends_on: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DraftTeamPlan {
    pub revision: u64,
    pub content_hash: String,
    pub assignments: Vec<ApprovedAssignment>,
    pub proposed_by: PlanProvenance,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovedTeamPlan {
    /// The exact approved draft revision, not the projection revision.
    pub revision: u64,
    pub content_hash: String,
    pub assignments: Vec<ApprovedAssignment>,
    pub approved_by: PlanProvenance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TeamPlanStatus {
    Empty,
    Draft,
    Approved,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TeamPlanSnapshot {
    pub revision: u64,
    pub team_id: Uuid,
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub supervisor_id: Uuid,
    pub supervisor_provider: ProviderKind,
    pub supervisor_generation: u64,
    pub objective_revision: u64,
    pub objective: String,
    /// Monotonic even when the current draft is withdrawn.
    pub draft_revision: u64,
    pub status: TeamPlanStatus,
    pub draft: Option<DraftTeamPlan>,
    pub approved: Option<ApprovedTeamPlan>,
    /// Retains last generations to fence removed assignments if their IDs are reused.
    pub assignment_history: BTreeMap<Uuid, ApprovedAssignment>,
    pub last_change: PlanProvenance,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub team_id: Uuid,
    pub actor: PlanActor,
    pub operation: PlanOperation,
}

#[derive(Debug, Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlanOperation {
    Register {
        project_id: Uuid,
        conversation_id: Uuid,
        supervisor_id: Uuid,
        supervisor_provider: ProviderKind,
        objective: String,
    },
    Propose {
        expected_draft_revision: u64,
        assignments: Vec<AssignmentProposal>,
    },
    Approve {
        draft_revision: u64,
        content_hash: String,
    },
    UpdateObjective {
        objective: String,
    },
    ReplaceSupervisor {
        supervisor_id: Uuid,
        provider: ProviderKind,
    },
    Stop,
}

/// Historical bookkeeping only; reread current authority before every admission.
#[derive(Debug, Clone)]
pub struct PlanReceipt {
    pub snapshot: TeamPlanSnapshot,
    pub duplicate: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StoredPlan {
    snapshot: TeamPlanSnapshot,
    command_digest: String,
}

pub struct PlanRegistry<'a> {
    store: &'a Store,
}
impl<'a> PlanRegistry<'a> {
    pub fn new(store: &'a Store) -> Self {
        Self { store }
    }

    pub fn snapshot(&self, team_id: Uuid) -> Result<Option<TeamPlanSnapshot>> {
        let Some(projection) = self
            .store
            .load_projection(&projection_key(team_id))
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredPlan = serde_json::from_value(projection.value).map_err(persistence)?;
        if stored.snapshot.revision != projection.revision || stored.snapshot.team_id != team_id {
            return Err(Error::Persistence(
                "Team plan projection identity is inconsistent".into(),
            ));
        }
        validate_stored(&stored.snapshot)?;
        Ok(Some(stored.snapshot))
    }

    /// Opt-in immutable latest-head authentication for bounded current readers.
    /// Callers retain their original dispatch gate across use and revalidation.
    pub(crate) fn authenticated_snapshot(&self, team_id: Uuid) -> Result<Option<TeamPlanSnapshot>> {
        let snapshot = self.snapshot(team_id)?;
        self.authenticate_current(team_id, snapshot.as_ref())?;
        Ok(snapshot)
    }

    pub fn execute(&self, session: &CoreSession, command: &PlanCommand) -> Result<PlanReceipt> {
        self.execute_with_guards(session, command, &[])
    }

    /// Additional trusted broker bindings are checked atomically with the plan commit.
    /// Historical receipts never bypass a changed project/selection binding.
    pub fn execute_with_guards(
        &self,
        session: &CoreSession,
        command: &PlanCommand,
        guards: &[ProjectionGuard],
    ) -> Result<PlanReceipt> {
        self.check_broker_guards(guards)?;
        let result = self.execute_guarded(session, command, guards);
        self.check_broker_guards(guards)?;
        result
    }

    fn check_broker_guards(&self, guards: &[ProjectionGuard]) -> Result<()> {
        for guard in guards {
            let actual = self
                .store
                .load_projection(&guard.key)
                .map_err(persistence)?
                .map_or(0, |p| p.revision);
            if actual != guard.expected_revision {
                return Err(Error::StaleRevision {
                    expected: guard.expected_revision,
                    actual,
                });
            }
        }
        Ok(())
    }

    fn execute_guarded(
        &self,
        session: &CoreSession,
        command: &PlanCommand,
        broker_guards: &[ProjectionGuard],
    ) -> Result<PlanReceipt> {
        validate_command(command)?;
        self.core_revision(session)?;
        let current = self.snapshot(command.team_id)?;
        authorize(command, current.as_ref())?;
        let digest = digest(&(session.instance(), session.generation(), command))?;
        if let Some(receipt) = self.receipt(command, &digest)? {
            self.current_actor(session, command)?;
            return Ok(receipt);
        }
        // Keep fresh source authentication and the final inventory commit under
        // the same existing cross-Store dispatch gate. Reads do not reacquire it.
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        let execution_revision = self.core_revision(session)?;
        self.check_broker_guards(broker_guards)?;
        let current = self.snapshot(command.team_id)?;
        authorize(command, current.as_ref())?;
        // A concurrent exact commit may have won before this gate was acquired.
        // Recover its original receipt, including unmapped legacy receipts.
        if let Some(receipt) = self.receipt(command, &digest)? {
            self.current_actor(session, command)?;
            return Ok(receipt);
        }
        self.authenticate_current(command.team_id, current.as_ref())?;
        let transitioned = (|| {
            let actual = current.as_ref().map_or(0, |s| s.revision);
            if actual != command.expected_revision {
                return Err(Error::StaleRevision {
                    expected: command.expected_revision,
                    actual,
                });
            }
            transition(current, session, command)
        })();
        let next = match transitioned {
            Ok(next) => next,
            Err(error) => return self.raced_receipt(session, command, &digest, error),
        };
        let value = serde_json::to_value(StoredPlan {
            snapshot: next.clone(),
            command_digest: digest.clone(),
        })
        .map_err(persistence)?;
        if serde_json::to_vec(&value).map_err(persistence)?.len() > MAX_RECORD_BYTES {
            return Err(invalid("Team plan record exceeds its storage bound"));
        }
        let event = NewEvent::new(
            next.project_id.to_string(),
            "teamPlanChanged",
            event_payload(
                &next,
                &command.command_id,
                operation_name(&command.operation),
            ),
        );
        let mut guards = broker_guards.to_vec();
        guards.push(ProjectionGuard {
            key: EXECUTION_KEY.into(),
            expected_revision: execution_revision,
        });
        let inventory = CommitInventory::project(&next.project_id.to_string(), 1);
        match self.store.commit_with_inventory_with_dispatch(
            &gate,
            &projection_key(command.team_id),
            command.expected_revision,
            &command.command_id,
            &value,
            &[event],
            &[],
            &guards,
            &inventory,
        ) {
            Ok(result) => {
                self.core_revision(session)?;
                Ok(PlanReceipt {
                    snapshot: next,
                    duplicate: result.duplicate,
                })
            }
            Err(error) => self.raced_receipt(session, command, &digest, storage_error(error)),
        }
    }

    /// Check the current production team and return a revision guard for the admission commit.
    /// The caller must also atomically check core, account, policy, budget, and other authority.
    pub fn validate_supervisor_binding(
        &self,
        binding: &SupervisorRunBindings,
    ) -> Result<ProjectionGuard> {
        let snapshot = self.required(binding.team_id)?;
        if snapshot.project_id != binding.project_id
            || snapshot.conversation_id != binding.conversation_id
            || snapshot.supervisor_id != binding.supervisor_id
            || snapshot.supervisor_generation != binding.supervisor_generation
            || snapshot.supervisor_provider != binding.connection.provider
            || snapshot.status == TeamPlanStatus::Stopped
        {
            return Err(denied("Supervisor does not match current team authority"));
        }
        match binding.phase {
            SupervisorRunPhase::Planning {
                objective_revision,
                draft_revision,
            } => {
                if !matches!(
                    snapshot.status,
                    TeamPlanStatus::Empty | TeamPlanStatus::Draft
                ) || objective_revision != snapshot.objective_revision
                    || draft_revision != snapshot.draft_revision
                {
                    return Err(denied("Supervisor planning revision is no longer current"));
                }
            }
            SupervisorRunPhase::Review {
                approved_plan_revision,
            } => {
                if snapshot.status != TeamPlanStatus::Approved
                    || snapshot
                        .approved
                        .as_ref()
                        .is_none_or(|p| p.revision != approved_plan_revision)
                {
                    return Err(denied(
                        "Supervisor review requires the current approved plan",
                    ));
                }
            }
        }
        Ok(ProjectionGuard {
            key: projection_key(snapshot.team_id),
            expected_revision: snapshot.revision,
        })
    }

    /// Metadata validation for a new worker admission, not permission to execute.
    pub fn validate_worker_binding(
        &self,
        project_id: Uuid,
        conversation_id: Uuid,
        binding: &RunBindings,
    ) -> Result<ProjectionGuard> {
        let supervisor = binding
            .supervisor
            .as_ref()
            .ok_or_else(|| denied("Worker requires a supervisor team binding"))?;
        let snapshot = self.required(supervisor.team_id)?;
        let approved = snapshot
            .approved
            .as_ref()
            .filter(|_| snapshot.status == TeamPlanStatus::Approved)
            .ok_or_else(|| denied("Worker requires a current user-approved plan"))?;
        let assignment = approved
            .assignments
            .iter()
            .find(|a| a.id == binding.assignment_id)
            .ok_or_else(|| denied("Assignment is absent from the current approved plan"))?;
        if snapshot.project_id != project_id
            || snapshot.conversation_id != conversation_id
            || snapshot.supervisor_generation != supervisor.generation
            || approved.revision != supervisor.approved_plan_revision
            || assignment.generation != binding.assignment_generation
            || assignment.provider != binding.connection.provider
        {
            return Err(denied(
                "Worker plan, assignment, provider or supervisor generation is stale",
            ));
        }
        Ok(ProjectionGuard {
            key: projection_key(snapshot.team_id),
            expected_revision: snapshot.revision,
        })
    }

    fn required(&self, team_id: Uuid) -> Result<TeamPlanSnapshot> {
        self.snapshot(team_id)?
            .ok_or_else(|| denied("Production team is not registered"))
    }
    fn core_revision(&self, session: &CoreSession) -> Result<u64> {
        let execution = ExecutionAuthority::new(self.store).snapshot()?;
        if execution.core_instance != Some(session.instance())
            || execution.core_generation != session.generation()
        {
            return Err(denied("Core session is fenced; refresh durable authority"));
        }
        Ok(execution.revision)
    }
    fn current_actor(&self, session: &CoreSession, command: &PlanCommand) -> Result<()> {
        self.core_revision(session)?;
        authorize(command, self.snapshot(command.team_id)?.as_ref())
    }
    // Only fresh writes require current-head proof. Historical exact retries
    // retain their existing actor/core/broker checks and never backfill inventory.
    fn authenticate_current(&self, team: Uuid, current: Option<&TeamPlanSnapshot>) -> Result<()> {
        let key = projection_key(team);
        let latest = self.store.latest_command_id(&key).map_err(persistence)?;
        let Some(current) = current else {
            return if latest.is_none() {
                Ok(())
            } else {
                Err(source_error())
            };
        };
        let command = latest.ok_or_else(source_error)?;
        let evidence = self
            .store
            .load_command_evidence(&key, &command)
            .map_err(persistence)?
            .ok_or_else(source_error)?;
        let projection = self
            .store
            .load_projection(&key)
            .map_err(persistence)?
            .ok_or_else(source_error)?;
        let stored: StoredPlan =
            serde_json::from_value(evidence.projection.clone()).map_err(persistence)?;
        let event = evidence.events.first().ok_or_else(source_error)?;
        let operation = event
            .payload
            .get("operation")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(source_error)?;
        if !matches!(
            operation,
            "register" | "propose" | "approve" | "updateObjective" | "replaceSupervisor" | "stop"
        ) || stored.snapshot != *current
            || projection.revision != current.revision
            || projection.value != evidence.projection
            || evidence.result.revision != current.revision
            || evidence.events.len() != 1
            || event.project_id != current.project_id.to_string()
            || event.kind != "teamPlanChanged"
            || event.sequence == 0
            || Uuid::parse_str(&event.id).is_err()
            || event.payload != event_payload(current, &command, operation)
        {
            return Err(source_error());
        }
        Ok(())
    }
    fn receipt(&self, command: &PlanCommand, digest: &str) -> Result<Option<PlanReceipt>> {
        let Some(value) = self
            .store
            .load_command_projection(&projection_key(command.team_id), &command.command_id)
            .map_err(persistence)?
        else {
            return Ok(None);
        };
        let stored: StoredPlan = serde_json::from_value(value).map_err(persistence)?;
        validate_stored(&stored.snapshot)?;
        if stored.snapshot.team_id != command.team_id {
            return Err(Error::Persistence(
                "Plan receipt identity is inconsistent".into(),
            ));
        }
        if stored.command_digest != digest {
            return Err(invalid(
                "Command identity was already used for different plan data",
            ));
        }
        Ok(Some(PlanReceipt {
            snapshot: stored.snapshot,
            duplicate: true,
        }))
    }
    fn raced_receipt(
        &self,
        session: &CoreSession,
        command: &PlanCommand,
        digest: &str,
        error: Error,
    ) -> Result<PlanReceipt> {
        self.current_actor(session, command)?;
        self.receipt(command, digest)?.ok_or(error)
    }
}

fn source_error() -> Error {
    Error::Persistence("Original team plan receipt is missing or inconsistent".into())
}
// Same exact event value for new commits and original-source authentication.
// No command, projection or event payload is extended with inventory metadata.
fn event_payload(next: &TeamPlanSnapshot, command_id: &str, operation: &str) -> serde_json::Value {
    serde_json::json!({
        "teamId": next.team_id, "conversationId":next.conversation_id, "revision":next.revision,
        "commandId": command_id,
        "operation": operation, "status":next.status,
        "supervisorId":next.supervisor_id, "supervisorGeneration":next.supervisor_generation,
        "objectiveRevision":next.objective_revision, "draftRevision":next.draft_revision,
        "draftHash":next.draft.as_ref().map(|p| &p.content_hash),
        "approvedPlanRevision":next.approved.as_ref().map(|p| p.revision),
        "assignmentGenerations":next.draft.as_ref().map(|p| p.assignments.iter().map(|a| (a.id,a.generation)).collect::<Vec<_>>()),
        "provenance":next.last_change, "evidenceKind":"observed", "assignmentEvidenceKind":"declared", "simulation":false,
        "executionEligible":false
    })
}

fn transition(
    current: Option<TeamPlanSnapshot>,
    session: &CoreSession,
    command: &PlanCommand,
) -> Result<TeamPlanSnapshot> {
    let mut provenance = PlanProvenance {
        actor: match command.actor {
            PlanActor::User => RecordedPlanActor::User,
            PlanActor::Supervisor {
                supervisor_id,
                generation,
            } => RecordedPlanActor::Supervisor {
                supervisor_id,
                generation,
            },
        },
        core_instance: session.instance(),
        core_generation: session.generation(),
        redacted: false,
    };
    let mut next = if let PlanOperation::Register {
        project_id,
        conversation_id,
        supervisor_id,
        supervisor_provider,
        objective,
    } = &command.operation
    {
        if current.is_some() {
            return Err(invalid("Team identity is already registered"));
        }
        for id in [project_id, conversation_id, supervisor_id] {
            non_nil(*id)?;
        }
        let objective = text(objective, 16_384, &mut provenance.redacted)?;
        TeamPlanSnapshot {
            revision: 0,
            team_id: command.team_id,
            project_id: *project_id,
            conversation_id: *conversation_id,
            supervisor_id: *supervisor_id,
            supervisor_provider: *supervisor_provider,
            supervisor_generation: 1,
            objective_revision: 1,
            objective,
            draft_revision: 0,
            status: TeamPlanStatus::Empty,
            draft: None,
            approved: None,
            assignment_history: BTreeMap::new(),
            last_change: provenance.clone(),
        }
    } else {
        current.ok_or_else(|| invalid("Register an empty team before proposing work"))?
    };
    match &command.operation {
        PlanOperation::Register { .. } => (),
        PlanOperation::Propose {
            expected_draft_revision,
            assignments,
        } => {
            if next.status == TeamPlanStatus::Stopped {
                return Err(denied(
                    "Stopped team requires explicit supervisor replacement before planning",
                ));
            }
            if *expected_draft_revision != next.draft_revision {
                return Err(Error::StaleRevision {
                    expected: *expected_draft_revision,
                    actual: next.draft_revision,
                });
            }
            let assignments = compile_assignments(&next, assignments, &mut provenance.redacted)?;
            next.draft_revision = increment(next.draft_revision)?;
            for assignment in &assignments {
                next.assignment_history
                    .insert(assignment.id, assignment.clone());
            }
            if next.assignment_history.len() > MAX_ASSIGNMENT_HISTORY {
                return Err(invalid(
                    "Team assignment history reached its bound; use a new team",
                ));
            }
            let hash = plan_hash(&next, next.draft_revision, &assignments)?;
            next.draft = Some(DraftTeamPlan {
                revision: next.draft_revision,
                content_hash: hash,
                assignments,
                proposed_by: provenance.clone(),
            });
            next.approved = None;
            next.status = TeamPlanStatus::Draft;
        }
        PlanOperation::Approve {
            draft_revision,
            content_hash,
        } => {
            let draft = next
                .draft
                .as_ref()
                .filter(|_| next.status == TeamPlanStatus::Draft)
                .ok_or_else(|| denied("Approval requires a current unapproved draft"))?;
            if draft.revision != *draft_revision || draft.content_hash != *content_hash {
                return Err(denied(
                    "Approval must match the exact current draft revision and hash",
                ));
            }
            next.approved = Some(ApprovedTeamPlan {
                revision: draft.revision,
                content_hash: draft.content_hash.clone(),
                assignments: draft.assignments.clone(),
                approved_by: provenance.clone(),
            });
            next.status = TeamPlanStatus::Approved;
        }
        PlanOperation::UpdateObjective { objective } => {
            if next.status == TeamPlanStatus::Stopped {
                return Err(denied("Stopped team cannot revise its objective"));
            }
            let objective = text(objective, 16_384, &mut provenance.redacted)?;
            if objective == next.objective {
                return Err(invalid("Objective has not changed"));
            }
            next.objective = objective;
            next.objective_revision = increment(next.objective_revision)?;
            next.draft = None;
            next.approved = None;
            next.status = TeamPlanStatus::Empty;
        }
        PlanOperation::ReplaceSupervisor {
            supervisor_id,
            provider,
        } => {
            non_nil(*supervisor_id)?;
            if next
                .assignment_history
                .values()
                .any(|a| a.worker_id == *supervisor_id)
            {
                return Err(invalid(
                    "Supervisor identity cannot reuse a worker identity",
                ));
            }
            next.supervisor_id = *supervisor_id;
            next.supervisor_provider = *provider;
            next.supervisor_generation = increment(next.supervisor_generation)?;
            next.draft = None;
            next.approved = None;
            next.status = TeamPlanStatus::Empty;
        }
        PlanOperation::Stop => {
            if next.status == TeamPlanStatus::Stopped {
                return Err(invalid("Team is already stopped"));
            }
            next.supervisor_generation = increment(next.supervisor_generation)?;
            next.draft = None;
            next.approved = None;
            next.status = TeamPlanStatus::Stopped;
        }
    }
    next.revision = increment(command.expected_revision)?;
    next.last_change = provenance;
    validate_stored(&next)?;
    Ok(next)
}

fn compile_assignments(
    snapshot: &TeamPlanSnapshot,
    proposals: &[AssignmentProposal],
    redacted: &mut bool,
) -> Result<Vec<ApprovedAssignment>> {
    if !(1..=2).contains(&proposals.len()) {
        return Err(invalid("A draft requires one or two worker assignments"));
    }
    let mut assignments = Vec::new();
    let mut workers = BTreeSet::new();
    for proposal in proposals {
        non_nil(proposal.id)?;
        non_nil(proposal.worker_id)?;
        if proposal.worker_id == snapshot.supervisor_id || !workers.insert(proposal.worker_id) {
            return Err(invalid(
                "Workers must be unique and distinct from the supervisor",
            ));
        }
        let mut assignment = ApprovedAssignment {
            id: proposal.id,
            generation: 1,
            worker_id: proposal.worker_id,
            provider: proposal.provider,
            title: text(&proposal.title, 512, redacted)?,
            scope: text_list(&proposal.scope, redacted)?,
            deliverables: text_list(&proposal.deliverables, redacted)?,
            acceptance_checks: text_list(&proposal.acceptance_checks, redacted)?,
            depends_on: proposal.depends_on.clone(),
        };
        assignment.depends_on.sort();
        if let Some(previous) = snapshot.assignment_history.get(&assignment.id) {
            assignment.generation = previous.generation;
            let still_current = snapshot
                .draft
                .as_ref()
                .is_some_and(|d| d.assignments.iter().any(|a| a.id == assignment.id));
            if *previous != assignment || !still_current {
                assignment.generation = increment(previous.generation)?;
            }
        }
        assignments.push(assignment);
    }
    assignments.sort_by_key(|a| a.id);
    validate_assignments(&assignments)?;
    Ok(assignments)
}

fn validate_assignments(assignments: &[ApprovedAssignment]) -> Result<()> {
    if !(1..=2).contains(&assignments.len()) {
        return Err(invalid("Plan assignment count is invalid"));
    }
    let ids: BTreeSet<_> = assignments.iter().map(|a| a.id).collect();
    let workers: BTreeSet<_> = assignments.iter().map(|a| a.worker_id).collect();
    if ids.len() != assignments.len() || workers.len() != assignments.len() {
        return Err(invalid("Assignments and worker identities must be unique"));
    }
    let mut remaining: BTreeSet<_> = ids.clone();
    for assignment in assignments {
        non_nil(assignment.id)?;
        non_nil(assignment.worker_id)?;
        if assignment.generation == 0
            || assignment.depends_on.len() > 1
            || assignment
                .depends_on
                .iter()
                .any(|id| *id == assignment.id || !ids.contains(id))
        {
            return Err(invalid("Assignment generation or dependency is invalid"));
        }
    }
    loop {
        let ready = assignments
            .iter()
            .filter(|a| {
                remaining.contains(&a.id) && a.depends_on.iter().all(|d| !remaining.contains(d))
            })
            .map(|a| a.id)
            .collect::<Vec<_>>();
        if ready.is_empty() {
            break;
        }
        for id in ready {
            remaining.remove(&id);
        }
    }
    if !remaining.is_empty() {
        return Err(invalid("Assignment dependencies contain a cycle"));
    }
    Ok(())
}

fn validate_stored(snapshot: &TeamPlanSnapshot) -> Result<()> {
    if snapshot.revision == 0
        || snapshot.objective_revision == 0
        || snapshot.supervisor_generation == 0
    {
        return Err(Error::Persistence(
            "Team authority contains a zero generation or revision".into(),
        ));
    }
    if [
        snapshot.revision,
        snapshot.objective_revision,
        snapshot.supervisor_generation,
        snapshot.draft_revision,
    ]
    .iter()
    .any(|revision| *revision > i64::MAX as u64)
        || snapshot.assignment_history.len() > MAX_ASSIGNMENT_HISTORY
    {
        return Err(Error::Persistence(
            "Stored team authority exceeds its bounds".into(),
        ));
    }
    let mut redacted = false;
    text(&snapshot.objective, 16_384, &mut redacted)?;
    validate_provenance(&snapshot.last_change)?;
    for (id, assignment) in &snapshot.assignment_history {
        non_nil(*id)?;
        non_nil(assignment.worker_id)?;
        if *id != assignment.id
            || assignment.generation == 0
            || assignment.generation > i64::MAX as u64
        {
            return Err(Error::Persistence(
                "Stored assignment generation is inconsistent".into(),
            ));
        }
        text(&assignment.title, 512, &mut redacted)?;
        text_list(&assignment.scope, &mut redacted)?;
        text_list(&assignment.deliverables, &mut redacted)?;
        text_list(&assignment.acceptance_checks, &mut redacted)?;
    }
    if redacted {
        return Err(Error::Persistence(
            "Stored plan contains unscreened known secret patterns".into(),
        ));
    }
    for id in [
        snapshot.team_id,
        snapshot.project_id,
        snapshot.conversation_id,
        snapshot.supervisor_id,
    ] {
        non_nil(id)?;
    }
    if let Some(draft) = &snapshot.draft {
        validate_provenance(&draft.proposed_by)?;
        if let RecordedPlanActor::Supervisor {
            supervisor_id,
            generation,
        } = draft.proposed_by.actor
        {
            if supervisor_id != snapshot.supervisor_id
                || generation != snapshot.supervisor_generation
            {
                return Err(Error::Persistence(
                    "Stored draft supervisor is inconsistent".into(),
                ));
            }
        }
        validate_assignments(&draft.assignments)?;
        if draft.revision == 0
            || draft.revision != snapshot.draft_revision
            || draft.content_hash != plan_hash(snapshot, draft.revision, &draft.assignments)?
            || draft.assignments.iter().any(|a| {
                a.worker_id == snapshot.supervisor_id
                    || snapshot.assignment_history.get(&a.id) != Some(a)
            })
        {
            return Err(Error::Persistence(
                "Stored draft identity, assignments or content hash is inconsistent".into(),
            ));
        }
    }
    if let Some(approved) = &snapshot.approved {
        validate_provenance(&approved.approved_by)?;
    }
    let valid = match snapshot.status {
        TeamPlanStatus::Empty | TeamPlanStatus::Stopped => {
            snapshot.draft.is_none() && snapshot.approved.is_none()
        }
        TeamPlanStatus::Draft => snapshot.draft.is_some() && snapshot.approved.is_none(),
        TeamPlanStatus::Approved => match (&snapshot.draft, &snapshot.approved) {
            (Some(draft), Some(approved)) => {
                draft.revision == approved.revision
                    && draft.content_hash == approved.content_hash
                    && draft.assignments == approved.assignments
                    && approved.approved_by.actor == RecordedPlanActor::User
            }
            _ => false,
        },
    };
    if !valid {
        return Err(Error::Persistence(
            "Stored plan status and approval are inconsistent".into(),
        ));
    }
    Ok(())
}

fn validate_provenance(provenance: &PlanProvenance) -> Result<()> {
    non_nil(provenance.core_instance)?;
    if provenance.core_generation == 0 {
        return Err(Error::Persistence(
            "Stored plan core provenance is invalid".into(),
        ));
    }
    if let RecordedPlanActor::Supervisor {
        supervisor_id,
        generation,
    } = provenance.actor
    {
        non_nil(supervisor_id)?;
        if generation == 0 {
            return Err(Error::Persistence(
                "Stored plan supervisor provenance is invalid".into(),
            ));
        }
    }
    Ok(())
}

fn authorize(command: &PlanCommand, current: Option<&TeamPlanSnapshot>) -> Result<()> {
    match command.actor {
        PlanActor::User => Ok(()),
        PlanActor::Supervisor {
            supervisor_id,
            generation,
        } => {
            let current = current.ok_or_else(|| denied("Only a user can register a team"))?;
            if supervisor_id != current.supervisor_id
                || generation != current.supervisor_generation
                || current.status == TeamPlanStatus::Stopped
            {
                return Err(denied("Supervisor actor identity or generation is fenced"));
            }
            if !matches!(command.operation, PlanOperation::Propose { .. }) {
                return Err(denied(
                    "Supervisor may propose a plan; this operation requires the user",
                ));
            }
            Ok(())
        }
    }
}
fn plan_hash(
    snapshot: &TeamPlanSnapshot,
    revision: u64,
    assignments: &[ApprovedAssignment],
) -> Result<String> {
    digest(&(
        "codeswitch.plan.v1",
        snapshot.team_id,
        snapshot.project_id,
        snapshot.conversation_id,
        snapshot.supervisor_id,
        snapshot.supervisor_provider,
        snapshot.supervisor_generation,
        snapshot.objective_revision,
        &snapshot.objective,
        revision,
        assignments,
    ))
}
fn text(value: &str, max: usize, redacted: &mut bool) -> Result<String> {
    if value.trim().is_empty()
        || value.len() > max
        || value
            .chars()
            .any(|c| c == '\0' || (c.is_control() && c != '\n' && c != '\t'))
    {
        return Err(invalid(
            "Plan text is empty, oversized, or contains unsupported control characters",
        ));
    }
    let screened = redact_text(value);
    *redacted |= screened != value;
    Ok(screened)
}
fn text_list(values: &[String], redacted: &mut bool) -> Result<Vec<String>> {
    if !(1..=16).contains(&values.len()) {
        return Err(invalid(
            "Each assignment metadata list requires one to sixteen entries",
        ));
    }
    values
        .iter()
        .map(|value| text(value, 2048, redacted))
        .collect()
}
fn validate_command(command: &PlanCommand) -> Result<()> {
    non_nil(command.team_id)?;
    if command.command_id.is_empty()
        || command.command_id.len() > 128
        || !command
            .command_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.:".contains(&b))
    {
        return Err(invalid("Plan command identity is invalid"));
    }
    if command.expected_revision >= i64::MAX as u64 {
        return Err(invalid("Plan revision exceeds storage bounds"));
    }
    Ok(())
}
fn operation_name(operation: &PlanOperation) -> &'static str {
    match operation {
        PlanOperation::Register { .. } => "register",
        PlanOperation::Propose { .. } => "propose",
        PlanOperation::Approve { .. } => "approve",
        PlanOperation::UpdateObjective { .. } => "updateObjective",
        PlanOperation::ReplaceSupervisor { .. } => "replaceSupervisor",
        PlanOperation::Stop => "stop",
    }
}
fn non_nil(id: Uuid) -> Result<()> {
    if id.is_nil() {
        Err(invalid("Plan identities must be non-nil"))
    } else {
        Ok(())
    }
}
fn increment(value: u64) -> Result<u64> {
    value
        .checked_add(1)
        .filter(|v| *v <= i64::MAX as u64)
        .ok_or_else(|| invalid("Plan generation or revision exhausted"))
}
fn digest(value: &impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(value).map_err(persistence)?)
    ))
}
fn invalid(message: &str) -> Error {
    Error::InvalidInput(message.into())
}
fn denied(message: &str) -> Error {
    Error::Permission(message.into())
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn storage_error(error: codeswitch_storage::Error) -> Error {
    match error {
        codeswitch_storage::Error::RevisionConflict { expected, actual }
        | codeswitch_storage::Error::GuardConflict {
            expected, actual, ..
        } => Error::StaleRevision { expected, actual },
        other => persistence(other),
    }
}
