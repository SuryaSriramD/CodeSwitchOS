//! Read-only native receipt discovery. Historical references cannot launch tools.
use crate::DesktopState;
use codeswitch_orchestrator::integration_check_evidence::{
    NativeCheckEvidenceReadRequest, NativeCheckEvidenceReadResult,
    NativeCheckEvidenceSearchRequest, NativeCheckEvidenceSearchResult,
};
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn search_native_check_evidence(
    state: State<'_, DesktopState>,
    request: NativeCheckEvidenceSearchRequest,
) -> Result<NativeCheckEvidenceSearchResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Native check history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .search_native_check_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| {
        "Native check search was interrupted. Search again within the same project.".to_string()
    })?
}

#[tauri::command]
pub async fn read_native_check_evidence(
    state: State<'_, DesktopState>,
    request: NativeCheckEvidenceReadRequest,
) -> Result<NativeCheckEvidenceReadResult, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Native check history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || {
        service
            .read_native_check_evidence(&session, &request)
            .map_err(|error| error.to_string())
    })
    .await
    .map_err(|_| "The exact native check evidence could not be read.".to_string())?
}
