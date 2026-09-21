use super::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionLimits {
    pub page_size: usize,
    pub max_text_bytes: usize,
    /// Raw retained file bytes only; excludes metadata and allocation overhead.
    pub max_retained_file_bytes: u64,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionSummary {
    pub version: u32,
    pub receipt: IntegrationCandidateReceipt,
    pub inspection_digest: String,
    pub total_paths: usize,
    pub retained_file_bytes: u64,
    pub limits: IntegrationInspectionLimits,
    pub history_only: bool,
    pub execution_available: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationInspectionChange {
    Added,
    Modified,
    Deleted,
    ModeOnly,
    Conflict,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionEntry {
    pub entry_id: String,
    pub path: String,
    pub change: IntegrationInspectionChange,
    pub conflict_reasons: Vec<codeswitch_workspace::SnapshotMergeConflictKind>,
    pub collision_root: Option<String>,
    pub baseline: Option<FileFingerprint>,
    pub left: Option<FileFingerprint>,
    pub right: Option<FileFingerprint>,
    pub merged: Option<FileFingerprint>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionPage {
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub merge_digest: String,
    pub inspection_digest: String,
    pub after: usize,
    pub total_paths: usize,
    pub entries: Vec<IntegrationInspectionEntry>,
    pub next_after: Option<usize>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum IntegrationInspectionContent {
    Absent,
    Text,
    Binary,
    TooLarge,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionSide {
    pub kind: IntegrationInspectionContent,
    pub fingerprint: Option<FileFingerprint>,
    pub text: Option<String>,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionSides {
    pub baseline: IntegrationInspectionSide,
    pub left: IntegrationInspectionSide,
    pub right: IntegrationInspectionSide,
    pub merged: IntegrationInspectionSide,
}
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInspectionFile {
    pub project_id: Uuid,
    pub candidate_id: Uuid,
    pub merge_digest: String,
    pub inspection_digest: String,
    pub entry: IntegrationInspectionEntry,
    pub sides: IntegrationInspectionSides,
}
