//! The five local simulation transitions, with recoverable original metadata.
use crate::{native_activity::simulation_command as native, DesktopState};
use codeswitch_orchestrator::{
    simulation_commands::{SimulationOperation, SimulationRequest},
    AppSnapshot,
};
use tauri::State;
use uuid::Uuid;
#[tauri::command]
pub(crate) fn submit_simulation_command(
    state: State<'_, DesktopState>,
    request: SimulationRequest,
) -> Result<native::View, String> {
    let runtime = state.startup.runtime()?;
    native::submit(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) fn simulation_command_status(
    state: State<'_, DesktopState>,
    command_id: Uuid,
) -> Result<native::View, String> {
    native::status(&state.native_activity, command_id)
}
#[tauri::command]
pub(crate) fn simulation_command_tasks(
    state: State<'_, DesktopState>,
) -> Result<Vec<native::View>, String> {
    native::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn stop_simulation_command(
    state: State<'_, DesktopState>,
    command_id: Uuid,
) -> Result<(), String> {
    native::stop(&state.native_activity, command_id)
}
#[tauri::command]
pub(crate) fn acknowledge_simulation_command(
    state: State<'_, DesktopState>,
    command_id: Uuid,
    publication: Uuid,
) -> Result<(), String> {
    native::acknowledge(&state.native_activity, command_id, publication)
}
/// Backward compatible method names use the same original. Modern renderer calls
/// submit/status directly and retains controls if this response is delayed.
pub(crate) async fn legacy(
    state: &DesktopState,
    command_id: String,
    expected_revision: u64,
    operation: SimulationOperation,
) -> Result<AppSnapshot, String> {
    let command_id =
        Uuid::parse_str(&command_id).map_err(|_| "Simulation command identity is invalid")?;
    let runtime = state.startup.runtime()?;
    // An error may follow original admission. Never submit a second time.
    let initial = native::submit(
        &state.native_activity,
        &runtime,
        SimulationRequest {
            command_id,
            expected_revision,
            operation,
        },
    );
    let activity = std::sync::Arc::clone(&state.native_activity);
    tauri::async_runtime::spawn_blocking(move || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let mut first = Some(initial);
        loop {
            let view = match first.take() { Some(value) => value, None => native::status(&activity, command_id) };
            if let Ok(view) = view {
                if view.joined {
                    return view.snapshot.ok_or_else(|| view.error.unwrap_or_else(|| "Original simulation outcome is unavailable".into()));
                }
            }
            if std::time::Instant::now() >= deadline { return Err("Original simulation command remains retained. Inspect its status before starting another action.".into()); }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }).await.map_err(|_| "Original simulation observer is unavailable")?
}
