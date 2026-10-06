//! Read-only native receipt discovery. Historical references cannot launch tools.
use crate::DesktopState;
use codeswitch_orchestrator::native_process_evidence_query::{
    NativeProcessEvidenceReadRequest, NativeProcessEvidenceReadResult,
    NativeProcessEvidenceSearchRequest, NativeProcessEvidenceSearchResult,
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn search_native_process_evidence(
    state: State<'_, DesktopState>,
    request: NativeProcessEvidenceSearchRequest,
) -> Result<NativeProcessEvidenceSearchResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Native process history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .search_native_process_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| {
        "Native process search was interrupted. Search again within the same project.".to_string()
    })?
}

#[tauri::command]
pub async fn read_native_process_evidence_batch(
    state: State<'_, DesktopState>,
    request: NativeProcessEvidenceReadRequest,
) -> Result<NativeProcessEvidenceReadResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Native process history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_native_process_evidence_batch(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The exact native process evidence could not be read.".to_string())?
}
