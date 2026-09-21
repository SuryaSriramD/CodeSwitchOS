use super::*;

/// Logical pins from a trusted Rust user broker. No renderer or supervisor
/// endpoint accepts this type. A request does not approve review or application.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCandidateRequest {
    pub command_id: Uuid,
    pub selection: ProductionSelectionRequest,
    pub expected_project_revision: u64,
    pub expected_team_revision: u64,
    pub approved_plan_revision: u64,
    pub approved_plan_hash: String,
    /// Order is explicit provenance, not a conflict-resolution preference.
    pub artifacts: [IntegrationArtifactPin; 2],
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationArtifactPin {
    pub assignment_id: Uuid,
    pub assignment_generation: u64,
    pub artifact: ArtifactCheckPin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationBaselinePin {
    pub capture_id: Uuid,
    pub snapshot_id: String,
    pub capture_digest: String,
    pub archive_digest: String,
    pub record_digest: String,
    pub publication: CheckSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationArtifactSource {
    pub job_id: Uuid,
    pub workspace_id: Uuid,
    pub record_digest: String,
    pub publication: CheckSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationInputProofs {
    pub baseline: IntegrationBaselinePin,
    pub artifacts: [IntegrationArtifactSource; 2],
    pub team_baseline_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationCandidateOutcome {
    Clean,
    Conflicts,
}

/// Immutable historical data. Source receipts and derived content hashes grant
/// no allocation, native admission, successful check, review or adoption consent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IntegrationCandidateRecord {
    pub revision: u64,
    pub candidate_id: Uuid,
    pub request: IntegrationCandidateRequest,
    pub request_digest: String,
    pub requested_by: CheckProvenance,
    pub inputs: IntegrationInputProofs,
    pub merge_digest: String,
    pub frozen_record: BlobRef,
    pub outcome: IntegrationCandidateOutcome,
    pub candidate: Option<MergedSnapshotTreeRecord>,
    pub conflict_count: usize,
    pub execution_available: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationCandidateReceipt {
    pub record: IntegrationCandidateRecord,
    pub source: CheckSource,
    pub duplicate: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationCandidatePage {
    pub items: Vec<IntegrationCandidateReceipt>,
    pub index_revision: u64,
    pub next_after: Option<usize>,
}

/// Reopened immutable derived data, never a live source or resource owner.
pub struct AuthenticatedIntegrationCandidate {
    pub(super) receipt: IntegrationCandidateReceipt,
    pub(super) merge: SnapshotMerge,
}
impl AuthenticatedIntegrationCandidate {
    pub fn receipt(&self) -> &IntegrationCandidateReceipt {
        &self.receipt
    }
    pub fn merge(&self) -> &SnapshotMerge {
        &self.merge
    }
}
