use super::native::{LearningNativeObservation, LearningNativePin};
use crate::{
    project_history::{HistoryPin, HistorySource},
    skills::{SkillSource, SkillVersionRef},
};
use codeswitch_storage::BlobRef;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
macro_rules! dto { ($name:ident { $($field:ident:$ty:ty),* $(,)? }) => {
    #[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
    #[serde(rename_all="camelCase",deny_unknown_fields)]
    pub struct $name { $(pub $field:$ty),* }
}; }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningRisk {
    Low,
    Medium,
    High,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningState {
    StagedUnevaluated,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningAuthorKind {
    User,
}
dto!(LearningScope {
    expected_project_id: Uuid,
    expected_project_revision: u64
});
dto!(LearningCandidateRef {
    project_id: Uuid,
    proposal_id: Uuid,
    version: u64,
    candidate_digest: String
});
dto!(LearningAuthor {
    kind: LearningAuthorKind,
    core_instance: Uuid,
    core_generation: u64
});
dto!(LearningProcedure {
    applicability: String,
    preconditions: Vec<String>,
    inputs: Vec<String>,
    outputs: Vec<String>,
    steps: Vec<String>,
    verification: Vec<String>,
    failure_handling: Vec<String>,
    rollback: Vec<String>
});
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningContent {
    MemoryAdd {
        text: String,
    },
    SkillCreate {
        reference: SkillVersionRef,
        procedure: LearningProcedure,
    },
    SkillPatch {
        baseline: SkillVersionRef,
        reference: SkillVersionRef,
        procedure: LearningProcedure,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningEvidenceRequest {
    ImportedHistorySection { pin: HistoryPin },
    SkillVersion { reference: SkillVersionRef },
    NativeObservation { pin: LearningNativePin },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum LearningEvidence {
    NativeObservation {
        observation: LearningNativeObservation,
    },
    ImportedHistorySection {
        pin: HistoryPin,
        blob: BlobRef,
        import_source: HistorySource,
        section_event_id: String,
        section_event_sequence: u64,
        byte_start: usize,
        byte_end: usize,
    },
    SkillVersion {
        reference: SkillVersionRef,
        blob: BlobRef,
        import_source: SkillSource,
    },
}
dto!(LearningDraft {
    scope:LearningScope, proposal_id:Uuid, expected_version:u64, previous:Option<LearningCandidateRef>,
    title:String,rationale:String,confidence_basis_points:u16,risk:LearningRisk,
    content:LearningContent,evidence:Vec<LearningEvidenceRequest>
});
// Immutable proposed data. Risk/confidence are User declarations; no evaluation is implied.
dto!(LearningCandidate {
    project_id:Uuid,proposal_id:Uuid,version:u64,previous:Option<LearningCandidateRef>,
    title:String,rationale:String,confidence_basis_points:u16,risk:LearningRisk,
    content:LearningContent,evidence:Vec<LearningEvidence>,baseline:Option<LearningEvidence>,
    proposed_bundle:Option<BlobRef>,author:LearningAuthor,state:LearningState
});
dto!(LearningPreview {
    preview_id: Uuid,
    reference: LearningCandidateRef,
    candidate: LearningCandidate,
    metadata: BlobRef,
    inference_available: bool,
    evaluation_available: bool,
    promotion_available: bool,
    active: bool
});
dto!(StageLearningRequest {
    command_id: Uuid,
    scope: LearningScope,
    preview_id: Uuid,
    reference: LearningCandidateRef,
    expected_version: u64
});
dto!(LearningSource {
    command_id: String,
    event_id: String,
    event_sequence: u64,
    revision: u64
});
dto!(LearningReceipt { request:StageLearningRequest, source:LearningSource, metadata:BlobRef,
    proposed_bundle:Option<BlobRef>, previous:Option<LearningCandidateRef>, duplicate:bool,
    state:LearningState,inference_available:bool,evaluation_available:bool,promotion_available:bool,active:bool });
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningAvailability {
    Intact,
    Unavailable,
}
dto!(LearningEvidenceAvailability {
    evidence: LearningEvidence,
    availability: LearningAvailability
});
dto!(LearningInspection { receipt:LearningReceipt,candidate:Option<LearningCandidate>,
    candidate_bytes:LearningAvailability, proposed_bundle_bytes:Option<LearningAvailability>,
    evidence:Vec<LearningEvidenceAvailability>, baseline:Option<LearningEvidenceAvailability>,
    historical_data_only:bool,inference_available:bool,evaluation_available:bool,promotion_available:bool,active:bool });
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LearningHistoryIssue {
    MalformedKey,
    UnverifiableRecord,
}
dto!(LearningListItem { proposal_id:Option<Uuid>,receipt:Option<LearningReceipt>,issue:Option<LearningHistoryIssue> });
dto!(LearningListPage { project_id:Uuid,items:Vec<LearningListItem>,next_cursor:Option<String>,non_atomic:bool });
dto!(LearningVersionPage { project_id:Uuid,proposal_id:Uuid,items:Vec<LearningReceipt>,next_before:Option<u64> });
