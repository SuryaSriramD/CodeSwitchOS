//! Display-only learning DTOs. All proposed data remains staged and unevaluated.
use codeswitch_orchestrator::{learning::*, project_history::*, skills::*};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

macro_rules! dto { ($name:ident { $($field:ident:$ty:ty),* $(,)? }) => {
    #[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    pub(crate) struct $name { $(pub $field:$ty),* }
}; }
dto!(LearningReservationRequest { read_id: Uuid });
dto!(LearningReadToken {
    broker_instance: Uuid,
    core_instance: Uuid,
    core_generation: u64,
    ticket: u64,
    read_id: Uuid
});
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LearningReadKind {
    Bundle,
    Prepare,
    Data,
}
dto!(LearningReadIdentity {
    token: LearningReadToken,
    kind: LearningReadKind,
    request_digest: String
});
dto!(LearningBundleRequest {
    identity: LearningReadIdentity,
    scope: SkillScope,
    input_hash: String,
    content: String
});
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LearningPrepareRequest {
    pub identity: LearningReadIdentity,
    pub draft: LearningDraft,
    #[serde(deserialize_with = "required_nullable")]
    pub bundle_preview_id: Option<Uuid>,
}
fn required_nullable<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(d)
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum LearningDataQuery {
    SourcesHistory(HistoryListRequest),
    SourceSections(HistoryReadRequest),
    SourcesSkills(LearningSkillsRequest),
    List(LearningListRequest),
    History(LearningHistoryRequest),
    Inspect(LearningCandidateRef),
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LearningSkillsRequest {
    pub scope: SkillScope,
    #[serde(deserialize_with = "required_nullable")]
    pub expected_registry_revision: Option<u64>,
    pub after: usize,
    pub limit: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LearningListRequest {
    pub project_id: Uuid,
    #[serde(deserialize_with = "required_nullable")]
    pub cursor: Option<String>,
    pub limit: usize,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LearningHistoryRequest {
    pub project_id: Uuid,
    pub proposal_id: Uuid,
    #[serde(deserialize_with = "required_nullable")]
    pub before: Option<u64>,
    pub limit: usize,
}
dto!(LearningDataRequest {
    identity: LearningReadIdentity,
    query: LearningDataQuery
});
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub(crate) enum LearningReadResult {
    Bundle(Box<SkillPreview>),
    Prepare(Box<LearningPreview>),
    SourcesHistory(Box<HistoryPage>),
    SourceSections(Box<HistoryReadView>),
    SourcesSkills(Box<SkillRegistryPage>),
    List(Box<LearningListPage>),
    History(Box<LearningVersionPage>),
    Inspect(Box<LearningInspection>),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LearningReadPhase {
    Running,
    Complete,
    Failed,
    Retired,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningReadView {
    pub identity: LearningReadIdentity,
    pub revision: u64,
    pub phase: LearningReadPhase,
    pub in_flight: bool,
    pub result: Option<LearningReadResult>,
    pub error_code: Option<&'static str>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum LearningStagePhase {
    Saving,
    Saved,
    Unconfirmed,
    NotEntered,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningStageView {
    pub request: StageLearningRequest,
    pub revision: u64,
    pub phase: LearningStagePhase,
    pub in_flight: bool,
    pub worker_entered: bool,
    pub preview_retained: bool,
    pub retry_available: bool,
    pub verified_absent: bool,
    pub receipt: Option<LearningReceipt>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningStageLookup {
    pub request: StageLearningRequest,
    pub operation: Option<LearningStageView>,
    pub receipt: Option<LearningReceipt>,
}
