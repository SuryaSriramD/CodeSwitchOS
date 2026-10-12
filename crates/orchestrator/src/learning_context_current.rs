//! Bounded native read preparation for cold memory-aware context. The owner is
//! transient metadata custody, never an inference permit or restored authority.
use super::*;
use codeswitch_storage::{NativeNamespaceCurrent, NativeNamespaceSelection};
pub struct LearningContextInspection {
    project: Uuid,
    instance: Uuid,
    generation: u64,
    core: u64,
    lifecycle: crate::project_lifecycle::ActiveProjectFence,
    active: bool,
    evaluation: Option<NativeNamespaceCurrent>,
    controls: Vec<NativeNamespaceCurrent>,
    pending: std::collections::VecDeque<Uuid>,
    expanded: bool,
    failed: bool,
}
impl LearningContextInspection {
    pub fn complete(&self) -> bool {
        !self.failed
            && self.expanded
            && self.pending.is_empty()
            && self
                .evaluation
                .as_ref()
                .is_none_or(|v| v.progress().complete)
            && self.controls.iter().all(|v| v.progress().complete)
    }
}
impl CoordinatorService {
    pub fn prepare_learning_context_inspection(
        &self,
        session: &CoreSession,
        project: Uuid,
    ) -> Result<LearningContextInspection> {
        let gate = self.store.dispatch_guard().map_err(fail)?;
        let core = working_copy::check_session(self, session)?;
        let lifecycle = crate::project_lifecycle::active_project_fence(&self.store, project)?;
        if !self
            .project_catalog(session)?
            .projects
            .iter()
            .any(|p| p.id == project.to_string())
        {
            return Err(invalid("Learning context project is unavailable."));
        }
        let active = self
            .store
            .learning_memory_controls_activated_with_dispatch(&gate)
            .map_err(fail)?;
        let evaluation = if active {
            self.store
                .prepare_native_namespace_current_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::LearningEvaluation { project },
                )
                .map_err(fail)?
        } else {
            None
        };
        Ok(LearningContextInspection {
            project,
            instance: session.instance(),
            generation: session.generation(),
            core,
            lifecycle,
            active,
            evaluation,
            controls: vec![],
            pending: Default::default(),
            expanded: !active,
            failed: false,
        })
    }
    pub fn advance_learning_context_inspection(
        &self,
        session: &CoreSession,
        owner: &mut LearningContextInspection,
    ) -> Result<bool> {
        if owner.failed || owner.complete() {
            return Err(invalid("Original context inspection is no longer pending."));
        }
        let result = (|| {
            let gate = self.store.dispatch_guard().map_err(fail)?;
            let core = working_copy::check_session(self, session)?;
            let lifecycle =
                crate::project_lifecycle::active_project_fence(&self.store, owner.project)?;
            if owner.instance != session.instance()
                || owner.generation != session.generation()
                || owner.core != core
                || owner.lifecycle.generation != lifecycle.generation
                || owner.lifecycle.projection_guard != lifecycle.projection_guard
                || self
                    .store
                    .learning_memory_controls_activated_with_dispatch(&gate)
                    .map_err(fail)?
                    != owner.active
            {
                return Err(invalid("Context inspection source changed."));
            }
            if let Some(current) = owner.evaluation.as_mut().filter(|v| !v.progress().complete) {
                self.store
                    .advance_native_namespace_current_with_dispatch(&gate, current)
                    .map_err(fail)?;
                return Ok(false);
            }
            if !owner.expanded {
                // Positive current equality is required before using any saved
                // candidate identity. A missing ledger remains unavailable.
                if let Some(current) = self
                    .store
                    .read_native_namespace_current_with_dispatch(
                        &gate,
                        NativeNamespaceSelection::LearningEvaluation {
                            project: owner.project,
                        },
                    )
                    .map_err(fail)?
                {
                    let ledger =
                        context::current_ledger_for_inspection(self, &gate, owner.project)?
                            .ok_or_else(|| invalid("Learning selection is unavailable."))?;
                    if serde_json::to_value(&ledger).map_err(fail)? != current.value {
                        return Err(invalid("Learning selection changed."));
                    }
                    let proposals: BTreeSet<_> = ledger
                        .records
                        .iter()
                        .map(|r| r.view.candidate.proposal_id)
                        .collect();
                    // Ledger bounds cap this retained identity queue and its
                    // native source owners at 32. Creation and each source
                    // page are separate advances; no 32-budget burst holds the
                    // Store gate across outer Stop/deadline checks.
                    owner.pending = proposals.into_iter().collect();
                }
                owner.expanded = true;
                return Ok(owner.complete());
            }
            if let Some(proposal) = owner.pending.pop_front() {
                if let Some(control) = self
                    .store
                    .prepare_native_namespace_current_with_dispatch(
                        &gate,
                        NativeNamespaceSelection::LearningMemoryControl {
                            project: owner.project,
                            proposal,
                        },
                    )
                    .map_err(fail)?
                {
                    owner.controls.push(control);
                }
                return Ok(owner.complete());
            }
            let current = owner
                .controls
                .iter_mut()
                .find(|v| !v.progress().complete)
                .ok_or_else(|| invalid("Context inspection is unavailable."))?;
            self.store
                .advance_native_namespace_current_with_dispatch(&gate, current)
                .map_err(fail)?;
            Ok(owner.complete())
        })();
        if result.is_err() {
            owner.failed = true;
        }
        result
    }
}
