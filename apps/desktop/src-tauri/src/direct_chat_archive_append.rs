//! Bind the actual prepared desktop input to one native first publication.
//! This adapter builds no request ID from renderer data and grants no inference.
use super::*;
use codeswitch_orchestrator::{
    ordinary_history::{
        NativeOrdinaryRequest, OrdinaryHistoryUpdateContent, PreparedOrdinaryHistoryAppend,
    },
    working_copy::WorkingCopyBinding,
};
use codeswitch_storage::{ordinary_archive::ArchiveAppendBaseline, BlobRef, BlobStore};
use std::path::Path;

pub(super) struct AppendInput<'a> {
    /// Exact SendRequest retained by native preparation, not a later IPC copy.
    pub original: &'a SendRequest,
    pub working_copy: &'a WorkingCopyBinding,
    pub working_copy_root: &'a Path,
    /// Explicit header with no history rows; append receives just one new turn.
    pub header: &'a Conversation,
    pub turn: &'a Turn,
}
fn builder_error(error: String) -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidInput(error)
}
fn body_reference(body: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(body)),
        size: body.len() as u64,
    }
}
pub(super) fn prepare(
    service: &Arc<CoordinatorService>,
    session: &CoreSession,
    blobs: &Arc<BlobStore>,
    native: NativeOrdinaryRequest,
    input: AppendInput<'_>,
) -> Result<PreparedOrdinaryHistoryAppend> {
    checked(
        uuid(&input.original.command_id)? == native.request_id()
            && uuid(&input.original.project_id)? == native.project_id()
            && input
                .original
                .conversation_id
                .as_ref()
                .is_none_or(|value| uuid(value).is_ok_and(|id| id == native.conversation_id())),
    )?;
    let descriptor = bytes(&serde_json::json!({
        "format": 1,
        "domain": "ordinary-chat-native-input",
        "input": input.original,
        "workingCopy": input.working_copy,
        "workingCopyRoot": input.working_copy_root,
        "conversationId": native.conversation_id(),
        "turnId": native.turn_id(),
    }))?;
    let settings = input.original.settings.clone().unwrap_or_default();
    service
        .prepare_ordinary_history_append(session, blobs, native, &descriptor, |source, identity| {
            let baseline = match source {
                ArchiveAppendBaseline::New {
                    epoch,
                    lifecycle_revision,
                    ..
                } => mutation::AppendBaseline::New {
                    epoch: *epoch,
                    lifecycle_revision: *lifecycle_revision,
                },
                ArchiveAppendBaseline::Existing {
                    header,
                    latest,
                    active,
                    ..
                } => mutation::AppendBaseline::Existing(mutation::ExistingConversation {
                    header,
                    latest,
                    active,
                }),
            };
            let planned = mutation::append(mutation::AppendInput {
                baseline,
                original: mutation::OriginalRequest {
                    identity,
                    provider: input.original.provider,
                    prompt: &input.original.prompt,
                    requested_settings: &settings,
                    parallel_enabled: input.original.parallel_enabled,
                    working_copy_id: input.original.working_copy_id.as_deref(),
                    working_copy: input.working_copy,
                    working_copy_root: input.working_copy_root,
                    selected_skill: input.original.selected_skill.as_ref(),
                    recall: input.original.recall.as_ref(),
                },
                header: input.header,
                turn: input.turn,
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
