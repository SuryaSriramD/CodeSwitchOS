//! Read-only native receipt discovery. Historical references cannot launch tools.
use crate::DesktopState;
use codeswitch_orchestrator::file_operations::evidence::{
    FileEvidenceReadRequest, FileEvidenceReadResult, FileEvidenceSearchRequest,
    FileEvidenceSearchResult,
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn search_file_evidence(
    state: State<'_, DesktopState>,
    request: FileEvidenceSearchRequest,
) -> Result<FileEvidenceSearchResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime.lock().map_err(|_| "File history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .search_file_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "File search was interrupted. Search again within the same project.".to_string())?
}

#[tauri::command]
pub async fn read_file_evidence(
    state: State<'_, DesktopState>,
    request: FileEvidenceReadRequest,
) -> Result<FileEvidenceReadResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime.lock().map_err(|_| "File history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_file_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The exact file evidence could not be read.".to_string())?
}
