use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckKind {
    Build,
    Test,
    Lint,
    Custom,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckTarget {
    Worker,
    Integration,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckNetwork {
    Denied,
}

/// Inert intended command metadata. Nothing here resolves or starts a program.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckDefinition {
    pub title: String,
    pub purpose: String,
    pub kind: CheckKind,
    pub program: String,
    pub args: Vec<String>,
    pub relative_cwd: String,
    pub timeout_ms: u64,
    pub target: CheckTarget,
    pub required_environment_names: Vec<String>,
    pub network: CheckNetwork,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckStatus {
    Draft,
    Approved,
    Disabled,
    Revoked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckProvenanceActor {
    User,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckProvenance {
    pub actor: CheckProvenanceActor,
    pub core_instance: Uuid,
    pub core_generation: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckSource {
    pub command_id: String,
    pub event_id: String,
    pub event_sequence: u64,
    pub revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckDefinitionVersion {
    pub revision: u64,
    pub hash: String,
    pub definition: CheckDefinition,
    pub proposed_by: CheckProvenance,
    pub source: CheckSource,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckApproval {
    pub definition_revision: u64,
    pub definition_hash: String,
    pub authorization_generation: u64,
    pub approved_by: CheckProvenance,
    pub source: CheckSource,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckCatalogItem {
    pub check_id: Uuid,
    pub status: CheckStatus,
    pub authorization_generation: u64,
    pub version: CheckDefinitionVersion,
    pub approval: Option<CheckApproval>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckCatalogLimits {
    pub checks: usize,
    pub versions_per_check: u64,
    pub history_page: usize,
    pub definition_bytes: usize,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCheckCatalogView {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub catalog_revision: u64,
    pub checks: Vec<CheckCatalogItem>,
    pub limits: CheckCatalogLimits,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCheckCatalogRequest {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ProjectCheckOperation {
    Propose {
        check_id: Uuid,
        expected_definition_revision: u64,
        definition: CheckDefinition,
    },
    Approve {
        check_id: Uuid,
        definition_revision: u64,
        definition_hash: String,
    },
    Disable {
        check_id: Uuid,
        definition_revision: u64,
        definition_hash: String,
    },
    Revoke {
        check_id: Uuid,
        definition_revision: u64,
        definition_hash: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCheckMutationRequest {
    pub command_id: Uuid,
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub expected_catalog_revision: u64,
    pub operation: ProjectCheckOperation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCheckReceiptRequest {
    pub project_id: Uuid,
    pub command_id: Uuid,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectCheckHistoryRequest {
    pub project_id: Uuid,
    pub check_id: Uuid,
    pub before_revision: Option<u64>,
    pub limit: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckOperationKind {
    Propose,
    Approve,
    Disable,
    Revoke,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCheckReceipt {
    pub command_id: Uuid,
    pub project_id: Uuid,
    pub check_id: Uuid,
    pub catalog_revision: u64,
    pub definition_revision: u64,
    pub definition_hash: String,
    pub authorization_generation: u64,
    pub status: CheckStatus,
    pub operation: CheckOperationKind,
    pub source: CheckSource,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckVersionHistoryItem {
    pub version: CheckDefinitionVersion,
    pub revoked: bool,
    pub current: bool,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCheckHistoryPage {
    pub project_id: Uuid,
    pub check_id: Uuid,
    pub items: Vec<CheckVersionHistoryItem>,
    pub next_before_revision: Option<u64>,
    pub execution_available: bool,
}
