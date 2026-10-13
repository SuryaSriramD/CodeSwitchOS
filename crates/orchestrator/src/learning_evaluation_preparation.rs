//! Fixed historical recovery and negative-only controls for native evaluation
//! preparation. No history receipt, Stop token or completed scan admits inference.
use super::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone)]
pub struct LearningEvaluationPreparationOutcome {
    pub view: LearningEvaluationView,
    /// An authenticated retained historical snapshot, not an immutable original
    /// preparation receipt and never a newly prepared run/grant.
    pub history_only: bool,
}
pub struct LearningEvaluationPreparationControl {
    stopped: Arc<AtomicBool>,
    deadline: Instant,
}
impl LearningEvaluationPreparationControl {
    pub fn new(stopped: Arc<AtomicBool>, deadline: Instant) -> Result<Self> {
        if deadline.saturating_duration_since(Instant::now()) > Duration::from_secs(120) {
            return Err(invalid(
                "Evaluation preparation deadline exceeds its native limit.",
            ));
        }
        Ok(Self { stopped, deadline })
    }
    fn check(&self) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || Instant::now() >= self.deadline {
            return Err(invalid("Original evaluation preparation was stopped or exceeded its deadline; any original effects remain retained."));
        }
        Ok(())
    }
}
pub(super) fn check(control: Option<&LearningEvaluationPreparationControl>) -> Result<()> {
    control.map_or(Ok(()), LearningEvaluationPreparationControl::check)
}
impl CoordinatorService {
    /// Fixed authenticated history only. None does not establish unused identity
    /// or current selection; fresh preparation still requires native inspection.
    pub fn inspect_learning_evaluation_preparation_original(
        &self,
        session: &CoreSession,
        request: &PrepareLearningEvaluation,
    ) -> Result<Option<LearningEvaluationView>> {
        if request.id.is_nil()
            || request.candidate.project_id.is_nil()
            || request.candidate.proposal_id.is_nil()
            || request.objective.trim().is_empty()
            || request.objective.len() > 16 * 1024
        {
            return Err(invalid(
                "Evaluation preparation identity or objective is invalid.",
            ));
        }
        let gate = self.store.dispatch_guard().map_err(fail)?;
        let core = working_copy::check_session(self, session)?;
        crate::project_lifecycle::active_project_fence(&self.store, request.candidate.project_id)?;
        let budget = self.store.evidence_read_budget(&gate).map_err(fail)?;
        let Some(original) = self
            .store
            .read_learning_evaluation_projection_with_dispatch(&gate, request.candidate.project_id)
            .map_err(fail)?
        else {
            budget.check().map_err(fail)?;
            if working_copy::check_session(self, session)? != core {
                return Err(invalid(
                    "Evaluation preparation Core changed during original inspection.",
                ));
            }
            return Ok(None);
        };
        let ledger: Ledger = serde_json::from_value(original.value).map_err(fail)?;
        let ids: BTreeSet<_> = ledger.records.iter().map(|r| r.view.id).collect();
        if ledger.revision != original.revision
            || ledger.records.len() > 32
            || ledger.previous.len() > 32
            || ids.len() != ledger.records.len()
            || ledger.records.iter().any(|r| {
                r.view.project_id != request.candidate.project_id
                    || r.view.candidate.project_id != request.candidate.project_id
            })
        {
            return Err(invalid(
                "Original evaluation ledger does not match its authenticated source.",
            ));
        }
        let found = ledger.records.iter().find(|r| r.view.id == request.id);
        if found.is_some_and(|r| {
            r.view.candidate != request.candidate
                || r.view.objective != request.objective
                || r.view.provider != request.provider
        }) {
            return Err(invalid(
                "Evaluation identity was reused with different inputs.",
            ));
        }
        budget.check().map_err(fail)?;
        if working_copy::check_session(self, session)? != core {
            return Err(invalid(
                "Evaluation preparation Core changed during original inspection.",
            ));
        }
        Ok(found.map(|r| r.view.clone()))
    }
    pub fn prepare_learning_evaluation_controlled(
        &self,
        session: &CoreSession,
        blobs: &BlobStore,
        request: &PrepareLearningEvaluation,
        parent: &Path,
        control: &LearningEvaluationPreparationControl,
    ) -> Result<LearningEvaluationPreparationOutcome> {
        self.prepare_learning_evaluation_inner(session, blobs, request, parent, Some(control))
    }
}
