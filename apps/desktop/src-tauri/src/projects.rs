use super::DesktopState;
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::{projects::*, CoordinatorService},
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tauri::State;

static BUSY: AtomicBool = AtomicBool::new(false);
struct Permit;
impl Drop for Permit {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::Release);
    }
}
async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    operation: impl FnOnce(&CoordinatorService, &CoreSession) -> codeswitch_orchestrator::Result<T>
        + Send
        + 'static,
) -> Result<T, String> {
    BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .map_err(|_| {
            "Another project request is finishing. Refresh before retrying.".to_string()
        })?;
    let permit = Permit;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime
                .lock()
                .map_err(|_| "Project records are unavailable")?;
            (
                Arc::clone(&held.service),
                Arc::clone(&held.execution_session),
                held._application_lock
                    .try_clone()
                    .map_err(|_| "Application ownership could not be retained")?,
            )
        };
        operation(&service, &session).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| {
        "Project request was interrupted. Check its saved outcome before retrying.".to_string()
    })?
}
#[tauri::command]
pub async fn get_project_catalog(
    state: State<'_, DesktopState>,
) -> Result<ProjectCatalogView, String> {
    run(state, |service, session| service.project_catalog(session)).await
}
#[tauri::command]
pub async fn open_local_project(
    state: State<'_, DesktopState>,
    request: OpenProjectRequest,
) -> Result<ProjectOpenReceipt, String> {
    run(state, move |service, session| {
        service.open_project(session, &request)
    })
    .await
}
#[tauri::command]
pub async fn get_project_open_receipt(
    state: State<'_, DesktopState>,
    request: OpenProjectRequest,
) -> Result<Option<ProjectOpenReceipt>, String> {
    run(state, move |service, session| {
        service.project_open_receipt(session, &request)
    })
    .await
}
#[tauri::command]
pub async fn get_project_evidence(
    state: State<'_, DesktopState>,
    request: ProjectEvidenceRequest,
) -> Result<ProjectEvidenceView, String> {
    run(state, move |service, session| {
        service.project_evidence(session, &request)
    })
    .await
}
