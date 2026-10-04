use codeswitch_workspace::source_control::{ScmAction, ScmLayer};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmScope {
    pub expected_project_id: Uuid,
    pub expected_project_revision: u64,
    pub repository_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmDiffRequest {
    #[serde(flatten)]
    pub scope: ScmScope,
    pub state_token: String,
    pub path: String,
    pub layer: ScmLayer,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmOperationRequest {
    #[serde(flatten)]
    pub scope: ScmScope,
    pub request_id: Uuid,
    pub state_token: String,
    pub action: ScmAction,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmOperationLookup {
    #[serde(flatten)]
    pub scope: ScmScope,
    pub request_id: Uuid,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ScmOperationPhase {
    Running,
    Succeeded,
    Failed,
    Unknown,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmOperation {
    pub request_id: Uuid,
    pub project_id: Uuid,
    pub repository_id: String,
    pub kind: String,
    pub phase: ScmOperationPhase,
    pub message: String,
    pub output: String,
    pub started_at: String,
    pub finished_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reconciliation: Option<ScmReconciliation>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScmReconciliation {
    pub observed_at: String,
    pub observed_project_revision: u64,
    #[serde(flatten)]
    pub evidence: codeswitch_workspace::source_control::ScmReconciliationFindings,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmStatus {
    pub pending_operation: Option<ScmPendingOperation>,
    pub project_id: Uuid,
    pub project_revision: u64,
    pub repository_id: String,
    #[serde(flatten)]
    pub git: codeswitch_workspace::source_control::ScmStatus,
    pub writable: bool,
    pub write_blocked_reason: Option<String>,
    pub observed_at: String,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmDiff {
    pub project_id: Uuid,
    pub project_revision: u64,
    pub repository_id: String,
    #[serde(flatten)]
    pub git: codeswitch_workspace::source_control::ScmDiff,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmPendingOperation {
    pub request: ScmOperationRequest,
    pub operation: ScmOperation,
}
