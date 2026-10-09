//! Negative evaluation control by exact retained native original, independent
//! of any current grant validation, body, Core, project or startup read.
use super::*;
impl ArchiveControls {
    pub(in crate::direct_chat) fn request_original(
        &self,
        project: Uuid,
        turn: Uuid,
        request: Uuid,
    ) -> Result<Option<ControlObservation>> {
        checked(!project.is_nil() && !turn.is_nil() && !request.is_nil())?;
        let originals = self
            .originals
            .lock()
            .map_err(|_| "Original Stop controls are unavailable")?;
        let mut matching = originals.values().filter(|control| {
            let identity = control.identity();
            identity.project_id == project
                && identity.turn_id == turn
                && identity.request_id == request
        });
        let Some(control) = matching.next().cloned() else {
            return Ok(None);
        };
        // Never choose one of ambiguous retained conversations by row order.
        checked(matching.next().is_none())?;
        drop(originals);
        control.request_stop();
        Ok(Some(observation(&control)))
    }
}
pub(in crate::direct_chat) fn before_history(
    originals: &ArchiveControls,
    project: Uuid,
    turn: Uuid,
    request: Uuid,
    history: impl FnOnce() -> Result<Status>,
) -> Result<Status> {
    if let Some(original) = originals.request_original(project, turn, request)? {
        return wire::stop_requested(original);
    }
    history()
}
