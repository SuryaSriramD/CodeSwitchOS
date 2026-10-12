//! Actual checkpoint DTO projection reused by the selected export producer.
use super::*;

pub(crate) fn locator(
    project_id: Uuid,
    selected: &codeswitch_orchestrator::chat_export::ArchiveExportCheckpointSelector,
    header: &ArchiveConversationView,
) -> Result<Option<Uuid>> {
    super::locator(&export_request(project_id, selected), header)
}
pub(crate) fn projection(
    project_id: Uuid,
    selected: &codeswitch_orchestrator::chat_export::ArchiveExportCheckpointSelector,
    header: &ArchiveConversationView,
    handoff: Option<&ArchiveDomainView>,
) -> Result<Vec<u8>> {
    let Observation::Available { evidence } =
        project(&export_request(project_id, selected), header, handoff)?
    else {
        return Err("The exact selected checkpoint requires recovery.".into());
    };
    serde_json::to_vec(&evidence).map_err(|_| "The selected checkpoint cannot be encoded.".into())
}
fn export_request(
    project_id: Uuid,
    selected: &codeswitch_orchestrator::chat_export::ArchiveExportCheckpointSelector,
) -> Request {
    Request {
        project_id,
        conversation_id: selected.conversation_id,
        checkpoint_command_id: selected.checkpoint_command_id,
        expected_digest: selected.expected_digest.clone(),
    }
}

/// The same actual native DTO projection serves learning and future context.
pub(crate) fn learning_codec() -> codeswitch_orchestrator::learning::NativeCheckpointEvidenceCodec {
    codeswitch_orchestrator::learning::NativeCheckpointEvidenceCodec::new(
        |project, selected, header| {
            locator(project, selected, header).map_err(codeswitch_orchestrator::Error::InvalidState)
        },
        |project, selected, header, handoff| {
            projection(project, selected, header, handoff)
                .map_err(codeswitch_orchestrator::Error::InvalidState)
        },
    )
}
