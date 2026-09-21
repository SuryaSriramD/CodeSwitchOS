//! Bounded read-only discovery; no supervisor request or provider is created.
use crate::DesktopState;
use codeswitch_orchestrator::supervisor_review_selection::{
    SupervisorReviewSelectionPage, SupervisorReviewSelectionRequest,
};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, LazyLock,
};
use tauri::State;
const UNAVAILABLE: &str =
    "Review triggers are unavailable. Refresh the current plan and try again.";
static READ_LANE: LazyLock<Arc<AtomicBool>> = LazyLock::new(|| Arc::new(AtomicBool::new(false)));
struct ReadPermit(Arc<AtomicBool>);
impl ReadPermit {
    fn acquire(lane: Arc<AtomicBool>) -> Result<Self, String> {
        lane.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| UNAVAILABLE.to_owned())?;
        Ok(Self(lane))
    }
}
impl Drop for ReadPermit {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}
#[tauri::command]
pub(crate) async fn get_supervisor_review_selection(
    state: State<'_, DesktopState>,
    request: SupervisorReviewSelectionRequest,
) -> Result<SupervisorReviewSelectionPage, String> {
    request
        .validate_shape()
        .map_err(|_| UNAVAILABLE.to_owned())?;
    let permit = ReadPermit::acquire(Arc::clone(&READ_LANE))?;
    let runtime = state.startup.runtime()?;
    let (service, session, application_lock) = {
        let runtime = runtime.lock().map_err(|_| UNAVAILABLE.to_owned())?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
            runtime
                ._application_lock
                .try_clone()
                .map_err(|_| UNAVAILABLE.to_owned())?,
        )
    };
    // The real worker owns both handles. Dropping its awaiting IPC future cannot
    // release the original lane or application lock while this read survives.
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        let _application_lock = application_lock;
        service
            .supervisor_review_selection(&session, &request)
            .map_err(|_| UNAVAILABLE.to_owned())
    })
    .await
    .map_err(|_| UNAVAILABLE.to_owned())?
}
#[cfg(test)]
#[path = "supervisor_review_selection_tests.rs"]
mod tests;
