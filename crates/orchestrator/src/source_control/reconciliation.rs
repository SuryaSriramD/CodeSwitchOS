//! Durable scoped Git findings; state matches do not settle lost process ownership.
use super::*;
use crate::project_lifecycle::{project_lifecycle_snapshot, ProjectLifecycleState};
impl CoordinatorService {
    /// Native calls after excluding the original live owner. This never issues work,
    /// replays a command, transitions execution ownership, or proves quiescence.
    /// A deletion-fenced request can return its previously authenticated findings
    /// as history only; it cannot refresh local metadata or publish new findings.
    pub fn reconcile_source_control_operation(
        &self,
        session: &CoreSession,
        request: &ScmOperationLookup,
    ) -> Result<ScmOperation> {
        // The same dispatch ownership spans local observation and publication.
        // A separately checked lifecycle snapshot would leave a deletion race.
        let gate = self.store.dispatch_guard().map_err(persist)?;
        catalog::project(self, session, &request.scope)?;
        let original = load(&self.store, request.request_id)?.ok_or_else(invalid)?;
        if original.view.project_id != request.scope.expected_project_id
            || original.view.repository_id != request.scope.repository_id
        {
            return Err(invalid());
        }
        if original.view.phase != ScmOperationPhase::Unknown || original.stage != Stage::Finished {
            return Ok(original.view);
        }
        let lifecycle = project_lifecycle_snapshot(&self.store, original.view.project_id)?;
        if lifecycle.state != ProjectLifecycleState::Active {
            // load() has authenticated this exact original record and receipt.
            // Do not reread its repository to recover an already published reply.
            // Redacted/missing originals and damaged lifecycle authority refuse
            // above; there is no unauthenticated historical fallback.
            if original.view.reconciliation.is_some() {
                return Ok(original.view);
            }
            return Err(Error::Permission(
                "New Git findings are unavailable while project deletion is pending or complete."
                    .into(),
            ));
        }
        let execution = current(&self.store, session)?;
        let owner = execution
            .scm_runs
            .get(&request.request_id)
            .ok_or_else(invalid)?;
        if !owner.started || !owner.unknown || owner.finished {
            return Err(invalid());
        }
        // Retained scopes establish the original filesystem identities. An unmounted
        // or replaced scope produces unavailable findings; it cannot regain authority.
        let scopes_intact = owner
            .leases
            .iter()
            .all(|lease| lease.scope.verify().is_ok());
        let evidence = if scopes_intact {
            codeswitch_workspace::source_control::inspect_scm_reconciliation(
                original.preimage.as_ref(),
                &original.request.action,
                &original.view.repository_id,
            )
        } else {
            let mut result = codeswitch_workspace::source_control::inspect_scm_reconciliation(
                None,
                &original.request.action,
                &original.view.repository_id,
            );
            result.findings[0].summary = "An original working-copy or shared-Git directory identity is unavailable or replaced.".into();
            result.evidence_digest = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&result.findings).map_err(persist)?)
            );
            result
        };
        if evidence.settlement_verified || evidence.evidence_digest.len() != 64 {
            return Err(invalid());
        }
        catalog::project(self, session, &request.scope)?;
        let execution = current(&self.store, session)?;
        let owner = execution
            .scm_runs
            .get(&request.request_id)
            .ok_or_else(invalid)?;
        let mut record = load(&self.store, request.request_id)?.ok_or_else(invalid)?;
        if record.revision != original.revision
            || record.request_digest != original.request_digest
            || record.view.phase != ScmOperationPhase::Unknown
            || !owner.started
            || (scopes_intact
                && owner
                    .leases
                    .iter()
                    .any(|lease| lease.scope.verify().is_err()))
            || !owner.unknown
            || owner.finished
        {
            return Err(invalid());
        }
        if record.view.reconciliation.as_ref().is_some_and(|saved| {
            saved.evidence == evidence
                && saved.observed_project_revision == request.scope.expected_project_revision
        }) {
            return Ok(record.view);
        }
        record.view.reconciliation = Some(ScmReconciliation {
            observed_at: now(),
            observed_project_revision: request.scope.expected_project_revision,
            evidence,
        });
        advance(&mut record)?;
        self.store
            .commit_with_inventory_with_dispatch(
                &gate,
                &key(request.request_id),
                record.revision - 1,
                &record.command_id,
                &serde_json::to_value(&record).map_err(persist)?,
                &[NewEvent::new(
                    record.view.project_id.to_string(),
                    "sourceControlReconciliation",
                    serde_json::to_value(&record.view).map_err(persist)?,
                )],
                &[],
                &[
                    project_guard(&request.scope),
                    lifecycle.projection_guard,
                    ProjectionGuard {
                        key: execution::KEY.into(),
                        expected_revision: execution.revision,
                    },
                ],
                &CommitInventory::project(&record.view.project_id.to_string(), 1),
            )
            .map_err(persist)?;
        Ok(record.view)
    }
}
