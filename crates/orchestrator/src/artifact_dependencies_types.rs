use super::*;

/// Current approved edge, not permission to run either assignment.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyScope {
    pub selection: ProductionSelectionRequest,
    pub expected_project_revision: u64,
    pub expected_team_revision: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    pub producer_assignment_id: Uuid,
    pub producer_assignment_generation: u64,
    pub consumer_assignment_id: Uuid,
    pub consumer_assignment_generation: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyInvalidationReason {
    ContractChanged,
    SourceWithdrawn,
    IncorrectInput,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum DependencyVersionOperation {
    Select {
        artifact: ArtifactCheckPin,
    },
    Withdraw {
        expected: DependencySelectionPin,
    },
    Invalidate {
        expected: DependencySelectionPin,
        reason: DependencyInvalidationReason,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyVersionCommand {
    pub command_id: Uuid,
    pub scope: DependencyScope,
    pub expected_revision: u64,
    pub operation: DependencyVersionOperation,
}
/// An exact immutable selection reference. Deserialization supplies no live grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencySelectionPin {
    pub edge_id: Uuid,
    pub revision: u64,
    pub command_id: Uuid,
    pub artifact: ArtifactCheckPin,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyBaseline {
    pub capture_id: Uuid,
    pub revision: u64,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub source: CheckSource,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyArtifactSource {
    pub publication: CheckSource,
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub baseline: DependencyBaseline,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DependencyVersionState {
    Selected,
    Withdrawn,
    Invalidated,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DependencyVersionRecord {
    pub revision: u64,
    pub edge_id: Uuid,
    pub command: DependencyVersionCommand,
    pub selection: DependencySelectionPin,
    pub artifact_source: DependencyArtifactSource,
    pub provenance: CheckProvenance,
    pub state: DependencyVersionState,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyVersionReceipt {
    pub record: DependencyVersionRecord,
    pub source: CheckSource,
    pub duplicate: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DependencyVersionView {
    pub receipt: Option<DependencyVersionReceipt>,
    /// Current edge eligibility only; this never says code has been consumed.
    pub selected_input_current: bool,
    pub consumption_required: bool,
    pub execution_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct DependencyJobInput {
    pub scope: DependencyScope,
    pub selected: DependencySelectionPin,
    pub selection_source: CheckSource,
    pub artifact_source: DependencyArtifactSource,
}
