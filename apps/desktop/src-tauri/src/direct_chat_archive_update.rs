//! Native adapter from authenticated bounded archive records to the actual
//! desktop DTO builder. It prepares content only, with no inference authority.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryHistoryUpdateContent, PreparedOrdinaryHistoryUpdate,
};
use codeswitch_storage::{BlobRef, BlobStore};

fn builder_error(error: String) -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidInput(error)
}
fn body_reference(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}

/// Callers retain the returned original operation through an uncertain save.
/// Neither a renderer-selected publication UUID nor a whole Journal is accepted.
/// A historical conversation without an authenticated original working-copy
/// binding remains inspectable, but cannot invent one through a content update.
pub(super) fn prepare<'a>(
    service: &'a CoordinatorService,
    session: &CoreSession,
    blobs: &'a BlobStore,
    header: &Conversation,
    original_request: Uuid,
    turn: mutation::TurnUpdate<'_>,
) -> Result<PreparedOrdinaryHistoryUpdate<'a>> {
    let project = uuid(&header.project_id)?;
    service
        .prepare_ordinary_history_update(session, blobs, project, original_request, |source| {
            let original_header =
                decode_conversation(&source.conversation).map_err(builder_error)?;
            let original_header = original_header.decoded().conversation_without_turns();
            let original_turn = decode_latest_turn(&source.latest, &source.conversation)
                .map_err(builder_error)?
                .ok_or_else(|| builder_error("The original latest turn is unavailable.".into()))?;
            let original_turn = original_turn.decoded();
            let copy = original_header.working_copy.as_ref().ok_or_else(|| {
                builder_error(
                    "The original conversation has no authenticated working-copy binding.".into(),
                )
            })?;
            let root = original_header
                .working_copy_root
                .as_deref()
                .ok_or_else(|| {
                    builder_error("The original working-copy location needs recovery.".into())
                })?;
            let planned = mutation::update(mutation::UpdateInput {
                baseline: mutation::ExistingConversation {
                    header: &source.conversation,
                    latest: &source.latest,
                    active: &source.active,
                },
                original: mutation::OriginalRequest {
                    identity: &source.original.identity,
                    provider: original_header.provider,
                    prompt: &original_turn.prompt,
                    requested_settings: &original_turn.requested_settings,
                    parallel_enabled: original_turn.parallel_enabled,
                    working_copy_id: original_turn.working_copy_id.as_deref(),
                    working_copy: copy,
                    working_copy_root: root,
                    selected_skill: original_turn.selected_skill.as_ref(),
                },
                header,
                turn,
            })
            .map_err(builder_error)?;
            let header_ref = body_reference(planned.header_body());
            let turn_ref = planned.turn_body().map(body_reference);
            let changes = planned
                .bind_staged_bodies(&header_ref, turn_ref.as_ref())
                .map_err(builder_error)?;
            Ok(OrdinaryHistoryUpdateContent {
                conversation_body: planned.header_body().to_vec(),
                turn_body: planned.turn_body().map(<[u8]>::to_vec),
                changes,
            })
        })
        .map_err(|error| error.to_string())
}
