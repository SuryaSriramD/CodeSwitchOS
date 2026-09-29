//! Thin IPC over the existing encrypted store owner.
use super::DesktopState;
use codeswitch_orchestrator::editor_recovery::{EditorCheckpointRequest, EditorRecoveryView};
use serde::Deserialize;
use tauri::State;
use uuid::Uuid;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpenRecovery {
    renderer_id: Uuid,
}
#[tauri::command]
pub async fn editor_recovery_open(
    state: State<'_, DesktopState>,
    request: OpenRecovery,
) -> Result<EditorRecoveryView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = runtime
            .lock()
            .map_err(|_| "Editor recovery is unavailable")?;
        runtime
            .service
            .open_editor_recovery(&runtime.execution_session, request.renderer_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn editor_recovery_checkpoint(
    state: State<'_, DesktopState>,
    request: EditorCheckpointRequest,
) -> Result<EditorRecoveryView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let runtime = runtime
            .lock()
            .map_err(|_| "Editor recovery is unavailable")?;
        runtime
            .service
            .checkpoint_editor_recovery(&runtime.execution_session, &request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}
