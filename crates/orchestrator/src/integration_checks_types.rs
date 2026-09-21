use super::*;
use crate::project_checks::artifact_requests::{ApprovedCheckPin, RequestedCheckDefinition};
use codeswitch_storage::BlobRef;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BeginIntegrationChecks {
    pub command_id: Uuid,
    pub expected_preparation_revision: u64,
    pub expected_candidate_revision: u64,
    pub expected_merge_digest: String,
    pub checks: Vec<ApprovedCheckPin>,
    pub expected_resource_policy_revision: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckResourcePolicy {
    pub revision: u64,
    pub max_active_batches: u32,
    pub admission_timeout_ms: u64,
    pub max_batch_runtime_ms: u64,
    pub max_capture_bytes: usize,
    pub minimum_available_bytes: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FrozenIntegrationCheck {
    pub pin: ApprovedCheckPin,
    pub approved: RequestedCheckDefinition,
    pub command_digest: String,
    pub program_digest: String,
    pub environment_digest: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationCheckPhase {
    Reserved,
    LaunchClaimed,
    Observed,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CheckCommandOutcome {
    ExitZero,
    ExitNonzero,
    Interrupted,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCheckResult {
    pub index: usize,
    pub action_id: Uuid,
    pub dispatch_id: Uuid,
    pub runner_instance: Uuid,
    pub launch_digest: String,
    pub outcome: CheckCommandOutcome,
    pub reason: Option<codeswitch_runner::StopReason>,
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    pub output: Option<BlobRef>,
    pub raw_output_digest: Option<String>,
    pub output_complete: bool,
    pub discarded_bytes: u64,
    pub tree_unchanged: bool,
    pub current_inputs: bool,
    pub descendant_quiescence_verified: bool,
    pub workspace_reconciled: bool,
    pub candidate_validated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckLaunchClaim {
    pub index: usize,
    pub launch_digest: String,
    pub authority_digest: String,
    pub max_runtime_ms: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCheckRecord {
    pub revision: u64,
    pub request: BeginIntegrationChecks,
    pub preparation: IntegrationWorkspaceRecord,
    pub prepared_source: CheckSource,
    pub requested_by: CheckProvenance,
    pub definitions: Vec<FrozenIntegrationCheck>,
    pub policy: CheckResourcePolicy,
    pub runtime_id: Uuid,
    pub runtime_digest: String,
    pub synthetic_runtime: bool,
    pub execution_budget_ms: u64,
    pub scope: PhysicalScope,
    pub lease: crate::execution::DurableWriterLease,
    pub phase: IntegrationCheckPhase,
    pub active_index: Option<usize>,
    pub claim: Option<CheckLaunchClaim>,
    pub results: Vec<IntegrationCheckResult>,
    pub stop_requested: bool,
    pub execution_available: bool,
    /// Original explicit full-list selection, absent in all legacy batches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_selection: Option<crate::integration_candidate::IntegrationCheckSelectionBinding>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationCheckReceipt {
    pub record: IntegrationCheckRecord,
    pub source: CheckSource,
    pub history_only: bool,
    pub duplicate: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone)]
pub struct IntegrationCheckProgress {
    pub record: Option<IntegrationCheckRecord>,
    pub persistence_pending: bool,
    pub process_retained: bool,
    pub reconciliation_required: bool,
    pub owner_live: bool,
}
