//! Read-only planning from the original joined verification owner. No new
//! verification, enrollment, manifest fetch, download or installation happens.
use super::*;
use codeswitch_orchestrator::release_update::UpdatePlan;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PlanningStage {
    NotStarted,
    Verifying,
    Unavailable,
    Observed,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlanningStatus {
    request_id: Uuid,
    stage: PlanningStage,
    plan: Option<UpdatePlan>,
    observation_is_historical: bool,
    download_available: bool,
    installation_available: bool,
}
impl PlanningStatus {
    fn new(request: Uuid, stage: PlanningStage) -> Self {
        Self {
            request_id: request,
            stage,
            plan: None,
            observation_is_historical: true,
            download_available: false,
            installation_available: false,
        }
    }
}

impl RetainedIdentity {
    fn plan_current(&self) -> Result<PlanningStatus> {
        // Inspect may join only the actual finished original handle. It never
        // waits for a running worker, and its serialized status is not proof.
        self.inspect()?;
        {
            let thread = self.thread.lock().map_err(|_| UNAVAILABLE)?;
            if !thread.attempted || thread.failed {
                return Ok(PlanningStatus::new(
                    self.request,
                    PlanningStage::Unavailable,
                ));
            }
            if !thread.joined || thread.original.is_some() {
                return Ok(PlanningStatus::new(self.request, PlanningStage::Verifying));
            }
        }
        if self.stop.is_cancelled() {
            return Ok(PlanningStatus::new(
                self.request,
                PlanningStage::Unavailable,
            ));
        }
        // Release thread/status locks before verifier -> exact Store dispatch.
        // Stop is independent and does not wait for either of these locks.
        let ApplicationLockLease::Retained {
            selected: None,
            base,
        } = &self._application_lock
        else {
            return Ok(PlanningStatus::new(
                self.request,
                PlanningStage::Unavailable,
            ));
        };
        let original = self
            .verification
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .original
            .as_ref()
            .cloned();
        let Some(original) = original else {
            return Ok(PlanningStatus::new(
                self.request,
                PlanningStage::Unavailable,
            ));
        };
        let mut original = original.try_lock().map_err(|_| UNAVAILABLE)?;
        let Ok(plan) = original.plan_for_current_base(base) else {
            return Ok(PlanningStatus::new(
                self.request,
                PlanningStage::Unavailable,
            ));
        };
        if plan.execution_available || self.stop.is_cancelled() {
            return Ok(PlanningStatus::new(
                self.request,
                PlanningStage::Unavailable,
            ));
        }
        let mut status = PlanningStatus::new(self.request, PlanningStage::Observed);
        status.plan = Some(plan);
        Ok(status)
    }
}

impl ReleaseUpdateBroker {
    fn plan_original(&self, request: Uuid) -> Result<PlanningStatus> {
        if request != self.request {
            return Err(UNAVAILABLE.into());
        }
        let slot = {
            let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            match &state.original {
                Some(original) => Arc::clone(original.slot()),
                None => {
                    return Ok(PlanningStatus::new(
                        request,
                        if state.attempted {
                            PlanningStage::Unavailable
                        } else {
                            PlanningStage::NotStarted
                        },
                    ));
                }
            }
        };
        // No broker/runtime/activity lock spans join, physical revalidation or
        // storage reads. The original activity independently retains this Arc.
        slot.plan_current()
    }
}

#[tauri::command]
pub(crate) fn get_release_update_plan(
    state: tauri::State<'_, crate::DesktopState>,
    request_id: Uuid,
) -> Result<PlanningStatus> {
    state.release_updates.plan_original(request_id)
}

#[cfg(test)]
#[path = "release_update_planning_tests.rs"]
mod tests;
