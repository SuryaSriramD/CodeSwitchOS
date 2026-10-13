//! Original workspace thread and resource custody. Actual managed mounts and
//! worker turns remain on that thread; joining it never proves writer settlement.
use super::{resources::Resources, *};
use crate::workspace_executor::{Controls, WorkspaceExecutor};
use codeswitch_orchestrator::workspace_jobs::WorkspacePreparationView;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    mpsc, Weak,
};

struct TaskState {
    handle: Option<std::thread::JoinHandle<()>>,
    attached: bool,
    released: bool,
    returned: Option<bool>,
    joined: Option<bool>,
    joining: bool,
}
/// Same-ledger original, installed before scheduling. It has no strong broker
/// or activity backlink; its handle cannot keep the ledger alive through them.
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    job: WorkspacePreparationView,
    resources: Arc<Resources>,
    executor: Arc<WorkspaceExecutor>,
    controls: Controls,
    state: Mutex<TaskState>,
    // Actual OS join survives metadata contention and panic-payload cleanup.
    native_join: AtomicU8,
}
pub(crate) struct Admission {
    task: Arc<Task>,
    run: Run,
}
/// The live callback gets only these original owners. It never gets a saved
/// status-to-process constructor or an owned pointer back to the native ledger.
pub(crate) struct Run {
    task: Weak<Task>,
    finished: bool,
    pub(crate) job: WorkspacePreparationView,
    pub(crate) resources: Arc<Resources>,
    pub(crate) executor: Arc<WorkspaceExecutor>,
    pub(crate) controls: Controls,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TaskStatus {
    AwaitingHandle,
    Running,
    JoinedRecoveryRequired,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub original: Uuid,
    pub job_id: Uuid,
    pub status: TaskStatus,
    pub stop_requested: bool,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct WorkspaceObservation {
    activity: Observation,
    members: Vec<Member>,
}

impl Ticket {
    /// Consumes the actual admitted, resource-bound ticket. The task takes over
    /// its original obligation; no second ticket or operation ID is generated.
    pub(crate) fn workspace_task(
        mut self,
        resources: &Arc<Resources>,
        job: &WorkspacePreparationView,
        executor: &Arc<WorkspaceExecutor>,
        controls: &Controls,
    ) -> Result<Admission> {
        if self.family != Family::WorkspacePreparation
            || !executor.belongs_to_activity(&self.owner)
            || job.revision != 1
            || job.job_id.is_nil()
            || job.execution_eligible
            || job.status
                != codeswitch_orchestrator::workspace_jobs::WorkspacePreparationStatus::Pending
            || job.project_id != job.request.selection.expected_project_id
            || job.originating_core != resources.session().instance()
            || job.originating_generation != resources.session().generation()
            || !resources.workspace_request_matches(&job.request)?
        {
            return Err(UNAVAILABLE.into());
        }
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            original: self.original,
            generation: self.generation,
            job: job.clone(),
            resources: Arc::clone(resources),
            executor: Arc::clone(executor),
            controls: controls.clone(),
            native_join: AtomicU8::new(0),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                returned: None,
                joined: None,
                joining: false,
            }),
        });
        {
            let mut inner = self.owner.lock()?;
            if inner.capture.is_some()
                || !self.exact(&mut inner)?.attempted
                || !inner
                    .resources
                    .get(&(self.family, self.original))
                    .is_some_and(|r| Arc::ptr_eq(r, resources))
                || inner.workspace_tasks.contains_key(&self.original)
                || inner
                    .workspace_tasks
                    .values()
                    .any(|t| t.job.job_id == job.job_id)
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .workspace_tasks
                .insert(self.original, Arc::clone(&task));
        }
        // The non-copyable Run now records return/loss through its weak original
        // link. Keeping the strong Ticket in a task would cycle via JoinHandle.
        self.returned = true;
        Ok(Admission {
            run: Run {
                task: Arc::downgrade(&task),
                finished: false,
                job: job.clone(),
                resources: Arc::clone(resources),
                executor: Arc::clone(executor),
                controls: controls.clone(),
            },
            task,
        })
    }
}
impl Admission {
    pub(crate) fn task(&self) -> Arc<Task> {
        Arc::clone(&self.task)
    }
    pub(crate) fn spawn(
        self,
        work: impl FnOnce(&Run) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let Admission { task, mut run } = self;
        let (release, wait) = mpsc::sync_channel(1);
        // Refuse scheduling after collection closed even if the original ticket
        // had begun before closure. It remains a visible held/lost obligation.
        {
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if inner.capture.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        let handle = std::thread::Builder::new()
            .name("codeswitch-workspace-owner".into())
            .spawn(move || {
                let result = match wait.recv() {
                    Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        run.validate_original()?;
                        work(&run)
                    }))
                    .is_ok_and(|result| result.is_ok()),
                    Err(_) => false,
                };
                run.controls.cancel();
                let _ = run.finish(result);
            })
            .map_err(|_| UNAVAILABLE)?;
        {
            let mut state = match task.state.lock() {
                Ok(state) => state,
                Err(poisoned) => {
                    // Retain the actual task even when poisoned state prevents
                    // releasing its start handoff. Positive observation refuses.
                    let mut state = poisoned.into_inner();
                    if state.handle.is_none() && !state.attached {
                        state.handle = Some(handle);
                        state.attached = true;
                    }
                    return Err(UNAVAILABLE.into());
                }
            };
            if state.attached || state.handle.is_some() || state.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            // Custody precedes all validation that may fail after spawn. A
            // failed handoff closes the start channel and keeps this handle.
            state.handle = Some(handle);
            state.attached = true;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            task.exact(&inner)?;
            next(&mut inner)?;
            if inner.capture.is_some() {
                return Err(UNAVAILABLE.into());
            }
            state.released = true;
            release.send(()).map_err(|_| UNAVAILABLE)?;
        }
        Ok(())
    }
}
impl Run {
    fn validate_original(&self) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        let state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = owner.lock()?;
        task.exact(&inner)?;
        if !state.attached
            || !state.released
            || state.returned.is_some()
            || !Arc::ptr_eq(&self.resources, &task.resources)
            || !Arc::ptr_eq(&self.executor, &task.executor)
            || !self.controls.same(&task.controls)
            || !self
                .resources
                .workspace_request_matches(&self.job.request)?
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn finish(&mut self, success: bool) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        let mut state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        task.exact(&inner)?;
        if self.finished
            || state.returned.is_some()
            || !inner
                .entries
                .get(&(Family::WorkspacePreparation, task.original))
                .is_some_and(|e| e.state == State::Held)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.returned = Some(success);
        inner
            .entries
            .get_mut(&(Family::WorkspacePreparation, task.original))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        self.finished = true;
        Ok(())
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let Some(task) = self.task.upgrade() else {
            return;
        };
        let Some(owner) = task.owner.upgrade() else {
            return;
        };
        let Ok(mut inner) = owner.lock() else {
            return;
        };
        if task.exact(&inner).is_err() || next(&mut inner).is_err() {
            return;
        }
        if let Some(entry) = inner
            .entries
            .get_mut(&(Family::WorkspacePreparation, task.original))
        {
            entry.state = State::LostRecoveryRequired;
        }
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::WorkspacePreparation, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::WorkspacePreparation, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .workspace_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(crate) fn before_queue(&self) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if inner.capture.is_some()
            || !inner
                .entries
                .get(&(Family::WorkspacePreparation, self.original))
                .is_some_and(|e| e.state == State::Held)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        Ok(())
    }
    fn finish_native_join(&self, state: &mut TaskState, inner: &mut Inner) -> Result<()> {
        let joined = match self.native_join.load(Ordering::Acquire) {
            0 if state.joined.is_none() => return Ok(()),
            1 => true,
            2 => false,
            _ => return Err(UNAVAILABLE.into()),
        };
        if !state.attached || state.handle.is_some() {
            return Err(UNAVAILABLE.into());
        }
        if !state.joining && state.joined == Some(joined) {
            return Ok(());
        }
        if !state.joining || state.joined.is_some() {
            return Err(UNAVAILABLE.into());
        }
        self.exact(inner)?;
        next(inner)?;
        state.joining = false;
        state.joined = Some(joined);
        Ok(())
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        // Only task -> ledger nesting. No activity mutex spans a task wait,
        // callback, process poll, or native blocking runtime operation.
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        self.finish_native_join(&mut state, &mut inner)?;
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            // is_finished does not replace join or thread teardown. Move the
            // actual handle out while marking this observation unknown; no
            // activity/task lock may span OS join or final thread cleanup.
            next(&mut inner)?;
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            drop(inner);
            drop(state);
            let outcome = handle.join();
            self.native_join
                .compare_exchange(
                    0,
                    if outcome.is_ok() { 1 } else { 2 },
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .map_err(|_| UNAVAILABLE)?;
            // A panic payload can itself block or panic on destruction. The
            // original OS join is already retained before that arbitrary code.
            drop(outcome);
            #[cfg(test)]
            tests::after_native_join();
            state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            inner = owner.lock()?;
            self.exact(&inner)?;
            self.finish_native_join(&mut state, &mut inner)?;
        }
        let entry = inner
            .entries
            .get(&(Family::WorkspacePreparation, self.original))
            .ok_or(UNAVAILABLE)?;
        let status = match (entry.state, state.attached, state.released, state.joined) {
            (State::Held, false, false, None) => TaskStatus::AwaitingHandle,
            (State::Held, true, true, None) if state.handle.is_some() => TaskStatus::Running,
            (State::ReturnedRecoveryRequired, true, _, Some(_)) if state.returned.is_some() => {
                TaskStatus::JoinedRecoveryRequired
            }
            _ => TaskStatus::Unknown,
        };
        Ok(TaskView {
            original: self.original,
            job_id: self.job.job_id,
            status,
            stop_requested: self.controls.turn.load(Ordering::Acquire),
        })
    }
}
#[allow(dead_code)] // Collection remains incomplete; there is no activation issuer.
impl Collection {
    pub(crate) fn observe_workspace_tasks(&self) -> Result<WorkspaceObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::WorkspacePreparation)
                .collect::<Vec<_>>();
            if entries.len() != inner.workspace_tasks.len()
                || entries
                    .iter()
                    .any(|e| !inner.workspace_tasks.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.workspace_tasks.values().cloned().collect::<Vec<_>>()
        };
        for task in &tasks {
            task.observe(true)?;
        }
        let activity = self.observe()?;
        let mut members = Vec::with_capacity(tasks.len());
        for task in tasks {
            let view = task.observe(false)?;
            members.push(Member { task, view });
        }
        self.revalidate(&activity)?;
        Ok(WorkspaceObservation { activity, members })
    }
    pub(crate) fn revalidate_workspace_tasks(&self, observed: &WorkspaceObservation) -> Result<()> {
        self.revalidate(&observed.activity)?;
        for member in &observed.members {
            if member.task.observe(false)? != member.view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observed.activity)
    }
}
#[allow(dead_code)]
impl WorkspaceObservation {
    pub(crate) fn tasks(&self) -> impl Iterator<Item = &TaskView> {
        self.members.iter().map(|m| &m.view)
    }
}
#[cfg(test)]
#[path = "native_activity_workspace_task_tests.rs"]
mod tests;

/// The actual queued worker closure retains its exact resources, while its
/// backlink to the shared ledger is weak. Otherwise the retained workspace
/// channel would cycle through Ticket -> ledger -> task -> executor -> channel.
pub(crate) struct QueuedWorker {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    finished: bool,
}
impl Ticket {
    pub(crate) fn workspace_worker_queue(
        mut self,
        resources: &Arc<Resources>,
    ) -> Result<QueuedWorker> {
        {
            let mut inner = self.owner.lock()?;
            if self.family != Family::Worker
                || inner.capture.is_some()
                || !self.exact(&mut inner)?.attempted
                || !inner
                    .resources
                    .get(&(self.family, self.original))
                    .is_some_and(|r| Arc::ptr_eq(r, resources))
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
        }
        self.returned = true;
        Ok(QueuedWorker {
            owner: Arc::downgrade(&self.owner),
            original: self.original,
            generation: self.generation,
            resources: Arc::clone(resources),
            finished: false,
        })
    }
}
impl QueuedWorker {
    fn record(&self, state: State) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        if !inner
            .entries
            .get(&(Family::Worker, self.original))
            .is_some_and(|e| {
                e.generation == self.generation && e.attempted && e.state == State::Held
            })
            || !inner
                .resources
                .get(&(Family::Worker, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .entries
            .get_mut(&(Family::Worker, self.original))
            .ok_or(UNAVAILABLE)?
            .state = state;
        Ok(())
    }
    pub(crate) fn scope_returned(mut self) -> Result<()> {
        self.record(State::ReturnedRecoveryRequired)?;
        self.finished = true;
        Ok(())
    }
}
impl Drop for QueuedWorker {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.record(State::LostRecoveryRequired);
        }
    }
}

#[cfg(test)]
impl NativeActivity {
    pub(crate) fn workspace_task_count(&self) -> Result<usize> {
        Ok(self.lock()?.workspace_tasks.len())
    }
}
