//! The first artifact-check index is published only with the original intent,
//! after a retained complete namespace cut. There is no empty bootstrap record.
use super::*;
use crate::commit_engine::execution_receipts::artifact_checks as checks;
impl Store {
    /// Closed metadata publication. A complete first-write census or positive
    /// protected-current index is required inside the same actual transaction.
    /// This creates no workspace, approval, native check, or execution permit.
    #[allow(clippy::too_many_arguments)]
    pub fn publish_native_artifact_check_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        project: Uuid,
        original: Uuid,
        value: &Value,
        expected_index_revision: u64,
        guards: &[ProjectionGuard],
        mut first: Option<&mut NativeNamespaceCensus>,
        stop: &std::sync::atomic::AtomicBool,
        deadline: Instant,
    ) -> Result<CommitResult> {
        self.validate_dispatch_guard(gate)?;
        if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(120) {
            return Err(Error::InvalidInput);
        }
        if !checks::validate_value(project, original, value)?
            || guards.is_empty()
            || guards.len() > 64
            || guards.windows(2).any(|w| w[0].key >= w[1].key)
            || !guards
                .iter()
                .any(|g| g.key == CORE && g.expected_revision > 0)
            || !guards
                .iter()
                .any(|g| g.key == format!("project.lifecycle.v1.{project}"))
        {
            return Err(Error::InvalidInput);
        }
        let selection = NativeNamespaceSelection::ArtifactCheckRequests { project };
        let mut c = self.lock()?;
        let before = stamp(&c)?;
        let tx = c.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut budget = Budget::new();
        if checks::read_original_in(&tx, &self.key, project, original, &mut |n| budget.charge(n))?
            .is_some()
        {
            return Err(Error::IdempotencyConflict);
        }
        let mut ids = if let Some(run) = first.as_deref_mut() {
            if run.selection != selection
                || run.original != original
                || run.instance != self.archive_instance
                || run.interrupted
                || run.consumed
            {
                return Err(Error::InvalidInput);
            }
            // Consume before checking final shape/source. Lost acknowledgment or
            // any failure cannot turn this native owner into a second attempt.
            run.consumed = true;
            if expected_index_revision != 0
                || !run.scan.complete()?
                || run.scan.namespace_writes() != 0
                || run.stamp != before
                || stamp(&tx)? != before
            {
                return Err(Error::IntegrityFailed);
            }
            Vec::new()
        } else {
            let current = self
                .require_native_namespace_current_in(&tx, selection, &mut |n| budget.charge(n))?;
            if current.revision != expected_index_revision {
                return Err(Error::RevisionConflict {
                    expected: expected_index_revision,
                    actual: current.revision,
                });
            }
            checks::index_ids(&current.value, current.revision)?
        };
        if ids.len() >= checks::MAX_REQUESTS || ids.contains(&original) {
            return Err(Error::InvalidInput);
        }
        checks::authenticate_artifact_source_in(&tx, &self.key, project, value, &mut |n| {
            budget.charge(n)
        })?;
        ids.push(original);
        let index = serde_json::json!({"revision":ids.len(),"requests":ids});
        let events = [
            NewEvent::new(
                checks::request_domain(original),
                "artifactCheckRequested",
                value.clone(),
            ),
            NewEvent::new(
                checks::index_domain(project),
                "artifactCheckIndexChanged",
                index.clone(),
            ),
        ];
        let updates = [ProjectionUpdate {
            key: checks::index_key(project),
            expected_revision: expected_index_revision,
            value: index,
        }];
        let name = checks::intent_key(original);
        let command = checks::command(project, original);
        let inventory = checks::inventory(project, value)?;
        let prepared = PreparedCommit::new(
            &name,
            0,
            &command,
            value,
            &events,
            &updates,
            guards,
            Some(&inventory),
            0,
        )?;
        budget.charge(prepared.commit_bytes)?;
        if stop.load(std::sync::atomic::Ordering::Acquire) || Instant::now() >= deadline {
            return Err(Error::InvalidInput);
        }
        let result = prepared.apply(&tx, &self.key, &mut |_| Ok(()))?;
        if result.duplicate {
            return Err(Error::IntegrityFailed);
        }
        budget.charge(0)?;
        tx.commit()?;
        if let Some(run) = first {
            self.seed_namespace_current_after_initialization(&c, run, &command, false);
        } else {
            self.advance_namespace_cache_after_native_commit(&c, before, &command);
        }
        self.validate_dispatch_guard(gate)?;
        Ok(result)
    }
}

#[cfg(test)]
#[path = "namespace_artifact_checks_tests.rs"]
mod tests;
