//! Read-only current-provider metadata IPC. No activation or runtime probing.
use crate::{native_activity::provider_connections as native, DesktopState};
use tauri::State;
use uuid::Uuid;
#[tauri::command]
pub(crate) fn submit_provider_connection_inspection(
    state: State<'_, DesktopState>,
    request_id: Uuid,
) -> Result<native::View, String> {
    let runtime = state.startup.runtime()?;
    native::submit(&state.native_activity, &runtime, request_id)
}
#[tauri::command]
pub(crate) fn provider_connection_inspection_status(
    state: State<'_, DesktopState>,
    request_id: Uuid,
) -> Result<native::View, String> {
    native::status(&state.native_activity, request_id)
}
#[tauri::command]
pub(crate) fn provider_connection_inspection_tasks(
    state: State<'_, DesktopState>,
) -> Result<Vec<native::View>, String> {
    native::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn stop_provider_connection_inspection(
    state: State<'_, DesktopState>,
    request_id: Uuid,
) -> Result<(), String> {
    native::stop(&state.native_activity, request_id)
}
#[tauri::command]
pub(crate) fn acknowledge_provider_connection_inspection(
    state: State<'_, DesktopState>,
    request_id: Uuid,
    publication: Uuid,
) -> Result<(), String> {
    native::acknowledge(&state.native_activity, request_id, publication)
}
