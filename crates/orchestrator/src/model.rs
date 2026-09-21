use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Claude,
    Codex,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub name: String,
    pub root_path: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    Idle,
    Planning,
    Working,
    Blocked,
    Completed,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Agent {
    pub id: String,
    pub name: String,
    pub role: AgentRole,
    pub provider: Provider,
    pub status: AgentStatus,
    pub generation: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assignment_id: Option<String>,
    pub current_task: String,
    pub context_watermark: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentRole {
    Supervisor,
    Worker,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Assignment {
    pub id: String,
    pub title: String,
    pub scope: Vec<String>,
    pub acceptance_checks: Vec<String>,
    pub depends_on: Vec<String>,
    pub worker_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanStatus {
    Draft,
    Approved,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub revision: u64,
    pub status: PlanStatus,
    pub assignments: Vec<Assignment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamStatus {
    Draft,
    Running,
    Paused,
    Completed,
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamSession {
    pub id: String,
    pub status: TeamStatus,
    pub objective: String,
    pub supervisor: Agent,
    pub workers: Vec<Agent>,
    pub plan: Plan,
    pub simulation_step: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EvidenceKind {
    Declared,
    Observed,
    Validated,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EvidenceEvent {
    pub id: String,
    pub sequence: u64,
    pub timestamp: String,
    pub actor_id: String,
    pub actor_name: String,
    pub kind: EvidenceKind,
    pub title: String,
    pub detail: String,
    pub simulation: bool,
    #[serde(default)]
    pub team_id: Option<String>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub source_revision: Option<u64>,
    #[serde(default)]
    pub required_context: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeliveryStatus {
    Published,
    Queued,
    Included,
    Acknowledged,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerUpdateDelivery {
    pub id: String,
    pub source_agent_id: String,
    pub target_agent_id: String,
    pub source_event_id: String,
    pub watermark: u64,
    pub status: DeliveryStatus,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capability {
    pub id: String,
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSnapshot {
    pub revision: u64,
    pub mode: String,
    pub storage: String,
    pub project: Option<Project>,
    pub team: Option<TeamSession>,
    pub events: Vec<EvidenceEvent>,
    pub deliveries: Vec<PeerUpdateDelivery>,
    pub capabilities: Vec<Capability>,
}

impl Default for AppSnapshot {
    fn default() -> Self {
        let capabilities = [
            ("simulation", "Coordination simulation", "available", "Exercise plan approval, evidence, context receipts, fencing and replay without provider inference."),
            ("native", "Native agent execution", "unverified", "Runtime discovery is read-only. Billing, containment and all six role combinations still require qualification."),
            ("integration", "Apply combined changes", "unavailable", "Exact artifact integration and destination reconciliation are not implemented yet."),
            ("continuity", "Verified provider handoff", "unavailable", "Native resume and verified cross-provider continuation require adapter qualification."),
            ("skills", "Skills and approved learning", "unavailable", "Immutable bundles, evaluation and promotion are later implementation milestones."),
        ].into_iter().map(|(id, name, status, detail)| Capability {
            id: id.into(), name: name.into(), status: status.into(), detail: detail.into(),
        }).collect();
        Self {
            revision: 0,
            mode: "simulation".into(),
            storage: "encrypted".into(),
            project: None,
            team: None,
            events: vec![],
            deliveries: vec![],
            capabilities,
        }
    }
}

/// Only the broker constructs actors. Untrusted provider payloads cannot claim user authority.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "camelCase")]
pub enum Actor {
    User,
    Supervisor { team_id: String, generation: u64 },
    Simulator,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Operation {
    CreateProject {
        name: String,
        root_path: String,
    },
    ProposeDemoPlan {
        objective: String,
        supervisor_provider: Provider,
        worker_providers: [Provider; 2],
    },
    ConfirmPlan,
    AdvanceSimulation,
    StopTeam,
    RestartSupervisor,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    pub command_id: String,
    pub expected_revision: u64,
    pub actor: Actor,
    pub operation: Operation,
}
