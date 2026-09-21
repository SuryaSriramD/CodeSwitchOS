//! One bounded inspection at a time; no runtime/UI mutex spans repository IO.
use super::DesktopState;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use tauri::State;
static READING: AtomicBool = AtomicBool::new(false);
struct ReadPermit;
impl ReadPermit {
    fn acquire() -> Result<Self, String> {
        READING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| {
                "Another project inspection is still finishing. Retry when it completes."
                    .to_string()
            })?;
        Ok(Self)
    }
}
impl Drop for ReadPermit {
    fn drop(&mut self) {
        READING.store(false, Ordering::Release);
    }
}
#[tauri::command]
pub async fn get_project_diff(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_diff_desktop::ProjectDiffRequest,
) -> Result<codeswitch_orchestrator::project_diff_desktop::ProjectDiffView, String> {
    let permit = ReadPermit::acquire()?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime.lock().map_err(|_| "Project diff is unavailable")?;
            (
                Arc::clone(&held.service),
                Arc::clone(&held.execution_session),
                held._application_lock
                    .try_clone()
                    .map_err(|_| "Application ownership could not be retained")?,
            )
        };
        service
            .project_diff(&session, &request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Project inspection was interrupted; refresh its changed-file list".to_string())?
}
#[tauri::command]
pub async fn get_project_file_diff(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_diff_desktop::ProjectFileDiffRequest,
) -> Result<codeswitch_orchestrator::project_diff_desktop::ProjectFileDiffView, String> {
    let permit = ReadPermit::acquire()?;
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let (service, session, _application_lock) = {
            let held = runtime.lock().map_err(|_| "Project diff is unavailable")?;
            (
                Arc::clone(&held.service),
                Arc::clone(&held.execution_session),
                held._application_lock
                    .try_clone()
                    .map_err(|_| "Application ownership could not be retained")?,
            )
        };
        service
            .project_file_diff(&session, &request)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "File inspection was interrupted; refresh its changed-file list".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inspection_permit_is_exclusive_and_releases_without_runtime_lock() {
        let held = ReadPermit::acquire().unwrap();
        assert!(std::thread::spawn(ReadPermit::acquire)
            .join()
            .unwrap()
            .is_err());
        drop(held);
        assert!(ReadPermit::acquire().is_ok());
    }
}
