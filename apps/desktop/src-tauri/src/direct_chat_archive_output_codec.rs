//! The application-installed output DTO function. It accepts only the source
//! provided by native original custody and has no storage or runtime callbacks.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    NativeOrdinaryOutputCodec, OrdinaryHistoryUpdateContent, OrdinaryOutputCodecBody,
    OrdinaryOutputCodecInput,
};
use codeswitch_storage::BlobRef;

pub(in crate::direct_chat) fn installed() -> NativeOrdinaryOutputCodec {
    NativeOrdinaryOutputCodec::new(encode)
}
fn encode(
    input: &OrdinaryOutputCodecInput<'_>,
) -> codeswitch_orchestrator::Result<OrdinaryOutputCodecBody> {
    encode_inner(input).map_err(codeswitch_orchestrator::Error::InvalidInput)
}
fn reference(bytes: &[u8]) -> BlobRef {
    BlobRef {
        hash: format!("{:x}", Sha256::digest(bytes)),
        size: bytes.len() as u64,
    }
}
fn encode_inner(input: &OrdinaryOutputCodecInput<'_>) -> Result<OrdinaryOutputCodecBody> {
    checked(
        input.effect_ordinal <= 1
            && input.frame_ordinal > 0
            && input.observed_at <= 9_007_199_254_740_991
            && !input.run.is_nil()
            && !input.source_id.is_nil()
            && !input.event_id.is_nil()
            && !input.native_session.is_empty()
            && input.native_session.len() <= 1024,
    )?;
    // Exact bytes are bounded and decoded by native custody before this call.
    // Checking them again uses the same preallocation bound as the live parser.
    checked(output::decode_native_frame(input.frame_bytes)? == *input.frame)?;
    let source = input.source;
    let decoded = decode_conversation(&source.conversation)?;
    let original_header = decoded.decoded().conversation_without_turns();
    let decoded_turn = decode_latest_turn(&source.latest, &source.conversation)?.ok_or(INVALID)?;
    let original_turn = decoded_turn.decoded();
    let copy = original_header.working_copy.as_ref().ok_or(INVALID)?;
    let root = original_header
        .working_copy_root
        .as_deref()
        .ok_or(INVALID)?;
    checked(
        original_header.provider == ChatProvider::Codex
            && root == input.working_copy_root
            && source.active.record.identity.as_ref() == Some(&source.original.identity)
            && source
                .latest
                .turn
                .as_ref()
                .is_some_and(|turn| !turn.record.closed)
            && original_header
                .native_session
                .as_ref()
                .is_none_or(|session| session.id == input.native_session),
    )?;
    let effect = if input.effect_ordinal == 0 {
        Effect::ProtocolObservation {
            source_event_id: Some(input.source_id.to_string()),
            value: input.frame.clone(),
        }
    } else {
        checked(
            input.frame["method"] == "item/completed"
                && input.frame["params"]["item"]["type"] == "agentMessage",
        )?;
        provider::codex_item::completed(root, &input.frame["params"]["item"]).ok_or(INVALID)?
    };
    let mut header = original_header.clone();
    let mut turn = original_turn.clone();
    let mut prepared = effects::prepare_output(&mut header, &mut turn, None, input.run, effect)?;
    header.updated_at = input.observed_at.max(header.updated_at);
    let evidence = prepared.evidence.as_mut().ok_or(INVALID)?;
    checked(evidence.observations.len() == 1)?;
    evidence.command_id = input.source_id;
    evidence.observations[0].event_id = input.event_id;
    evidence.observations[0].source_event_id = Some(input.source_id.to_string());
    evidence.identity.native_session_id = Some(input.native_session.into());
    // Ordinary mutation checks all original prompt/provider/settings/copy and
    // exact typed archive baselines; no caller candidate DTO is accepted here.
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
            recall: original_turn.recall.as_ref(),
        },
        header: &header,
        turn: mutation::TurnUpdate::Replace(&turn),
    })?;
    let head = reference(planned.header_body());
    let body = planned.turn_body().map(reference);
    let changes = planned.bind_staged_bodies(&head, body.as_ref())?;
    Ok(OrdinaryOutputCodecBody {
        content: OrdinaryHistoryUpdateContent {
            conversation_body: planned.header_body().to_vec(),
            turn_body: planned.turn_body().map(<[u8]>::to_vec),
            changes,
        },
        evidence: prepared.evidence.ok_or(INVALID)?,
        bookkeeping: prepared.bookkeeping,
    })
}
#[cfg(test)]
#[path = "direct_chat_archive_output_codec_tests.rs"]
mod tests;
