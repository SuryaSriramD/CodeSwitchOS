//! Short metadata/commit work runs off the UI thread and retains application
//! ownership. No native helper, provider, mount or owner reconstruction occurs.
use super::DesktopState;
use codeswitch_orchestrator::workspace_jobs::{
    CancelUnstartedWorkspaceRequest, WorkspaceRecoveryPage, WorkspaceRecoveryReceiptView,
    WorkspaceRecoveryRequest,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tauri::State;
static WORKING: AtomicBool = AtomicBool::new(false);
struct RecoveryPermit;
impl RecoveryPermit {
    fn acquire() -> Result<Self, String> {
        WORKING.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| "Workspace recovery is still checking a request. Retry the receipt read when it finishes.".to_string())?;
        Ok(Self)
    }
}
impl Drop for RecoveryPermit {
    fn drop(&mut self) {
        WORKING.store(false, Ordering::Release);
    }
}

#[tauri::command]
pub async fn get_workspace_recovery(
    state: State<'_, DesktopState>,
    request: WorkspaceRecoveryRequest,
) -> Result<WorkspaceRecoveryPage, String> {
    let permit = RecoveryPermit::acquire()?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime.lock().map_err(|_| "Workspace recovery is unavailable")?;
            (Arc::clone(&held.service), Arc::clone(&held.execution_session), held._application_lock.try_clone().map_err(|_| "Application ownership could not be retained")?)
        };
        service.workspace_recovery(&session, &request).map_err(|_| "Recovery assessment is unavailable or changed. Refresh its current project and team.".to_string())
    }).await.map_err(|_| "Recovery inspection was interrupted. Refresh the assessment.".to_string())?
}
#[tauri::command]
pub async fn get_workspace_recovery_receipt(
    state: State<'_, DesktopState>,
    request: CancelUnstartedWorkspaceRequest,
) -> Result<WorkspaceRecoveryReceiptView, String> {
    let permit = RecoveryPermit::acquire()?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime.lock().map_err(|_| "Workspace recovery is unavailable")?;
            (Arc::clone(&held.service), Arc::clone(&held.execution_session), held._application_lock.try_clone().map_err(|_| "Application ownership could not be retained")?)
        };
        service.workspace_recovery_receipt(&session, &request).map_err(|_| "The saved receipt could not be checked in this project, team or revision. Refresh the assessment.".to_string())
    }).await.map_err(|_| "Receipt inspection was interrupted. Check its saved history again.".to_string())?
}
#[tauri::command]
pub async fn cancel_unstarted_workspace(
    state: State<'_, DesktopState>,
    request: CancelUnstartedWorkspaceRequest,
) -> Result<WorkspaceRecoveryReceiptView, String> {
    let permit = RecoveryPermit::acquire()?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime.lock().map_err(|_| "Workspace recovery is unavailable")?;
            (Arc::clone(&held.service), Arc::clone(&held.execution_session), held._application_lock.try_clone().map_err(|_| "Application ownership could not be retained")?)
        };
        service.cancel_unstarted_workspace(&session, &request).map_err(|_| "Cancellation was not acknowledged. Check the exact saved receipt before retrying; active or uncertain work remains fenced.".to_string())
    }).await.map_err(|_| "Cancellation acknowledgment was interrupted. Check the saved receipt before retrying.".to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_recovery_lane_releases_on_drop() {
        let permit = RecoveryPermit::acquire().unwrap();
        assert!(std::thread::spawn(RecoveryPermit::acquire)
            .join()
            .unwrap()
            .is_err());
        drop(permit);
        assert!(RecoveryPermit::acquire().is_ok());
    }
}
