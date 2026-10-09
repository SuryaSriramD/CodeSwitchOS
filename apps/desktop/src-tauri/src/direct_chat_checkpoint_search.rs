//! Catalog title discovery has no body-text index, mutation or provider access.
//! Exact reads bind all source identities returned by the authenticated join.
use super::*;
use codeswitch_orchestrator::ordinary_history::{
    OrdinaryCheckpointSearch, OrdinaryCheckpointSelection,
};
use codeswitch_storage::ordinary_archive::{ArchiveCatalogQuery, ArchiveProvider};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchRequest {
    project_id: Uuid,
    query: String,
    provider: Option<ChatProvider>,
    conversation_id: Option<Uuid>,
    cursor: Option<String>,
    limit: usize,
}
#[derive(Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum SearchObservation {
    Available { page: OrdinaryCheckpointSearch<Hit> },
    Unavailable { reason: &'static str },
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hit {
    title: String,
    provider: ChatProvider,
    reference: Reference,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reference {
    project_id: Uuid,
    conversation_id: Uuid,
    checkpoint_command_id: Uuid,
    expected_digest: String,
    header_source: Source,
    handoff_source: Option<Source>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReadRequest {
    reference: Reference,
}
impl Reference {
    fn request(&self) -> Request {
        Request {
            project_id: self.project_id,
            conversation_id: self.conversation_id,
            checkpoint_command_id: self.checkpoint_command_id,
            expected_digest: self.expected_digest.clone(),
        }
    }
    pub(super) fn matches(&self, evidence: &Evidence) -> bool {
        self.project_id == evidence.project_id
            && self.conversation_id == evidence.conversation_id
            && self.checkpoint_command_id == evidence.checkpoint_command_id
            && self.expected_digest == evidence.content_sha256
            && self.header_source == evidence.header_source
            && self.handoff_source == evidence.handoff_source
    }
}
fn selected(header: &ArchiveConversationView) -> Result<Option<Request>> {
    let decoded = archive_codec::decode_conversation(header)?;
    let conversation = decoded.decoded().conversation_without_turns();
    let Some(cp) = &conversation.checkpoint else {
        return Ok(None);
    };
    let request = Request {
        project_id: header.record.project_id,
        conversation_id: header.record.conversation_id,
        checkpoint_command_id: uuid(&cp.command_id)?,
        expected_digest: cp.digest.clone(),
    };
    checkpoint(&request, header)?;
    Ok(Some(request))
}
pub(super) fn selection(header: &ArchiveConversationView) -> Result<OrdinaryCheckpointSelection> {
    let Some(request) = selected(header)? else {
        return Ok(OrdinaryCheckpointSelection::NotPresent);
    };
    Ok(match locator(&request, header)? {
        Some(id) => OrdinaryCheckpointSelection::Handoff(id),
        None => OrdinaryCheckpointSelection::HeaderOnly,
    })
}
pub(super) fn hit(
    header: &ArchiveConversationView,
    domain: Option<&ArchiveDomainView>,
) -> Result<Hit> {
    let request = selected(header)?.ok_or("The selected checkpoint is no longer present.")?;
    let Observation::Available { evidence } = project(&request, header, domain)? else {
        return Err("Checkpoint source is unavailable.".into());
    };
    let value = Hit {
        title: header.record.catalog.title.clone(),
        provider: match header.record.catalog.provider {
            ArchiveProvider::Codex => ChatProvider::Codex,
            ArchiveProvider::Claude => ChatProvider::Claude,
        },
        reference: Reference {
            project_id: evidence.project_id,
            conversation_id: evidence.conversation_id,
            checkpoint_command_id: evidence.checkpoint_command_id,
            expected_digest: evidence.content_sha256,
            header_source: evidence.header_source,
            handoff_source: evidence.handoff_source,
        },
    };
    codeswitch_storage::screen_bytes(&serde_json::to_vec(&value).map_err(|e| e.to_string())?)
        .map_err(|_| "Checkpoint title contains known credential content.")?;
    Ok(value)
}
pub(in crate::direct_chat) fn search(
    backend: &Backend,
    request: &SearchRequest,
) -> Result<SearchObservation> {
    require(
        !request.project_id.is_nil()
            && !request.query.trim().is_empty()
            && request.query.len() <= 256
            && !request.query.chars().any(char::is_control)
            && (1..=8).contains(&request.limit)
            && request.conversation_id.is_none_or(|id| !id.is_nil())
            && request.cursor.as_ref().is_none_or(|v| v.len() <= 8192),
    )?;
    let mode = backend
        .service
        .ordinary_history_mode(&backend.session)
        .map_err(|e| e.to_string())?;
    if !matches!(mode, OrdinaryHistoryMode::Activated { .. }) {
        return Ok(SearchObservation::Unavailable { reason: "Legacy or frozen checkpoint discovery is unavailable. No cached conversation fallback was used." });
    }
    let query = ArchiveCatalogQuery {
        project_ids: vec![request.project_id],
        query: request.query.clone(),
        provider: request.provider.map(|p| match p {
            ChatProvider::Codex => ArchiveProvider::Codex,
            ChatProvider::Claude => ArchiveProvider::Claude,
        }),
        conversation_id: request.conversation_id,
        cursor: request.cursor.clone(),
        limit: request.limit,
    };
    let value = backend
        .service
        .search_ordinary_history_checkpoints(
            &backend.session,
            &backend.blobs,
            &query,
            |h| selection(h).map_err(core_error),
            |h, d| hit(h, d).map_err(core_error),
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
        ArchiveRecordRead::Present(page) => SearchObservation::Available { page },
        ArchiveRecordRead::RecoveryRequired { .. } => SearchObservation::Unavailable { reason: "Original checkpoint discovery requires recovery. No cached or legacy results were substituted." },
    })
}
pub(in crate::direct_chat) fn exact(
    backend: &Backend,
    request: &ReadRequest,
) -> Result<Observation> {
    // A renderer reference only selects. Existing read() reauthenticates current
    // Core, project access, lifecycle and both exact original source records.
    let value = read(backend, &request.reference.request())?;
    if let Observation::Available { evidence } = &value {
        require(request.reference.matches(evidence))?;
    }
    Ok(value)
}
#[tauri::command]
pub async fn search_direct_chat_checkpoints(
    state: State<'_, DesktopState>,
    request: SearchRequest,
) -> Result<SearchObservation> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        search(&Backend::from_runtime(&runtime)?, &request)
    })
    .await
    .map_err(|_| "Checkpoint search failed")?
}
#[tauri::command]
pub async fn read_searched_direct_chat_checkpoint(
    state: State<'_, DesktopState>,
    request: ReadRequest,
) -> Result<Observation> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || exact(&Backend::from_runtime(&runtime)?, &request))
        .await
        .map_err(|_| "Checkpoint read failed")?
}
