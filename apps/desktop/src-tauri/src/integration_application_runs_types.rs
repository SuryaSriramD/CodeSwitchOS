//! Read-only display types. Raw u64 identities never become JSON numbers.
use super::super::{
    types::{ClassificationPage, ClassificationSummary},
    ApplicationReviewReceipt, ApplicationReviewRequest, ApplicationRunHistory,
    ApplicationStepHistory, ApplicationStepIssue, FAILED,
};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

pub(crate) const STEP_PAGE_BYTES: usize = 20 * 1024 * 1024;
pub(crate) const MAX_STEPS: u64 = 13_000_000;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunPinnedRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub history_read_id: Uuid,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunStepsRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub history_read_id: Uuid,
    pub after: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunClassificationPageRequest {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub history_read_id: Uuid,
    pub manifest_digest: String,
    pub after: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunPins {
    pub history_read_id: Uuid,
    pub after: Option<u64>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunHistorySummary {
    pub receipt: ApplicationReviewReceipt,
    pub history: Option<ApplicationRunHistory>,
    pub history_read_id: Uuid,
    pub completed_at_unix_ms: u64,
    pub non_atomic: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunStepsSummary {
    pub history_read_id: Uuid,
    pub head_revision: u64,
    pub after: u64,
    pub claimed_steps: u64,
    pub entry_count: usize,
    pub next_after: Option<u64>,
    pub completed_at_unix_ms: u64,
    pub can_resume: bool,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunClassificationSummary {
    #[serde(flatten)]
    pub classification: ClassificationSummary,
    pub history_read_id: Uuid,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunClassificationPage {
    #[serde(flatten)]
    pub page: ClassificationPage,
    pub history_read_id: Uuid,
}

fn decimal<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&value.to_string())
}

/// A non-optional field with an explicitly nullable value. Serde must reject a
/// missing field rather than treating it as an authenticated null observation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct Nullable<T>(pub Option<T>);
fn required_nullable<'de, T: Deserialize<'de>, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Nullable<T>, D::Error> {
    Option::<T>::deserialize(deserializer).map(Nullable)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunIdentity {
    #[serde(serialize_with = "decimal")]
    pub device: u64,
    #[serde(serialize_with = "decimal")]
    pub inode: u64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunXattrs {
    pub version: u32,
    pub count: usize,
    pub name_bytes: usize,
    pub value_bytes: usize,
    pub encoded_bytes: usize,
    pub sha256: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunFingerprint {
    pub git_object_id: String,
    pub content_hash: String,
    pub bytes: u64,
    pub executable: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunFile {
    pub caller_accessible_xattrs: RunXattrs,
    pub identity: RunIdentity,
    pub fingerprint: RunFingerprint,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunDirectory {
    pub identity: RunIdentity,
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub caller_accessible_xattrs: RunXattrs,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RunEffectKind {
    CreateParent,
    StageFile,
    Add,
    Exchange,
    Displace,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunClaim {
    pub operation_id: Uuid,
    pub manifest_digest: String,
    pub sequence: u64,
    pub change_index: usize,
    pub kind: RunEffectKind,
    pub path: String,
    #[serde(deserialize_with = "required_nullable")]
    pub retained_name: Nullable<String>,
    pub parent: RunIdentity,
    #[serde(deserialize_with = "required_nullable")]
    pub original: Nullable<RunFile>,
    #[serde(deserialize_with = "required_nullable")]
    pub staged: Nullable<RunFile>,
    #[serde(deserialize_with = "required_nullable")]
    pub after: Nullable<RunFingerprint>,
    #[serde(deserialize_with = "required_nullable")]
    pub installed_mode: Nullable<u32>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RunObservation {
    pub claim: RunClaim,
    pub entered: bool,
    #[serde(deserialize_with = "required_nullable")]
    pub namespace_returned_success: Nullable<bool>,
    pub completed: bool,
    pub callback_returned_success: bool,
    pub duplicate_token_attempt: bool,
    #[serde(deserialize_with = "required_nullable")]
    pub opened_directory: Nullable<RunIdentity>,
    #[serde(deserialize_with = "required_nullable")]
    pub opened_directory_metadata: Nullable<RunDirectory>,
    pub directory_creation_identity_proven: bool,
    pub target_sampled: bool,
    pub retained_sampled: bool,
    #[serde(deserialize_with = "required_nullable")]
    pub target: Nullable<RunFile>,
    #[serde(deserialize_with = "required_nullable")]
    pub retained: Nullable<RunFile>,
    #[serde(deserialize_with = "required_nullable")]
    pub failure: Nullable<String>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DisplayRunStep {
    pub sequence: u64,
    pub(crate) claim: Option<RunClaim>,
    pub(crate) observation: Option<RunObservation>,
    pub observation_pending: bool,
    pub issues: Vec<ApplicationStepIssue>,
}
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RunStepPage {
    pub request: ApplicationReviewRequest,
    pub read_id: Uuid,
    pub history_read_id: Uuid,
    pub after: u64,
    pub head_revision: u64,
    pub claimed_steps: u64,
    pub entries: Vec<DisplayRunStep>,
    pub next_after: Option<u64>,
    pub can_resume: bool,
    pub application_available: bool,
}

fn hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
impl RunXattrs {
    fn valid(&self) -> bool {
        self.version == 1
            && self.count <= 64
            && self.name_bytes >= self.count
            && self.name_bytes <= self.count * 127
            && self.value_bytes <= 4 * 1024 * 1024
            && self.value_bytes <= self.count * 1024 * 1024
            && self.encoded_bytes
                == "candidateApplicationAccessibleXattrsV1\0".len()
                    + 4
                    + self.count * 10
                    + self.name_bytes
                    + self.value_bytes
            && hex(&self.sha256, 64)
    }
}
impl RunFingerprint {
    fn valid(&self) -> bool {
        self.bytes <= 32 * 1024 * 1024
            && hex(&self.git_object_id, 40)
            && hex(&self.content_hash, 64)
    }
}
impl RunFile {
    fn valid(&self) -> bool {
        self.caller_accessible_xattrs.valid() && self.fingerprint.valid() && self.mode <= 0o7777
    }
}
impl RunDirectory {
    fn valid(&self) -> bool {
        self.caller_accessible_xattrs.valid() && self.mode <= 0o7777
    }
}
impl RunClaim {
    fn valid(&self, history: &ApplicationRunHistory, sequence: u64) -> bool {
        self.operation_id == history.operation_id
            && self.manifest_digest == history.manifest_digest
            && self.sequence == sequence
            && sequence < MAX_STEPS
            && self.change_index < 100_000
            && !self.path.is_empty()
            && self.path.len() <= 4096
            && !self.path.contains('\0')
            && self
                .retained_name
                .0
                .as_ref()
                .is_none_or(|s| !s.is_empty() && s.len() <= 4096 && !s.contains('\0'))
            && self.original.0.as_ref().is_none_or(RunFile::valid)
            && self.staged.0.as_ref().is_none_or(RunFile::valid)
            && self.after.0.as_ref().is_none_or(RunFingerprint::valid)
            && self.installed_mode.0.is_none_or(|mode| mode <= 0o777)
    }
}
impl RunObservation {
    fn valid(&self, history: &ApplicationRunHistory, sequence: u64) -> bool {
        self.claim.valid(history, sequence)
            && !self.directory_creation_identity_proven
            && self
                .opened_directory_metadata
                .0
                .as_ref()
                .is_none_or(|m| m.valid() && self.opened_directory.0.as_ref() == Some(&m.identity))
            && self.target.0.as_ref().is_none_or(RunFile::valid)
            && self.retained.0.as_ref().is_none_or(RunFile::valid)
            && self.failure.0.as_ref().is_none_or(|s| s.len() <= 4096)
    }
}
pub(crate) fn map_step(
    value: ApplicationStepHistory,
    history: &ApplicationRunHistory,
) -> Result<DisplayRunStep, String> {
    let claim: Option<RunClaim> = value
        .claim
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| FAILED)?;
    let observation: Option<RunObservation> = value
        .observation
        .map(serde_json::from_value)
        .transpose()
        .map_err(|_| FAILED)?;
    if value.sequence >= history.claim_count
        || value.observation_pending != (value.sequence >= history.observation_count)
        || claim
            .as_ref()
            .is_some_and(|c| !c.valid(history, value.sequence))
        || observation.as_ref().is_some_and(|o| {
            !o.valid(history, value.sequence) || claim.as_ref().is_some_and(|c| c != &o.claim)
        })
        || value.issues.len() > 2
        || value
            .issues
            .iter()
            .filter(|i| matches!(i, ApplicationStepIssue::UnverifiableClaim))
            .count()
            != usize::from(claim.is_none())
        || value
            .issues
            .iter()
            .filter(|i| matches!(i, ApplicationStepIssue::UnverifiableObservation))
            .count()
            != usize::from(!value.observation_pending && observation.is_none())
        || (value.observation_pending && observation.is_some())
    {
        return Err(FAILED.into());
    }
    Ok(DisplayRunStep {
        sequence: value.sequence,
        claim,
        observation,
        observation_pending: value.observation_pending,
        issues: value.issues,
    })
}
