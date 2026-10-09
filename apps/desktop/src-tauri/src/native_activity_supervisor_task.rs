//! Original supervisor task custody. The actual native turn stays on the worker
//! stack; task return/join is never process, lease, or archive settlement.
use super::{resources::Resources, *};
use codeswitch_orchestrator::{
    supervisor_request::PrepareSupervisorRequest, supervisor_turn_desktop::SupervisorTurnRegistry,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Wake, Waker},
};

struct TaskState {
    handle: Option<tauri::async_runtime::JoinHandle<()>>,
    attached: bool,
    released: bool,
    returned: Option<bool>,
    joined: Option<bool>,
}
/// Same-ledger original, installed before scheduling. It has no strong broker
/// or activity backlink; its handle cannot keep the ledger alive through them.
pub(super) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    request: PrepareSupervisorRequest,
    resources: Arc<Resources>,
    turns: Arc<SupervisorTurnRegistry>,
    stop: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    state: Mutex<TaskState>,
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
    pub(crate) request: PrepareSupervisorRequest,
    pub(crate) resources: Arc<Resources>,
    pub(crate) turns: Arc<SupervisorTurnRegistry>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) shutdown: Arc<AtomicBool>,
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
    pub request_id: Uuid,
    pub status: TaskStatus,
    pub stop_requested: bool,
    pub shutdown_requested: bool,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct SupervisorObservation {
    activity: Observation,
    members: Vec<Member>,
}

impl Ticket {
    /// Consumes the actual admitted, resource-bound ticket. The task takes over
    /// its original obligation; no second ticket or operation ID is generated.
    pub(crate) fn supervisor_task(
        mut self,
        resources: &Arc<Resources>,
        request: &PrepareSupervisorRequest,
        turns: &Arc<SupervisorTurnRegistry>,
        stop: &Arc<AtomicBool>,
        shutdown: &Arc<AtomicBool>,
    ) -> Result<Admission> {
        request.validate_shape().map_err(|_| UNAVAILABLE)?;
        if self.family != Family::Supervisor || !resources.supervisor_request_matches(request)? {
            return Err(UNAVAILABLE.into());
        }
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            original: self.original,
            generation: self.generation,
            request: request.clone(),
            resources: Arc::clone(resources),
            turns: Arc::clone(turns),
            stop: Arc::clone(stop),
            shutdown: Arc::clone(shutdown),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                returned: None,
                joined: None,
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
                || inner.supervisor_tasks.contains_key(&self.original)
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .supervisor_tasks
                .insert(self.original, Arc::clone(&task));
        }
        // The non-copyable Run now records return/loss through its weak original
        // link. Keeping the strong Ticket in a task would cycle via JoinHandle.
        self.returned = true;
        Ok(Admission {
            run: Run {
                task: Arc::downgrade(&task),
                finished: false,
                request: request.clone(),
                resources: Arc::clone(resources),
                turns: Arc::clone(turns),
                stop: Arc::clone(stop),
                shutdown: Arc::clone(shutdown),
            },
            task,
        })
    }
}
impl Admission {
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
        let handle = tauri::async_runtime::spawn_blocking(move || {
            let result = match wait.recv() {
                Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run.validate_original()?;
                    work(&run)
                }))
                .is_ok_and(|result| result.is_ok()),
                Err(_) => false,
            };
            let _ = run.finish(result);
        });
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
            || !Arc::ptr_eq(&self.turns, &task.turns)
            || !Arc::ptr_eq(&self.stop, &task.stop)
            || !Arc::ptr_eq(&self.shutdown, &task.shutdown)
            || !self.resources.supervisor_request_matches(&self.request)?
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
                .get(&(Family::Supervisor, task.original))
                .is_some_and(|e| e.state == State::Held)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.returned = Some(success);
        inner
            .entries
            .get_mut(&(Family::Supervisor, task.original))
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
        if let Some(entry) = inner.entries.get_mut(&(Family::Supervisor, task.original)) {
            entry.state = State::LostRecoveryRequired;
        }
    }
}
struct NoWake;
impl Wake for NoWake {
    fn wake(self: Arc<Self>) {}
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::Supervisor, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::Supervisor, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .supervisor_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        // Only task -> ledger nesting. No activity mutex spans a task wait,
        // callback, process poll, or native blocking runtime operation.
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if join
            && state
                .handle
                .as_ref()
                .is_some_and(|h| h.inner().is_finished())
        {
            let waker = Waker::from(Arc::new(NoWake));
            let mut cx = Context::from_waker(&waker);
            // One poll of an actual completed task, never block_on in a runtime.
            if let Poll::Ready(result) =
                Pin::new(state.handle.as_mut().ok_or(UNAVAILABLE)?).poll(&mut cx)
            {
                next(&mut inner)?;
                state.handle = None;
                state.joined = Some(result.is_ok());
            }
        }
        let entry = inner
            .entries
            .get(&(Family::Supervisor, self.original))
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
            request_id: self.request.request_id().map_err(|_| UNAVAILABLE)?,
            status,
            stop_requested: self.stop.load(Ordering::Acquire),
            shutdown_requested: self.shutdown.load(Ordering::Acquire),
        })
    }
}
#[allow(dead_code)] // Collection remains incomplete; there is no activation issuer.
impl Collection {
    pub(crate) fn observe_supervisor_tasks(&self) -> Result<SupervisorObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::Supervisor)
                .collect::<Vec<_>>();
            if entries.len() != inner.supervisor_tasks.len()
                || entries
                    .iter()
                    .any(|e| !inner.supervisor_tasks.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.supervisor_tasks.values().cloned().collect::<Vec<_>>()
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
        Ok(SupervisorObservation { activity, members })
    }
    pub(crate) fn revalidate_supervisor_tasks(
        &self,
        observed: &SupervisorObservation,
    ) -> Result<()> {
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
impl SupervisorObservation {
    pub(crate) fn tasks(&self) -> impl Iterator<Item = &TaskView> {
        self.members.iter().map(|m| &m.view)
    }
}
#[cfg(test)]
#[path = "native_activity_supervisor_task_tests.rs"]
mod tests;
