//! Bounded optional metadata preparation for one original persisted process pin.
//! Owns source collection only; never a process, writer, inference or promotion.
use super::*;
use crate::native_process_evidence_query::NativeProcessEvidenceRef;
use codeswitch_storage::{
    NativeNamespaceCurrent, NativeNamespaceSelection, NativeProjectLifecycleInspection,
    NativeProjectLifecycleState, ReviewerEnqueueControl,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

pub struct LearningReviewEnqueuePreparation {
    service: Arc<CoordinatorService>,
    core: Arc<CoreSession>,
    core_revision: u64,
    pin: LearningNativePin,
    project: Uuid,
    stop: Arc<AtomicBool>,
    parent_stop: Arc<AtomicBool>,
    deadline: Instant,
    lifecycle: NativeProjectLifecycleInspection,
    setting_owner: Option<NativeNamespaceCurrent>,
    setting: Option<ReviewSettings>,
    settings_started: bool,
    interrupted: bool,
    consumed: bool,
}
impl LearningReviewEnqueuePreparation {
    /// Called by an already retained worker. The reference was produced by an
    /// acknowledged native process append, never reconstructed from provider text.
    pub fn begin(
        service: Arc<CoordinatorService>,
        core: Arc<CoreSession>,
        reference: NativeProcessEvidenceRef,
        stop: Arc<AtomicBool>,
        parent_stop: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<Self> {
        if reference.project_id.is_nil()
            || reference.process_run_id.is_nil()
            || reference.event_id != Some(reference.command_id)
            || reference.command_id.is_nil()
            || deadline > Instant::now() + Duration::from_secs(REVIEW_DEADLINE_SECONDS)
        {
            return Err(unavailable());
        }
        running(&stop, deadline)?;
        running(&parent_stop, deadline)?;
        let gate = service.store.dispatch_guard().map_err(fail)?;
        let core_revision = crate::working_copy::check_session(&service, &core)?;
        let lifecycle = service
            .store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, reference.project_id)
            .map_err(fail)?;
        running(&stop, deadline)?;
        running(&parent_stop, deadline)?;
        drop(gate);
        Ok(Self {
            service,
            core,
            core_revision,
            project: reference.project_id,
            pin: LearningNativePin::Process { reference },
            stop,
            parent_stop,
            deadline,
            lifecycle,
            setting_owner: None,
            setting: None,
            settings_started: false,
            interrupted: false,
            consumed: false,
        })
    }
    fn live(&self) -> Result<()> {
        if self.interrupted || self.consumed {
            return Err(unavailable());
        }
        running(&self.stop, self.deadline)?;
        running(&self.parent_stop, self.deadline)
    }
    fn current_core(&self) -> Result<()> {
        if crate::working_copy::check_session(&self.service, &self.core)? != self.core_revision {
            return Err(unavailable());
        }
        Ok(())
    }
    pub fn ready(&self) -> bool {
        self.live().is_ok()
            && self.lifecycle.progress().complete
            && self.settings_started
            && self
                .setting_owner
                .as_ref()
                .is_none_or(|owner| owner.progress().complete)
    }
    /// Advances at most one original/physical page. No Store or activity guard
    /// survives between calls; an interrupted owner can never reset its deadline.
    pub fn advance(&mut self) -> Result<bool> {
        if let Err(error) = self.live() {
            self.interrupted = true;
            return Err(error);
        }
        if self.ready() {
            return Err(unavailable());
        }
        self.interrupted = true;
        let gate = self.service.store.dispatch_guard().map_err(fail)?;
        self.current_core()?;
        running(&self.stop, self.deadline)?;
        running(&self.parent_stop, self.deadline)?;
        if !self.lifecycle.progress().complete {
            self.service
                .store
                .advance_native_project_lifecycle_inspection_with_dispatch(
                    &gate,
                    &mut self.lifecycle,
                )
                .map_err(fail)?;
        } else if !self.settings_started {
            let lifecycle = self
                .service
                .store
                .read_native_project_lifecycle_owner_with_dispatch(&gate, &self.lifecycle)
                .map_err(fail)?;
            if lifecycle.state() != NativeProjectLifecycleState::Active {
                return Err(unavailable());
            }
            self.setting_owner = self
                .service
                .store
                .prepare_native_namespace_current_with_dispatch(
                    &gate,
                    NativeNamespaceSelection::LearningReviewSettings {
                        project: self.project,
                    },
                )
                .map_err(fail)?;
            // Freeze the same selected body under this native gate. A later
            // legitimate Settings write may not silently rebind this worker.
            self.setting = settings(&self.service, &gate, self.project)?;
            if self.setting_owner.is_some() != self.setting.is_some() {
                return Err(unavailable());
            }
            self.settings_started = true;
        } else {
            self.service
                .store
                .advance_native_namespace_current_with_dispatch(
                    &gate,
                    self.setting_owner.as_mut().ok_or_else(unavailable)?,
                )
                .map_err(fail)?;
        }
        self.current_core()?;
        running(&self.stop, self.deadline)?;
        running(&self.parent_stop, self.deadline)?;
        self.interrupted = false;
        Ok(self.ready())
    }
    /// Consumes the original preparation once, rechecks exact selected sources,
    /// then reaches the fixed publisher's own Immediate-transaction checks.
    pub fn finish(&mut self) -> Result<ReviewEnqueueReceipt> {
        if let Err(error) = self.live() {
            self.interrupted = true;
            return Err(error);
        }
        if !self.ready() {
            return Err(unavailable());
        }
        self.consumed = true;
        let gate = self.service.store.dispatch_guard().map_err(fail)?;
        self.current_core()?;
        running(&self.stop, self.deadline)?;
        running(&self.parent_stop, self.deadline)?;
        let lifecycle = self
            .service
            .store
            .read_native_project_lifecycle_owner_with_dispatch(&gate, &self.lifecycle)
            .map_err(fail)?;
        if lifecycle.state() != NativeProjectLifecycleState::Active {
            return Err(unavailable());
        }
        let Some(setting) = &self.setting else {
            return Ok(omitted("Automatic review settings are unavailable."));
        };
        let current = self
            .service
            .store
            .read_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::LearningReviewSettings {
                    project: self.project,
                },
            )
            .map_err(fail)?
            .ok_or_else(unavailable)?;
        if current.revision != setting.revision
            || current.value != serde_json::to_value(setting).map_err(fail)?
        {
            return Err(unavailable());
        }
        if !setting.enabled {
            return Ok(omitted("Automatic learning is disabled."));
        }
        let LearningNativePin::Process { reference } = &self.pin else {
            return Err(unavailable());
        };
        let observed = crate::native_process_evidence_query::exact_observation_under_dispatch(
            &self.service,
            reference,
            lifecycle.generation(),
        )?;
        if observed
            .batch
            .observation
            .as_ref()
            .is_none_or(|observation| {
                !matches!(
                    observation.data,
                    crate::native_process_evidence::NativeProcessData::LaunchNotStarted { .. }
                        | crate::native_process_evidence::NativeProcessData::SpawnFailed { .. }
                        | crate::native_process_evidence::NativeProcessData::LeaderExited { .. }
                )
            })
        {
            return Err(unavailable());
        }
        let control = ReviewerEnqueueControl::new(&self.stop, self.deadline)
            .with_parent_stop(&self.parent_stop);
        self.service.enqueue_learning_review_held(
            &gate,
            &self.core,
            self.project,
            &self.pin,
            &control,
        )
    }
}
fn running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(unavailable());
    }
    Ok(())
}
fn omitted(message: &str) -> ReviewEnqueueReceipt {
    ReviewEnqueueReceipt {
        original: None,
        phase: None,
        duplicate: false,
        omitted: Some(message.into()),
        execution_available: false,
    }
}

#[cfg(test)]
#[path = "learning_review_enqueue_tests.rs"]
mod tests;
