use super::DesktopState;
use crate::native_activity::project_selection as selection;
use codeswitch_orchestrator::{
    execution::CoreSession,
    service::{projects::*, CoordinatorService},
};
use std::sync::{Arc, Mutex};
use tauri::State;

// The sidebar and Projects page can request the same catalog together. Queue
// these short native operations instead of rejecting one as "another request".
static REQUEST_GATE: Mutex<()> = Mutex::new(());
fn queued_request<T>(operation: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let _request = REQUEST_GATE
        .lock()
        .map_err(|_| "Project requests are unavailable")?;
    operation()
}
async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    operation: impl FnOnce(&CoordinatorService, &CoreSession) -> codeswitch_orchestrator::Result<T>
        + Send
        + 'static,
) -> Result<T, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        queued_request(|| {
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
    let runtime = state.startup.runtime()?;
    selection::open(&state.native_activity, &runtime, request).await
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Barrier,
    };

    #[test]
    fn simultaneous_catalog_consumers_are_queued_without_busy_errors() {
        let start = Barrier::new(8);
        let running = AtomicUsize::new(0);
        let maximum = AtomicUsize::new(0);
        std::thread::scope(|threads| {
            let requests = (0..8)
                .map(|index| {
                    let (start, running, maximum) = (&start, &running, &maximum);
                    threads.spawn(move || {
                        start.wait();
                        queued_request(|| {
                            let count = running.fetch_add(1, Ordering::SeqCst) + 1;
                            maximum.fetch_max(count, Ordering::SeqCst);
                            std::thread::sleep(std::time::Duration::from_millis(1));
                            running.fetch_sub(1, Ordering::SeqCst);
                            Ok(index)
                        })
                    })
                })
                .collect::<Vec<_>>();
            for (index, request) in requests.into_iter().enumerate() {
                assert_eq!(request.join().unwrap().unwrap(), index);
            }
        });
        assert_eq!(maximum.load(Ordering::SeqCst), 1);
    }
}

#[tauri::command]
pub(crate) fn submit_project_selection(
    state: State<'_, DesktopState>,
    request: OpenProjectRequest,
) -> Result<selection::View, String> {
    let runtime = state.startup.runtime()?;
    selection::submit(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) fn get_project_selection(
    state: State<'_, DesktopState>,
    request: selection::Identity,
) -> Result<selection::View, String> {
    selection::status(&state.native_activity, request)
}
#[tauri::command]
pub(crate) fn list_project_selections(
    state: State<'_, DesktopState>,
) -> Result<Vec<selection::View>, String> {
    selection::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn stop_project_selection(
    state: State<'_, DesktopState>,
    request: selection::Identity,
) -> Result<selection::View, String> {
    selection::stop(&state.native_activity, request)
}
#[tauri::command]
pub(crate) fn acknowledge_project_selection(
    state: State<'_, DesktopState>,
    request: selection::Acknowledge,
) -> Result<(), String> {
    selection::acknowledge(&state.native_activity, request)
}

#[cfg(test)]
#[path = "../../../../crates/orchestrator/tests/support/project_selection.rs"]
mod project_selection_fixture;
#[cfg(test)]
pub(crate) use project_selection_fixture::ProjectSelectionFixture;
