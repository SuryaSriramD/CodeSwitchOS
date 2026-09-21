//! Read-only status IPC. The renderer supplies expected selection, never authority.
use super::DesktopState;
use std::sync::Arc;
use tauri::State;

#[tauri::command]
pub async fn get_supervisor_instructions(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::supervisor_instructions_desktop::SupervisorInstructionsRequest,
) -> Result<
    codeswitch_orchestrator::supervisor_instructions_desktop::SupervisorInstructionsPage,
    String,
> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Supervisor history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || service.supervisor_instructions_history(&session, &request))
        .await.map_err(|_| "Supervisor history could not be read. Refresh the production plan.")?
        .map_err(|_| "Supervisor history could not be verified for the current production selection. Refresh the plan and try again.".into())
}
