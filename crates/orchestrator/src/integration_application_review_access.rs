//! Current content delivery is separate from historical operation status.
use super::*;
impl IntegrationCandidates<'_> {
    /// Fixed native cache projection only, under one original Store dispatch.
    /// The callback must not recurse into Store, publish, or retain a live grant.
    pub fn read_application_review_content<T>(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        project_content: impl FnOnce(&ApplicationReviewReceipt) -> Result<T>,
    ) -> Result<T> {
        self.publish_application_review_content(session, request, project_content, |value| value)
    }
    /// Fixed response-slot publication after the complete before/after access
    /// check. The publication callback must not wait, wake/drop executor hooks,
    /// call Store, or acquire a blocking activity gate. No grant escapes it.
    pub fn publish_application_review_content<T, U>(
        &self,
        session: &CoreSession,
        request: &ApplicationReviewRequest,
        project_content: impl FnOnce(&ApplicationReviewReceipt) -> Result<T>,
        publish: impl FnOnce(T) -> U,
    ) -> Result<U> {
        ledger::validate_request(request)?;
        let store = &self.coordinator.store;
        let _gate = store.dispatch_guard().map_err(persist)?;
        let core = registered(self.coordinator, session, request.project_id)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(store, request.project_id)?;
        let original = ledger::read(self.coordinator, request)?
            .ok_or_else(invalid)?
            .receipt(true)?;
        let value = project_content(&original)?;
        let current = ledger::read(self.coordinator, request)?
            .ok_or_else(invalid)?
            .receipt(true)?;
        let after = crate::project_lifecycle::active_project_fence(store, request.project_id)?;
        if core != registered(self.coordinator, session, request.project_id)?
            || lifecycle.generation != after.generation
            || lifecycle.projection_guard != after.projection_guard
            || json(&original)? != json(&current)?
        {
            return Err(invalid());
        }
        Ok(publish(value))
    }
}
