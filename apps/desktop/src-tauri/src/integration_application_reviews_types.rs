//! Display wire for saved reviews. Decimal filesystem identities avoid JS rounding.
use codeswitch_orchestrator::integration_candidate::{
    ApplicationReviewInspection, ApplicationReviewReceipt, ApplicationReviewRequest,
};
use codeswitch_workspace::{
    ApplicationAccessibleXattrs, ApplicationChange, ApplicationFileObservation,
    ApplicationRecoveryEntry, ApplicationRecoveryKind, FileFingerprint,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum OperationPhase {
    Preparing,
    Saving,
    PersistencePending,
    Ready,
    HistoryOnly,
    Stopped,
    Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ErrorCode {
    Unavailable,
    PersistenceUncertain,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewOperationView {
    pub request: ApplicationReviewRequest,
    pub revision: u64,
    pub phase: OperationPhase,
    pub in_flight: bool,
    pub owner_retained: bool,
    pub stop_requested: bool,
    pub retry_available: bool,
    pub receipt: Option<ApplicationReviewReceipt>,
    pub error_code: Option<ErrorCode>,
    pub application_available: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewLookup {
    pub request: ApplicationReviewRequest,
    pub attempt: &'static str,
    pub operation: Option<ReviewOperationView>,
    pub receipt: Option<ApplicationReviewReceipt>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewReadRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClassifyRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub manifest_digest: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReadKind {
    RunHistory,
    RunSteps,
    RunInspect,
    RunClassify,
    Inspect,
    Open,
    Classify,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ReadPhase {
    Running,
    Complete,
    Stopped,
    Failed,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OpenSummary {
    pub receipt: ApplicationReviewReceipt,
    pub current_inputs_available: bool,
    pub owner_available: bool,
    pub application_available: bool,
}
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RecoveryCounts {
    pub before: usize,
    pub staged: usize,
    pub after: usize,
    pub displaced: usize,
    pub diverged: usize,
    pub unknown: usize,
}
impl RecoveryCounts {
    pub(super) fn add(&mut self, kind: ApplicationRecoveryKind) {
        match kind {
            ApplicationRecoveryKind::Before => self.before += 1,
            ApplicationRecoveryKind::Staged => self.staged += 1,
            ApplicationRecoveryKind::After => self.after += 1,
            ApplicationRecoveryKind::Displaced => self.displaced += 1,
            ApplicationRecoveryKind::Diverged => self.diverged += 1,
            ApplicationRecoveryKind::Unknown => self.unknown += 1,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClassificationSummary {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub manifest_digest: String,
    pub completed_at_unix_ms: u64,
    pub total_entries: usize,
    pub counts: RecoveryCounts,
    pub git_unchanged: bool,
    pub can_resume: bool,
    pub proves_effect_execution: bool,
    pub application_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum ReviewReadResult {
    RunHistory {
        summary: Box<super::runs::RunHistorySummary>,
    },
    RunSteps {
        summary: super::runs::RunStepsSummary,
    },
    RunInspect {
        #[serde(rename = "historyReadId")]
        history_read_id: Uuid,
        inspection: ApplicationReviewInspection,
    },
    RunClassify {
        summary: super::runs::RunClassificationSummary,
    },
    Inspect {
        inspection: ApplicationReviewInspection,
    },
    Open {
        summary: OpenSummary,
    },
    Classify {
        summary: ClassificationSummary,
    },
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewReadView {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub kind: ReadKind,
    pub revision: u64,
    pub phase: ReadPhase,
    pub in_flight: bool,
    pub stop_requested: bool,
    pub result: Option<ReviewReadResult>,
    pub error_code: Option<ErrorCode>,
    pub application_available: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewPageRequest {
    pub request: ApplicationReviewRequest,
    pub manifest_digest: String,
    pub after: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ClassificationPageRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub manifest_digest: String,
    pub after: usize,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayIdentity {
    device: String,
    inode: String,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayFileObservation {
    caller_accessible_xattrs: ApplicationAccessibleXattrs,
    identity: DisplayIdentity,
    fingerprint: FileFingerprint,
    mode: u32,
    uid: u32,
    gid: u32,
}
impl From<&ApplicationFileObservation> for DisplayFileObservation {
    fn from(value: &ApplicationFileObservation) -> Self {
        Self {
            caller_accessible_xattrs: value.caller_accessible_xattrs.clone(),
            identity: DisplayIdentity {
                device: value.identity.device.to_string(),
                inode: value.identity.inode.to_string(),
            },
            fingerprint: value.fingerprint.clone(),
            mode: value.mode,
            uid: value.uid,
            gid: value.gid,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayChange {
    path: String,
    before: Option<DisplayFileObservation>,
    after: Option<FileFingerprint>,
    installed_mode: Option<u32>,
    original_parent_digest: String,
    original_parent_depth: usize,
    retained_name: String,
}
impl From<&ApplicationChange> for DisplayChange {
    fn from(value: &ApplicationChange) -> Self {
        Self {
            path: value.path.clone(),
            before: value.before.as_ref().map(Into::into),
            after: value.after.clone(),
            installed_mode: value.installed_mode,
            original_parent_digest: value.original_parent_digest.clone(),
            original_parent_depth: value.original_parent_depth,
            retained_name: value.retained_name.clone(),
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReviewPage {
    pub request: ApplicationReviewRequest,
    pub manifest_digest: String,
    pub after: usize,
    pub total_changes: usize,
    pub changes: Vec<DisplayChange>,
    pub next_after: Option<usize>,
    pub application_available: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayRecoveryEntry {
    path: String,
    kind: ApplicationRecoveryKind,
    target: Option<DisplayFileObservation>,
    retained: Option<DisplayFileObservation>,
}
impl From<&ApplicationRecoveryEntry> for DisplayRecoveryEntry {
    fn from(value: &ApplicationRecoveryEntry) -> Self {
        Self {
            path: value.path.clone(),
            kind: value.kind,
            target: value.target.as_ref().map(Into::into),
            retained: value.retained.as_ref().map(Into::into),
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ClassificationPage {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub manifest_digest: String,
    pub after: usize,
    pub total_entries: usize,
    pub entries: Vec<DisplayRecoveryEntry>,
    pub next_after: Option<usize>,
    pub can_resume: bool,
    pub proves_effect_execution: bool,
    pub application_available: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReviewHistoryRequest {
    pub project_id: Uuid,
    pub cursor_token: Option<Uuid>,
    pub limit: usize,
}
