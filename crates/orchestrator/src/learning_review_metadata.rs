//! A fixed, native-only metadata submission retains the actual Store guard.
//! It cannot dispatch inference or invoke a caller-provided effect callback.
use super::*;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    content = "request",
    rename_all = "camelCase",
    deny_unknown_fields
)]
pub enum ReviewMetadataOperation {
    History(ReviewQueueRequest),
    Settings(ReviewSettingsRequest),
    Cancel(ReviewCancelRequest),
}
impl ReviewMetadataOperation {
    pub fn project(&self) -> Uuid {
        match self {
            Self::History(r) => r.project,
            Self::Settings(r) => r.scope.expected_project_id,
            Self::Cancel(r) => r.project,
        }
    }
}
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub enum ReviewMetadataResult {
    History(ReviewQueue),
    Settings(ReviewSettings),
    Cancel(Box<ReviewJob>),
}
pub struct ReviewMetadataSubmission<'a> {
    service: &'a CoordinatorService,
    core: &'a CoreSession,
    gate: DispatchGuard<'a>,
    operation: Option<ReviewMetadataOperation>,
}
impl CoordinatorService {
    pub fn prepare_learning_review_metadata<'a>(
        &'a self,
        core: &'a CoreSession,
        operation: ReviewMetadataOperation,
    ) -> Result<ReviewMetadataSubmission<'a>> {
        if operation.project().is_nil() {
            return Err(unavailable());
        }
        let gate = self.store.dispatch_guard().map_err(fail)?;
        registered(self, core, operation.project())?;
        Ok(ReviewMetadataSubmission {
            service: self,
            core,
            gate,
            operation: Some(operation),
        })
    }
}
impl ReviewMetadataSubmission<'_> {
    /// The desktop validates its original runtime/resource/activity owners while
    /// this same Store guard excludes source and lifecycle replacements.
    pub fn execute(&mut self) -> Result<ReviewMetadataResult> {
        let operation = self.operation.take().ok_or_else(unavailable)?;
        match &operation {
            ReviewMetadataOperation::History(r) => self
                .service
                .learning_review_queue_held(&self.gate, self.core, r)
                .map(ReviewMetadataResult::History),
            ReviewMetadataOperation::Settings(r) => self
                .service
                .set_learning_review_settings_held(&self.gate, self.core, r)
                .map(ReviewMetadataResult::Settings),
            ReviewMetadataOperation::Cancel(r) => self
                .service
                .cancel_learning_review_held(&self.gate, self.core, r)
                .map(Box::new)
                .map(ReviewMetadataResult::Cancel),
        }
    }
}
