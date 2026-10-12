//! Real IPC source selection precedes legacy ChatService construction. Saved
//! commands acknowledge only their original content; no sender is reconstructed.
use super::*;
use codeswitch_orchestrator::ordinary_history::{OrdinaryHistoryMode, OrdinaryHistoryOriginalView};
use codeswitch_storage::ordinary_archive::{ArchiveRecordRead, ExactRequestRead};

const FROZEN: &str =
    "Conversation migration is incomplete. The original request requires recovery.";
const REPLY: &str =
    "This archived reply requires its exact recorded original. No provider reply was sent.";

fn current(backend: &Backend) -> Result<OrdinaryHistoryMode> {
    backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|error| error.to_string())
}
fn unchanged(backend: &Backend, expected: OrdinaryHistoryMode) -> Result<()> {
    if current(backend)? == expected {
        Ok(())
    } else {
        Err(FROZEN.into())
    }
}

/// The fallback is invoked only after an affirmative Legacy observation. An
/// unavailable mode or any migrated request error must never open legacy state.
pub(in crate::direct_chat) fn send(
    backend: &Backend,
    request: &preparation::SubmitRequest,
    legacy: impl FnOnce() -> Result<Status>,
) -> Result<Status> {
    send_with_archive(backend, legacy, || {
        preparation::archive::recover_original(backend, request)
    })
}
/// Actual IPC supplies the retained native preparation/worker consumer. Mode is
/// observed before either closure and revalidated after the archive observation.
pub(in crate::direct_chat) fn send_with_archive(
    backend: &Backend,
    legacy: impl FnOnce() -> Result<Status>,
    archived: impl FnOnce() -> Result<Status>,
) -> Result<Status> {
    let mode = current(backend)?;
    match mode {
        OrdinaryHistoryMode::Legacy => legacy(),
        OrdinaryHistoryMode::Frozen { .. } => Err(FROZEN.into()),
        OrdinaryHistoryMode::Activated { .. } => {
            let status = archived()?;
            unchanged(backend, mode)?;
            Ok(status)
        }
    }
}

pub(in crate::direct_chat) fn reply(
    backend: &Backend,
    request: &ReplyRequest,
    legacy: impl FnOnce() -> Result<Status>,
) -> Result<Status> {
    let mode = current(backend)?;
    match mode {
        OrdinaryHistoryMode::Legacy => legacy(),
        OrdinaryHistoryMode::Frozen { .. } => Err(FROZEN.into()),
        OrdinaryHistoryMode::Activated { .. } => {
            let project = uuid(&request.project_id)?;
            let conversation = uuid(&request.conversation_id)?;
            let turn = uuid(&request.turn_id)?;
            uuid(&request.request_id)?;
            uuid(&request.command_id)?;
            let observed = backend
                .service
                .ordinary_history_turn_original(
                    &backend.session,
                    &backend.blobs,
                    project,
                    conversation,
                    turn,
                    |view| {
                        recorded_reply(view, request)
                            .map_err(codeswitch_orchestrator::Error::InvalidInput)
                    },
                )
                .map_err(|error| error.to_string())?;
            let ArchiveRecordRead::Present(status) = observed else {
                return Err(REPLY.into());
            };
            unchanged(backend, mode)?;
            Ok(status)
        }
    }
}
fn recorded_reply(view: &OrdinaryHistoryOriginalView, request: &ReplyRequest) -> Result<Status> {
    let header = decode_conversation(&view.conversation)?;
    let header = header.decoded().conversation_without_turns();
    let ExactRequestRead::Present {
        request: original,
        turn,
        body,
    } = &view.original
    else {
        return Err(REPLY.into());
    };
    checked(
        original.identity == turn.identity
            && original.identity.project_id.to_string() == request.project_id
            && original.identity.conversation_id.to_string() == request.conversation_id
            && original.identity.turn_id.to_string() == request.turn_id
            && body.len() as u64 == turn.body.size
            && format!("{:x}", Sha256::digest(body)) == turn.body.hash,
    )?;
    let decoded = exact_turn_body(body, &original.identity)?;
    let turn = decoded.decoded();
    let target = turn
        .requests
        .iter()
        .find(|target| target.id == request.request_id)
        .ok_or(REPLY)?;
    target.validate_reply(&request.response)?;
    if target.command_id.as_deref() != Some(request.command_id.as_str())
        || target.response.as_ref() != Some(&request.response)
    {
        return Err(REPLY.into());
    }
    // This acknowledges stored bytes, never delivery, provider activity or
    // settlement. Saved phase/answer state are not transmission authority.
    wire::recovered_reply(&original.identity, header.provider, turn.clone())
}
