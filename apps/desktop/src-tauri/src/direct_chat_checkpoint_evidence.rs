//! Exact selected checkpoint evidence. This is a child of continuation so its
//! validator uses the actual private HandoffRecord, never a parallel schema.
use super::*;
#[path = "direct_chat_checkpoint_export.rs"]
pub(crate) mod export;
#[path = "direct_chat_checkpoint_search.rs"]
pub(crate) mod search;
use codeswitch_orchestrator::ordinary_history::OrdinaryHistoryMode;
use codeswitch_storage::ordinary_archive::{
    ArchiveConversationView, ArchiveDomainView, ArchiveRecordRead,
};

const SCHEMA: &str = "codeswitchos.continuation-checkpoint.evidence.v1";
const MAX_CONTENT: usize = 96 * 1024;
const MAX_OUTPUT: usize = 512 * 1024;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    project_id: Uuid,
    conversation_id: Uuid,
    checkpoint_command_id: Uuid,
    expected_digest: String,
}
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Observation {
    Available { evidence: Box<Evidence> },
    Unavailable { reason: &'static str },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    schema: &'static str,
    project_id: Uuid,
    conversation_id: Uuid,
    checkpoint_command_id: Uuid,
    checkpoint_schema_version: u32,
    handoff_id: Option<Uuid>,
    source_conversation_id: String,
    source_provider: ChatProvider,
    target_provider: ChatProvider,
    content: String,
    content_sha256: String,
    recorded_omitted_turns: usize,
    recorded_omissions: Vec<String>,
    recorded_denials: DenialPolicy,
    header_source: Source,
    handoff_source: Option<Source>,
    interpretation: &'static str,
    raw_provider_evidence_available: bool,
    execution_available: bool,
    omissions: Vec<&'static str>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Source {
    epoch: Uuid,
    revision: String,
    lifecycle_revision: String,
    canonical_body_sha256: String,
    canonical_body_bytes: String,
}
fn source<T>(value: &codeswitch_storage::ordinary_archive::ArchiveBodyView<T>) -> Source {
    Source {
        epoch: value.epoch,
        revision: value.revision.to_string(),
        lifecycle_revision: value.lifecycle_revision.to_string(),
        canonical_body_sha256: hash(&value.body),
        canonical_body_bytes: value.body.len().to_string(),
    }
}
fn require(value: bool) -> Result<()> {
    if value {
        Ok(())
    } else {
        Err(
            "The exact stored checkpoint requires recovery; no substitute preview was selected."
                .into(),
        )
    }
}
impl Request {
    fn validate(&self) -> Result<()> {
        require(
            !self.project_id.is_nil()
                && !self.conversation_id.is_nil()
                && !self.checkpoint_command_id.is_nil()
                && self.expected_digest.len() == 64
                && self
                    .expected_digest
                    .bytes()
                    .all(|v| v.is_ascii_digit() || (b'a'..=b'f').contains(&v)),
        )
    }
}
fn checkpoint(request: &Request, header: &ArchiveConversationView) -> Result<Conversation> {
    request.validate()?;
    require(
        header.revision > 0
            && !header.epoch.is_nil()
            && header.record.project_id == request.project_id
            && header.record.conversation_id == request.conversation_id,
    )?;
    let decoded = archive_codec::decode_conversation(header)?;
    let conversation = decoded.decoded().conversation_without_turns();
    let checkpoint = conversation
        .checkpoint
        .as_ref()
        .ok_or("This conversation has no retained checkpoint evidence.")?;
    require(
        checkpoint.command_id == request.checkpoint_command_id.to_string()
            && checkpoint.digest == request.expected_digest
            && checkpoint.schema_version <= 2
            && !checkpoint.content.is_empty()
            && checkpoint.content.len() <= MAX_CONTENT
            && hash(checkpoint.content.as_bytes()) == checkpoint.digest,
    )?;
    codeswitch_storage::screen_bytes(checkpoint.content.as_bytes())
        .map_err(|_| "Known credential content was detected; no checkpoint preview was exposed.")?;
    Ok(conversation.clone())
}
fn locator(request: &Request, header: &ArchiveConversationView) -> Result<Option<Uuid>> {
    let conversation = checkpoint(request, header)?;
    let checkpoint = conversation
        .checkpoint
        .as_ref()
        .ok_or("Checkpoint unavailable")?;
    if checkpoint.schema_version == 2 {
        let id = checkpoint
            .handoff_id
            .as_deref()
            .ok_or("The original checkpoint handoff is unavailable.")?;
        Ok(Some(uuid(id)?))
    } else {
        require(checkpoint.handoff_id.is_none())?;
        Ok(None)
    }
}
fn project(
    request: &Request,
    header: &ArchiveConversationView,
    domain: Option<&ArchiveDomainView>,
) -> Result<Observation> {
    let conversation = checkpoint(request, header)?;
    let checkpoint = conversation
        .checkpoint
        .as_ref()
        .ok_or("Checkpoint unavailable")?;
    let handoff = locator(request, header)?;
    let mut omissions = vec![
        "This is stored checkpoint content, not original provider wire evidence.",
        "Recorded verifier, account, runtime and settlement fields were not revalidated and grant no execution authority.",
        "Repository snapshots, complete conversation history and other checkpoint records are not included.",
        "Original canonical header and handoff bytes are identified by their hashes; interpreted defaults are not claimed as original fields.",
    ];
    let mut recorded_omissions = Vec::new();
    let handoff_source = match (handoff, domain) {
        (Some(id), Some(domain)) => {
            require(
                domain.epoch == header.epoch
                    && domain.lifecycle_revision == header.lifecycle_revision,
            )?;
            let decoded = archive_codec::auxiliary::decode_exact(
                request.project_id,
                &archive_codec::auxiliary::Selector::Handoff { id },
                domain,
            )?;
            let archive_codec::HistoricalDomain::Handoff(record) = decoded.decoded() else {
                return Err("The original checkpoint domain changed kind.".into());
            };
            require(
                record.id == id.to_string()
                    && record.project_id == request.project_id.to_string()
                    && record.activated_conversation.as_deref() == Some(conversation.id.as_str())
                    && conversation.working_copy.as_ref() == Some(&record.binding)
                    && record
                        .commands
                        .values()
                        .filter(|kind| kind.as_str() == "create")
                        .count()
                        == 1,
            )?;
            // Saved verified/settled flags remain historical text. This function
            // checks exact receipt/body correspondence and returns no capability.
            historical_archive_preview(record, checkpoint)?;
            recorded_omissions = record.omissions.clone();
            Some(source(domain))
        }
        (None, None) => {
            omissions.push("This older checkpoint is authenticated only as content in its conversation header; no original handoff receipt is available.");
            None
        }
        _ => return Err("The exact checkpoint handoff body is unavailable.".into()),
    };
    let evidence = Evidence {
        schema: SCHEMA,
        project_id: request.project_id,
        conversation_id: request.conversation_id,
        checkpoint_command_id: request.checkpoint_command_id,
        checkpoint_schema_version: checkpoint.schema_version,
        handoff_id: handoff,
        source_conversation_id: checkpoint.source_conversation_id.clone(),
        source_provider: checkpoint.source_provider,
        target_provider: checkpoint.target_provider,
        content: checkpoint.content.clone(),
        content_sha256: checkpoint.digest.clone(),
        recorded_omitted_turns: checkpoint.omitted_turns,
        recorded_omissions,
        recorded_denials: checkpoint.denials.clone(),
        header_source: source(header),
        handoff_source,
        interpretation: "historicalDtoWithLegacyDefaults",
        raw_provider_evidence_available: false,
        execution_available: false,
        omissions,
    };
    let observation = Observation::Available {
        evidence: Box::new(evidence),
    };
    let encoded = serde_json::to_vec(&observation).map_err(|e| e.to_string())?;
    require(encoded.len() <= MAX_OUTPUT)?;
    codeswitch_storage::screen_bytes(&encoded)
        .map_err(|_| "Known credential content was detected; no checkpoint preview was exposed.")?;
    Ok(observation)
}
fn read(backend: &Backend, request: &Request) -> Result<Observation> {
    request.validate()?;
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    let reason = match mode {
        OrdinaryHistoryMode::Legacy => {
            Some("Legacy checkpoint source is not authenticated by this reader.")
        }
        OrdinaryHistoryMode::Frozen { .. } => {
            Some("Checkpoint migration remains frozen; original source recovery is required.")
        }
        OrdinaryHistoryMode::Activated { .. } => None,
    };
    if let Some(reason) = reason {
        return Ok(Observation::Unavailable { reason });
    }
    let value = backend
        .service
        .ordinary_history_checkpoint(
            &backend.session,
            &backend.blobs,
            request.project_id,
            request.conversation_id,
            |header| locator(request, header).map_err(core_error),
            |header, domain| project(request, header, domain).map_err(core_error),
        )
        .map_err(|e| e.to_string())?;
    require(
        backend
            .service
            .ordinary_history_mode(&backend.session)
            .map_err(|e| e.to_string())?
            == mode,
    )?;
    Ok(match value {
        ArchiveRecordRead::Present(value) => value,
        ArchiveRecordRead::RecoveryRequired { .. } => Observation::Unavailable { reason: "The exact original checkpoint source requires recovery. No legacy or latest-content fallback was used." },
    })
}
#[tauri::command]
pub async fn read_direct_chat_checkpoint_evidence(
    state: State<'_, DesktopState>,
    request: Request,
) -> Result<Observation> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let backend = Backend::from_runtime(&runtime)?;
        read(&backend, &request)
    })
    .await
    .map_err(|_| "Checkpoint evidence inspection failed")?
}

#[cfg(test)]
#[path = "direct_chat_checkpoint_evidence_tests.rs"]
mod tests;
