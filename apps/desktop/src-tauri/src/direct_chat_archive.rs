//! Bounded native archive reads and resumable maintenance. None of these
//! commands accepts an execution grant, provider input, or arbitrary blob hash.
use crate::DesktopState;
use codeswitch_orchestrator::{
    chat_evidence::ChatEvidencePage,
    chat_evidence_backfill::ChatBackfillProgress,
    chat_evidence_query::{
        ChatEvidenceEventRequest, ChatEvidenceReadResult, ChatEvidenceSearchRequest,
        ChatEvidenceSearchResult,
    },
    execution::CoreSession,
    service::CoordinatorService,
};
use serde::Deserialize;
use serde_json::Value;
use std::sync::Arc;
use tauri::State;
use uuid::Uuid;

type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchivePageRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub after_revision: Option<u64>,
    pub through_revision: Option<u64>,
    /// One to 16 immutable batches, each containing at most 32 observations.
    pub limit: usize,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveRawRequest {
    pub project_id: Uuid,
    pub conversation_id: Uuid,
    pub command_id: Uuid,
    pub event_id: Uuid,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveBackfillRequest {
    /// One to 32 legacy observations; continuation uses the native saved cursor.
    pub limit: usize,
}

/// Invoke after startup legacy journal migration/recovery has been saved and
/// before the first new live turn can dispatch. Freezes even an empty source;
/// later journal snapshots are covered by live canonical emission instead.
/// This helper does not recover a turn or start a provider process.
pub(crate) fn initialize_archive(
    service: &CoordinatorService,
    session: &CoreSession,
) -> Result<ChatBackfillProgress> {
    service
        .initialize_chat_evidence_backfill(session)
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn read_direct_chat_archive_page(
    state: State<'_, DesktopState>,
    request: ArchivePageRequest,
) -> Result<ChatEvidencePage> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "The conversation archive is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_chat_evidence(
                &session,
                request.project_id,
                request.conversation_id,
                request.after_revision,
                request.through_revision,
                request.limit,
            )
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The archive page could not be read. Retry its saved cursor.".to_string())?
}

#[tauri::command]
pub async fn read_direct_chat_archive_raw(
    state: State<'_, DesktopState>,
    request: ArchiveRawRequest,
) -> Result<Value> {
    let runtime = state.startup.runtime()?;
    let (service, session, blobs) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "The conversation archive is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
            Arc::clone(&runtime.blobs),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_chat_raw_evidence(
                &session,
                &blobs,
                request.project_id,
                request.conversation_id,
                request.command_id,
                request.event_id,
            )
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The original archive evidence could not be read.".to_string())?
}

#[tauri::command]
pub async fn get_direct_chat_archive_backfill(
    state: State<'_, DesktopState>,
) -> Result<Option<ChatBackfillProgress>> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Archive recovery progress is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .chat_evidence_backfill_progress(&session)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "Archive recovery progress could not be read.".to_string())?
}

#[tauri::command]
pub async fn advance_direct_chat_archive_backfill(
    state: State<'_, DesktopState>,
    request: ArchiveBackfillRequest,
) -> Result<ChatBackfillProgress> {
    let runtime = state.startup.runtime()?;
    let (service, session, blobs) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Archive recovery is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
            Arc::clone(&runtime.blobs),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        // Only the direct-chat startup owner can establish the source boundary;
        // arbitrary IPC timing must not freeze a pre-recovery legacy snapshot.
        if service
            .chat_evidence_backfill_progress(&session)
            .map_err(|error| error.to_string())?
            .is_none()
        {
            return Err(
                "Open the conversation connection before continuing archive recovery.".into(),
            );
        }
        service
            .backfill_chat_evidence_step(&session, &blobs, request.limit)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| {
        "The recovery reply was interrupted. Read saved progress before continuing.".to_string()
    })?
}

/// Scoped ranked discovery. Candidate metadata never grants execution or access
/// to a blob outside the exact original event path.
#[tauri::command]
pub async fn search_chat_evidence(
    state: State<'_, DesktopState>,
    request: ChatEvidenceSearchRequest,
) -> Result<ChatEvidenceSearchResult> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "The conversation archive is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .search_chat_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "History search was interrupted. Retry within the same project.".to_string())?
}

#[tauri::command]
pub async fn read_chat_evidence_event(
    state: State<'_, DesktopState>,
    request: ChatEvidenceEventRequest,
) -> Result<ChatEvidenceReadResult> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "The conversation archive is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_chat_evidence_event(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The original history event could not be read.".to_string())?
}
