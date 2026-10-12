use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportPreviewRequest {
    pub request_id: Uuid,
    pub expected_revision: u64,
    pub project_id: Uuid,
    pub expected_lifecycle_generation: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportSaveRequest {
    pub request_id: Uuid,
    pub expected_revision: u64,
    pub project_id: Uuid,
    pub expected_lifecycle_generation: u64,
    pub preview_operation_id: Uuid,
    pub expected_preview_revision: u64,
    pub preview_digest: String,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportInspectRequest {
    pub project_id: Uuid,
    pub operation_id: Uuid,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCancelRequest {
    pub request_id: Uuid,
    /// Control revision, unaffected by ordinary progress chunks.
    pub expected_revision: u64,
    pub project_id: Uuid,
    pub operation_id: Uuid,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ArchiveExportKind {
    Preview,
    Save,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportTotals {
    pub events: u64,
    pub normalized_bytes: u64,
    /// Reference totals deliberately include a blob referenced by several events.
    pub captured_raw_references: u64,
    pub referenced_raw_bytes: u64,
    pub omitted_raw: u64,
    pub unavailable_raw: u64,
    pub recovered_historical_events: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportCoverage {
    pub domain: String,
    pub status: String,
    pub reason: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportPreviewSeal {
    pub format: String,
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub through_sequence: u64,
    pub totals: ArchiveExportTotals,
    pub evidence_digest: String,
    pub preview_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<super::checkpoints::ArchiveExportCheckpointSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<super::memory::ArchiveExportMemorySelection>,
    pub domain_coverage: Vec<ArchiveExportCoverage>,
    pub omissions: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportSaveSeal {
    pub preview_digest: String,
    pub manifest_sha256: String,
    pub manifest_bytes: u64,
    pub part_count: u64,
    pub retained_blob_files: u64,
    pub written_bytes: u64,
    pub file_name: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "phase", rename_all = "camelCase", deny_unknown_fields)]
pub enum ArchiveExportPhase {
    Preparing,
    Ready { seal: Box<ArchiveExportPreviewSeal> },
    ChoosingDestination,
    Writing,
    CancelRequested,
    Cancelled { partial: bool },
    Saved { seal: ArchiveExportSaveSeal },
    Failed { reason: String, partial: bool },
    Interrupted { reason: String, partial: bool },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportProgress {
    pub revision: u64,
    pub after_sequence: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<super::checkpoints::ArchiveExportCheckpointProgress>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<super::memory::ArchiveExportMemoryProgress>,
    pub totals: ArchiveExportTotals,
    pub evidence_digest: String,
    pub written_bytes: u64,
    pub part_count: u64,
    pub retained_blob_files: u64,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExportOperation {
    pub operation_id: Uuid,
    pub control_revision: u64,
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub operation_kind: ArchiveExportKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<super::checkpoints::ArchiveExportCheckpointSelection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<super::memory::ArchiveExportMemorySelection>,
    #[serde(flatten)]
    pub state: ArchiveExportPhase,
    pub watermark: u64,
    pub progress: ArchiveExportProgress,
    pub domain_coverage: Vec<ArchiveExportCoverage>,
    pub omissions: Vec<String>,
    /// Native chosen basename only. No renderer-facing path or reusable grant.
    pub file_name: Option<String>,
    pub execution_available: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportContextRequest {
    pub project_id: Uuid,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExportContext {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub available: bool,
    pub domain_coverage: Vec<ArchiveExportCoverage>,
    pub omissions: Vec<String>,
    pub execution_available: bool,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveExportListRequest {
    pub project_id: Uuid,
    pub after_operation_id: Option<Uuid>,
    pub through_operation_id: Option<Uuid>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveExportList {
    pub project_id: Uuid,
    pub lifecycle_generation: u64,
    pub operations: Vec<ArchiveExportOperation>,
    pub next_operation_id: Option<Uuid>,
    /// Lexicographic range bound for live discovery, not a frozen snapshot.
    pub through_operation_id: Option<Uuid>,
    pub has_more: bool,
    pub execution_available: bool,
}
