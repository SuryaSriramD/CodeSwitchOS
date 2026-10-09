//! Complete archived handoff reference, not verification/settlement authority.
//! The owned accumulator is emitted only after the native fold proves all
//! ordinals and rechecks the exact header under its original scope gate.
use super::*;
use crate::direct_chat::continuation::{
    ContinuationCheckpoint, DenialPolicy, Preview, PreviewRequest,
};
fn hash(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
fn core_error(error: String) -> codeswitch_orchestrator::Error {
    codeswitch_orchestrator::Error::InvalidInput(error)
}
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryFoldRequest;
use codeswitch_storage::ordinary_archive::{
    ArchiveConversationView, ArchiveRecordRead, ArchiveTurnView,
};
const CONTEXT_BYTES: usize = 64 * 1024;
const SOURCE_BYTES: usize = 16 * 1024 * 1024;
const TOO_LARGE: &str = "The complete retained conversation exceeds the 64 KiB checkpoint context bound. No partial handoff was accepted.";

/// Historical source only. No stored phase/denial/settlement flag in this value
/// can enter a native handoff activation or verifier launch.
pub(in crate::direct_chat) struct HistoricalReference {
    pub context: String,
    pub digest: String,
    pub denials: DenialPolicy,
    pub omitted_turns: usize,
}
pub(in crate::direct_chat) fn source_reference(
    backend: &Backend,
    request: &PreviewRequest,
) -> Result<HistoricalReference> {
    let project = uuid(&request.project_id)?;
    let conversation = uuid(&request.conversation_id)?;
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    if !matches!(
        mode,
        codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode::Activated { .. }
    ) {
        return Err("Archived handoff source requires an authenticated archive.".into());
    }
    let result = backend
        .service
        .ordinary_history_fold(
            &backend.session,
            &backend.blobs,
            &OrdinaryHistoryFoldRequest {
                project_id: project,
                conversation_id: conversation,
                max_turns: 4096,
                max_bytes: SOURCE_BYTES,
            },
            |header| Context::new(header, request.target_provider).map_err(core_error),
            |context, turn| context.accept(turn).map_err(core_error),
        )
        .map_err(|e| e.to_string())?;
    let ArchiveRecordRead::Present(context) = result else {
        return Err(
            "Complete handoff source requires recovery; no partial checkpoint was prepared.".into(),
        );
    };
    let result = context.finish()?;
    if backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?
        != mode
    {
        return Err("Archived handoff source changed during inspection.".into());
    }
    Ok(result)
}
struct Context {
    header: ArchiveConversationView,
    fields: Vec<(String, String)>,
    newest_first: Vec<String>,
    remaining: u64,
    bytes: usize,
    denials: DenialPolicy,
}
impl Context {
    fn new(header: &ArchiveConversationView, target: ChatProvider) -> Result<Self> {
        let decoded = archive_codec::decode_conversation(header)?;
        let source = decoded.decoded().conversation_without_turns();
        if source.provider == target {
            return Err("Continue in this provider's existing native session.".into());
        }
        if header.record.last_turn_ordinal != header.record.closed_through_ordinal
            || (header.record.last_turn_ordinal == 0 && source.legacy_history.is_none())
        {
            return Err("Finish or stop the source response before preparing a handoff.".into());
        }
        let value = serde_json::json!({
            "source":source.id,"title":source.title,"sourceUpdatedAt":source.updated_at,
            "provider":source.provider,"workingCopy":source.working_copy,
            "importedReference":source.legacy_history,"inheritedCheckpoint":source.checkpoint,
            "turns":[],
        });
        let fields = value
            .as_object()
            .ok_or("Invalid handoff header")?
            .iter()
            .map(|(key, value)| {
                Ok((
                    key.clone(),
                    serde_json::to_string(value).map_err(|e| e.to_string())?,
                ))
            })
            .collect::<Result<Vec<_>>>()?;
        let bytes = render(&fields, &[]).len();
        if bytes > CONTEXT_BYTES {
            return Err(TOO_LARGE.into());
        }
        Ok(Self {
            header: header.clone(),
            fields,
            newest_first: vec![],
            bytes,
            remaining: header.record.last_turn_ordinal,
            denials: source
                .checkpoint
                .as_ref()
                .map(|p| p.denials.clone())
                .unwrap_or_default(),
        })
    }
    fn accept(mut self, value: &ArchiveTurnView) -> Result<Self> {
        if self.remaining == 0 || value.record.ordinal != self.remaining || !value.record.closed {
            return Err("Handoff history has a missing or changed original turn.".into());
        }
        let decoded = archive_codec::decode_turn(value, &self.header)?;
        let turn = decoded.decoded();
        if turn.phase.active() {
            return Err("An original handoff turn remains active.".into());
        }
        // Match reference()'s JSON Value serialization, including object key
        // order, rather than the DTO struct serializer's declaration order.
        let value = serde_json::to_value(turn).map_err(|e| e.to_string())?;
        let fragment = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        self.bytes = self
            .bytes
            .checked_add(fragment.len())
            .and_then(|n| n.checked_add(usize::from(!self.newest_first.is_empty())))
            .filter(|n| *n <= CONTEXT_BYTES)
            .ok_or(TOO_LARGE)?;
        for request in &turn.requests {
            if matches!(
                request.response,
                Some(RequestReply::Approval {
                    decision: provider::ApprovalDecision::Decline
                })
            ) {
                self.denials.commands |= request.kind == "command";
                self.denials.file_writes |= request.kind == "file";
            }
        }
        self.newest_first.push(fragment);
        self.remaining -= 1;
        Ok(self)
    }
    fn finish(self) -> Result<HistoricalReference> {
        if self.remaining != 0 {
            return Err("Complete handoff history is unavailable.".into());
        }
        let context = render(&self.fields, &self.newest_first);
        if context.len() != self.bytes || context.len() > CONTEXT_BYTES {
            return Err(TOO_LARGE.into());
        }
        codeswitch_storage::screen_bytes(context.as_bytes()).map_err(|_| "Known credential content was detected in conversation evidence; no checkpoint was exposed")?;
        Ok(HistoricalReference {
            digest: hash(context.as_bytes()),
            context,
            denials: self.denials,
            omitted_turns: 0,
        })
    }
}
fn render(fields: &[(String, String)], newest_first: &[String]) -> String {
    let mut output = String::from("{");
    for (index, (key, value)) in fields.iter().enumerate() {
        if index != 0 {
            output.push(',');
        }
        // Keys are the fixed JSON field names above, never source text.
        output.push('"');
        output.push_str(key);
        output.push_str("\":");
        if key == "turns" {
            output.push('[');
            for (index, fragment) in newest_first.iter().rev().enumerate() {
                if index != 0 {
                    output.push(',');
                }
                output.push_str(fragment);
            }
            output.push(']');
        } else {
            output.push_str(value);
        }
    }
    output.push('}');
    output
}
/// Known exact checkpoint lookup. A missing source+target alias is never filled
/// by searching discovery pages or choosing a similarly named handoff.
pub(in crate::direct_chat) fn checkpoint_receipt(
    backend: &Backend,
    project: Uuid,
    checkpoint: &ContinuationCheckpoint,
) -> Result<Preview> {
    let id = uuid(
        checkpoint
            .handoff_id
            .as_deref()
            .ok_or("The exact original handoff identity is unavailable")?,
    )?;
    let body = archive_codec::auxiliary::read(
        backend,
        project,
        archive_codec::auxiliary::Selector::Handoff { id },
    )?;
    let archive_codec::HistoricalDomain::Handoff(record) = body.decoded() else {
        return Err("Original handoff kind changed".into());
    };
    crate::direct_chat::continuation::historical_archive_preview(record, checkpoint)
}
#[cfg(test)]
#[path = "direct_chat_archive_continuation_tests.rs"]
mod tests;
