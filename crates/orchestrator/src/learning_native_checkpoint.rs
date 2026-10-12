//! Reuse the application's actual checkpoint codec for explicitly selected
//! learning evidence. No parallel interpretation or persisted codec authority.
use super::*;
use crate::chat_export::{
    ArchiveExportCheckpointSelector, ArchiveExportCheckpointSource, ArchiveExportCheckpointSources,
};
use codeswitch_storage::{
    ordinary_archive::{ArchiveConversationView, ArchiveDomainView, ArchiveRecordRead},
    DispatchGuard,
};

const MAX_SOURCE_BYTES: u64 = 128 * 1024;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningCheckpointReference {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub checkpoint_command_id: Uuid,
    pub expected_digest: String,
    pub header_source: ArchiveExportCheckpointSource,
    pub handoff_source: Option<ArchiveExportCheckpointSource>,
}
impl LearningCheckpointReference {
    pub fn source_bytes(&self) -> Result<u64> {
        self.header_source
            .canonical_body_bytes
            .parse::<u64>()
            .ok()
            .and_then(|n| {
                self.handoff_source.as_ref().map_or(Some(n), |s| {
                    n.checked_add(s.canonical_body_bytes.parse().ok()?)
                })
            })
            .filter(|n| *n > 0 && *n <= MAX_SOURCE_BYTES)
            .ok_or_else(invalid)
    }
    fn sources(&self) -> ArchiveExportCheckpointSources {
        ArchiveExportCheckpointSources {
            header: self.header_source.clone(),
            handoff: self.handoff_source.clone(),
        }
    }
    fn selector(&self) -> ArchiveExportCheckpointSelector {
        ArchiveExportCheckpointSelector {
            conversation_id: self.conversation_id,
            checkpoint_command_id: self.checkpoint_command_id,
            expected_digest: self.expected_digest.clone(),
            expected_sources: Some(self.sources()),
        }
    }
}
type Locate =
    fn(Uuid, &ArchiveExportCheckpointSelector, &ArchiveConversationView) -> Result<Option<Uuid>>;
type Project = fn(
    Uuid,
    &ArchiveExportCheckpointSelector,
    &ArchiveConversationView,
    Option<&ArchiveDomainView>,
) -> Result<Vec<u8>>;
/// Only native application composition can provide these pure function pointers.
/// It contains no state, renderer callbacks or deserialization implementation.
#[derive(Clone, Copy)]
pub struct NativeCheckpointEvidenceCodec {
    locate: Locate,
    project: Project,
}
impl NativeCheckpointEvidenceCodec {
    pub fn new(locate: Locate, project: Project) -> Self {
        Self { locate, project }
    }
}
pub(super) fn validate_reference(r: &LearningCheckpointReference) -> Result<()> {
    if r.project_id.is_nil()
        || r.conversation_id.is_nil()
        || r.checkpoint_command_id.is_nil()
        || !digest(&r.expected_digest)
        || !r.sources().valid()
    {
        return Err(invalid());
    }
    r.source_bytes()?;
    Ok(())
}
pub(super) fn validate_projection(
    r: &LearningCheckpointReference,
    value: &serde_json::Value,
) -> Result<()> {
    if value["schema"] != "codeswitchos.continuation-checkpoint.evidence.v1"
        || value["projectId"] != r.project_id.to_string()
        || value["conversationId"] != r.conversation_id.to_string()
        || value["checkpointCommandId"] != r.checkpoint_command_id.to_string()
        || value["contentSha256"] != r.expected_digest
        || value["headerSource"] != serde_json::to_value(&r.header_source).map_err(persist)?
        || value["handoffSource"] != serde_json::to_value(&r.handoff_source).map_err(persist)?
        || value["executionAvailable"] != false
        || value["rawProviderEvidenceAvailable"] != false
        || value["content"]
            .as_str()
            .is_none_or(|s| format!("{:x}", Sha256::digest(s.as_bytes())) != r.expected_digest)
    {
        return Err(invalid());
    }
    Ok(())
}
pub(super) fn resolve(
    service: &CoordinatorService,
    gate: &DispatchGuard<'_>,
    session: &CoreSession,
    blobs: &BlobStore,
    project: Uuid,
    reference: &LearningCheckpointReference,
) -> Result<LearningNativeObservation> {
    validate_reference(reference)?;
    if reference.project_id != project {
        return Err(invalid());
    }
    let codec = service.checkpoint_evidence_codec.ok_or_else(|| Error::InvalidState("The native checkpoint evidence codec is unavailable. No substitute evidence was selected.".into()))?;
    let lifecycle = crate::project_lifecycle::active_project_fence(&service.store, project)?;
    let selected = reference.selector();
    let captured = service.ordinary_history_checkpoint_bounded_with_dispatch(gate, session, blobs, project,         reference.conversation_id,
        (reference.header_source.canonical_body_bytes.parse().map_err(persist)?,
            reference.handoff_source.as_ref().map(|v| v.canonical_body_bytes.parse::<u64>()).transpose().map_err(persist)?.unwrap_or(0)),
        |header| (codec.locate)(project, &selected, header),
        |header, handoff| {
            reference.sources().require_matches(header, handoff)?;
            let bytes = (codec.project)(project, &selected, header, handoff)?;
            if bytes.is_empty() || bytes.len() > native::MAX_BYTES { return Err(Error::InvalidState("The complete checkpoint evidence exceeds the 16 KiB learning limit. No excerpt was selected.".into())); }
            let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(persist)?;
            validate_projection(reference, &value)?;
            serde_json::to_string(&value).map_err(persist)
        })?;
    let ArchiveRecordRead::Present(context) = captured else {
        return Err(Error::InvalidState(
            "The exact checkpoint sources require recovery. No saved copy was substituted.".into(),
        ));
    };
    let result = LearningNativeObservation {
        format: 1, project_id: project, lifecycle_generation: lifecycle.generation,
        pin: LearningNativePin::Checkpoint { reference: Box::new(reference.clone()) },
        context_digest: format!("{:x}", Sha256::digest(context.as_bytes())), context,
        omissions: vec!["Exact native interpretation of the selected historical checkpoint. Provider statements remain claims; the checkpoint does not establish current repository state, completed checks or writer settlement. Original recorded omissions and denials are preserved in the complete observation.".into(),
            "No repository snapshot, raw provider transcript, runtime credential or continuation authority is included. Larger checkpoint observations are refused whole.".into()],
        execution_available: false,
    };
    native::validate(&result)?;
    Ok(result)
}
