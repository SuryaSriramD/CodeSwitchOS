//! Original bounded metadata inspection. Lifecycle evidence does not establish
//! project existence or permission, and cannot be reused as an effect grant.
use crate::{execution::CoreSession, service::CoordinatorService, working_copy, Error, Result};
use codeswitch_storage::{
    DispatchGuard, NativeNamespaceCurrentProgress, NativeProjectLifecycleInspection,
    NativeProjectLifecycleRead,
};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;

const BUDGET: Duration = Duration::from_secs(120);

/// Retains the actual lower Store owner and the original Core/Stop/deadline.
/// No locks are retained between pages. Progress cannot reconstruct this owner.
pub struct ProjectLifecycleInspection {
    project: Uuid,
    instance: Uuid,
    generation: u64,
    core_revision: u64,
    source: NativeProjectLifecycleInspection,
    stop: Arc<AtomicBool>,
    deadline: Instant,
    interrupted: bool,
    consumed: bool,
}
impl ProjectLifecycleInspection {
    pub fn project(&self) -> Uuid {
        self.project
    }
    pub fn progress(&self) -> NativeNamespaceCurrentProgress {
        let mut progress = self.source.progress();
        progress.interrupted |= self.interrupted
            || self.consumed
            || self.stop.load(Ordering::Acquire)
            || Instant::now() >= self.deadline;
        progress.complete &= !progress.interrupted;
        progress
    }
    fn live(&self) -> Result<()> {
        if self.progress().interrupted {
            return Err(unavailable());
        }
        Ok(())
    }
    fn check_core(&self, service: &CoordinatorService, session: &CoreSession) -> Result<()> {
        if self.instance != session.instance()
            || self.generation != session.generation()
            || self.core_revision != working_copy::check_session(service, session)?
        {
            return Err(Error::Permission(
                "Lifecycle inspection belongs to a changed Core.".into(),
            ));
        }
        Ok(())
    }
}
fn unavailable() -> Error {
    Error::Permission("Original lifecycle inspection is unavailable, stopped or expired.".into())
}
fn persistence(error: codeswitch_storage::Error) -> Error {
    Error::Persistence(error.to_string())
}
fn running(stop: &AtomicBool, deadline: Instant) -> Result<()> {
    if stop.load(Ordering::Acquire) || Instant::now() >= deadline {
        return Err(unavailable());
    }
    Ok(())
}
impl CoordinatorService {
    /// Negative read at prepared-intent publication/consumption. Only the actual
    /// completed and consumed inspection can recheck its original source; this
    /// never rebuilds a missing proof or creates execution authority.
    pub fn recheck_finished_project_lifecycle_inspection(
        &self,
        session: &CoreSession,
        owner: &ProjectLifecycleInspection,
    ) -> Result<()> {
        if !owner.consumed || owner.interrupted || !owner.source.progress().complete {
            return Err(unavailable());
        }
        running(&owner.stop, owner.deadline)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        owner.check_core(self, session)?;
        let read = self
            .store
            .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner.source)
            .map_err(persistence)?;
        if read.project() != owner.project
            || read.state() != codeswitch_storage::NativeProjectLifecycleState::Active
        {
            return Err(unavailable());
        }
        owner.check_core(self, session)?;
        running(&owner.stop, owner.deadline)
    }
    pub fn prepare_project_lifecycle_inspection(
        &self,
        session: &CoreSession,
        project: Uuid,
        stop: Arc<AtomicBool>,
    ) -> Result<ProjectLifecycleInspection> {
        let deadline = Instant::now() + BUDGET;
        running(&stop, deadline)?;
        let gate = self.store.dispatch_guard().map_err(persistence)?;
        self.prepare_lifecycle_in(&gate, session, project, stop, deadline)
    }
    /// Existing native callers may retain their actual dispatch guard; this
    /// variant never acquires it recursively or accepts a guard from a peer Store.
    pub fn prepare_project_lifecycle_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        project: Uuid,
        stop: Arc<AtomicBool>,
    ) -> Result<ProjectLifecycleInspection> {
        self.prepare_lifecycle_in(gate, session, project, stop, Instant::now() + BUDGET)
    }
    fn prepare_lifecycle_in(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        project: Uuid,
        stop: Arc<AtomicBool>,
        deadline: Instant,
    ) -> Result<ProjectLifecycleInspection> {
        running(&stop, deadline)?;
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        if project.is_nil() {
            return Err(Error::InvalidInput("Project identity is missing.".into()));
        }
        let core_revision = working_copy::check_session(self, session)?;
        let source = self
            .store
            .prepare_native_project_lifecycle_inspection_with_dispatch(gate, project)
            .map_err(persistence)?;
        let owner = ProjectLifecycleInspection {
            project,
            instance: session.instance(),
            generation: session.generation(),
            core_revision,
            source,
            stop,
            deadline,
            interrupted: false,
            consumed: false,
        };
        owner.check_core(self, session)?;
        owner.live()?;
        Ok(owner)
    }
    pub fn advance_project_lifecycle_inspection(
        &self,
        session: &CoreSession,
        owner: &mut ProjectLifecycleInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        let gate = match self.store.dispatch_guard() {
            Ok(gate) => gate,
            Err(error) => {
                owner.interrupted = true;
                return Err(persistence(error));
            }
        };
        self.advance_project_lifecycle_inspection_with_dispatch(&gate, session, owner)
    }
    /// Advances at most one lower original/physical source page. Any failed
    /// page is sticky; Stop or source changes cannot reset the original deadline.
    pub fn advance_project_lifecycle_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        owner: &mut ProjectLifecycleInspection,
    ) -> Result<NativeNamespaceCurrentProgress> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        owner.interrupted = true;
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        owner.check_core(self, session)?;
        running(&owner.stop, owner.deadline)?;
        self.store
            .advance_native_project_lifecycle_inspection_with_dispatch(gate, &mut owner.source)
            .map_err(persistence)?;
        owner.check_core(self, session)?;
        running(&owner.stop, owner.deadline)?;
        owner.interrupted = false;
        Ok(owner.progress())
    }
    pub fn finish_project_lifecycle_inspection(
        &self,
        session: &CoreSession,
        owner: &mut ProjectLifecycleInspection,
    ) -> Result<NativeProjectLifecycleRead> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        let gate = match self.store.dispatch_guard() {
            Ok(gate) => gate,
            Err(error) => {
                owner.interrupted = true;
                return Err(persistence(error));
            }
        };
        self.finish_project_lifecycle_inspection_with_dispatch(&gate, session, owner)
    }
    /// Consumes only this completed original once. This returns metadata; the
    /// actual fixed effect boundary must independently recheck current lifecycle.
    pub fn finish_project_lifecycle_inspection_with_dispatch(
        &self,
        gate: &DispatchGuard<'_>,
        session: &CoreSession,
        owner: &mut ProjectLifecycleInspection,
    ) -> Result<NativeProjectLifecycleRead> {
        if let Err(error) = owner.live() {
            owner.interrupted = true;
            return Err(error);
        }
        if !owner.source.progress().complete {
            return Err(Error::InvalidState(
                "Lifecycle inspection is incomplete.".into(),
            ));
        }
        owner.consumed = true;
        self.store
            .validate_dispatch_guard(gate)
            .map_err(persistence)?;
        owner.check_core(self, session)?;
        running(&owner.stop, owner.deadline)?;
        let read = self
            .store
            .read_native_project_lifecycle_owner_with_dispatch(gate, &owner.source)
            .map_err(persistence)?;
        if read.project() != owner.project {
            return Err(unavailable());
        }
        owner.check_core(self, session)?;
        running(&owner.stop, owner.deadline)?;
        Ok(read)
    }
}

#[cfg(test)]
#[path = "project_lifecycle_current_tests.rs"]
mod tests;
