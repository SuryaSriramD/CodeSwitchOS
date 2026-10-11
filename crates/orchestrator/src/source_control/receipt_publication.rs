//! Final read publication of one authenticated historical operation receipt.
//! No Work, reconciliation, Git IO or fresh execution can be created here.
use super::*;
impl CoordinatorService {
    /// The fixed native caller fills one one-use IPC slot while this guard is
    /// held. It must not wake/drop executor hooks, wait, or call Store recursively.
    /// The expected view is a negative consistency check only; source bytes are
    /// read/authenticated here, never adopted from caller input.
    pub fn publish_source_control_receipt<T>(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
        original_request: &ScmOperationRequest,
        expected: &Option<ScmOperation>,
        publish: impl FnOnce(Option<ScmOperation>) -> T,
    ) -> Result<T> {
        let _dispatch = self.store.dispatch_guard().map_err(persist)?;
        catalog::project(self, session, &request.scope)?;
        let catalog = self.project_catalog(session)?;
        if !catalog
            .projects
            .iter()
            .any(|p| p.id == request.scope.expected_project_id.to_string())
        {
            return Err(Error::Permission(
                "This Git project is no longer available.".into(),
            ));
        }
        if original_request.request_id != request.request_id {
            return Err(invalid());
        }
        let original_digest = request_digest(original_request)?;
        let current = load(&self.store, request.request_id)?;
        if let Some(record) = &current {
            exact_request(record, original_request, &original_digest)?;
            if record.view.project_id != request.scope.expected_project_id
                || !(record.view.repository_id == request.scope.repository_id
                    || (request.scope.repository_id == "original"
                        && record.request.scope.repository_id == "original"))
            {
                return Err(invalid());
            }
        }
        let value = current.map(|record| record.view);
        if &value != expected {
            return Err(Error::Permission(
                "Original Git receipt changed; inspect it again.".into(),
            ));
        }
        // Historical receipt recovery intentionally does not require an Active
        // lifecycle, just like source_control_operation. This grants no write.
        Ok(publish(value))
    }
}

impl CoordinatorService {
    /// Fixed native fallback receipt publication. This authenticates the saved
    /// original under the actual gate; no missing record grants redispatch.
    pub fn publish_source_control_recovery_receipt<T>(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
        original_request: Option<&ScmOperationRequest>,
        expected: &Option<ScmOperation>,
        publish: impl FnOnce(Option<ScmOperation>) -> T,
    ) -> Result<T> {
        let _gate = self.store.dispatch_guard().map_err(persist)?;
        catalog::project(self, session, &request.scope)?;
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == request.scope.expected_project_id.to_string())
        {
            return Err(invalid());
        }
        if original_request.is_some_and(|original| original.request_id != request.request_id) {
            return Err(invalid());
        }
        let current = load(&self.store, request.request_id)?;
        if let Some(record) = &current {
            if let Some(original) = original_request {
                exact_request(record, original, &request_digest(original)?)?;
            }
            if record.view.project_id != request.scope.expected_project_id
                || !(record.view.repository_id == request.scope.repository_id
                    || (request.scope.repository_id == "original"
                        && record.request.scope.repository_id == "original"))
            {
                return Err(invalid());
            }
        }
        let value = current.map(|r| r.view);
        if &value != expected {
            return Err(Error::Permission(
                "Original Git receipt changed. Inspect it again.".into(),
            ));
        }
        Ok(publish(value))
    }
}
