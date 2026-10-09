//! One original qualification experiment thread. The actual borrowed workspace
//! owner stays on that thread; reports, return and join never settle its effects.
use super::{resources::Resources, *};
use crate::{
    application_lock::ApplicationLockLease,
    experiment_broker::{Controls, DesktopExperimentBroker, Identities, PrepareExperiment},
    DesktopRuntime,
};
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    thread::JoinHandle,
};

struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    returned: Option<bool>,
    joining: bool,
    joined: Option<bool>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    broker: Arc<DesktopExperimentBroker>,
    pub(crate) ids: Identities,
    pub(crate) request: PrepareExperiment,
    pub(crate) controls: Arc<Controls>,
    directory: PathBuf,
    lane_bound: AtomicBool,
    state: Mutex<TaskState>,
}
pub(crate) struct Admission {
    task: Arc<Task>,
    run: Run,
}
/// Exact native resource owners, no saved phase-to-owner conversion. The weak
/// task link prevents the retained handle/worker from retaining its own ledger.
pub(crate) struct Run {
    task: Weak<Task>,
    finished: bool,
    pub(crate) resources: Arc<Resources>,
    pub(crate) broker: Arc<DesktopExperimentBroker>,
    pub(crate) ids: Identities,
    pub(crate) request: PrepareExperiment,
    pub(crate) controls: Arc<Controls>,
    pub(crate) directory: PathBuf,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub command: Uuid,
    pub experiment: Uuid,
    pub thread_attached: bool,
    pub start_released: bool,
    pub callback_returned: Option<bool>,
    pub original_thread_joined: Option<bool>,
    pub stop_requested: bool,
    pub shutdown_requested: bool,
    pub state: State,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct ExperimentObservation {
    activity: Observation,
    members: Vec<Member>,
}
impl Ticket {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn experiment_task(
        mut self,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        broker: &Arc<DesktopExperimentBroker>,
        ids: &Identities,
        request: &PrepareExperiment,
        controls: &Arc<Controls>,
    ) -> Result<Admission> {
        if self.family != Family::Experiment
            || self.original != request.command_id
            || request.expected_capacity_revision != 0
            || [
                ids.experiment,
                ids.volume,
                ids.workspace,
                ids.intent,
                ids.attempt,
            ]
            .iter()
            .any(Uuid::is_nil)
            || !resources.experiment_matches(request.command_id, ids.experiment)
        {
            return Err(UNAVAILABLE.into());
        }
        let directory = {
            let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
            verify_resources(resources, &runtime)?;
            runtime.application_directory.clone()
        };
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            runtime: Arc::downgrade(runtime),
            original: self.original,
            generation: self.generation,
            resources: Arc::clone(resources),
            broker: Arc::clone(broker),
            ids: ids.clone(),
            request: request.clone(),
            controls: Arc::clone(controls),
            directory: directory.clone(),
            lane_bound: AtomicBool::new(false),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                returned: None,
                joining: false,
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
                || inner.experiment_tasks.contains_key(&self.original)
                || inner
                    .experiment_tasks
                    .values()
                    .any(|t| Arc::ptr_eq(&t.broker, broker))
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .experiment_tasks
                .insert(self.original, Arc::clone(&task));
        }
        self.returned = true;
        Ok(Admission {
            run: Run {
                task: Arc::downgrade(&task),
                finished: false,
                resources: Arc::clone(resources),
                broker: Arc::clone(broker),
                ids: ids.clone(),
                request: request.clone(),
                controls: Arc::clone(controls),
                directory,
            },
            task,
        })
    }
}
impl Admission {
    pub(crate) fn bind_lane(&self) -> Result<()> {
        if self.task.lane_bound.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        self.task.broker.bind_native_task(&self.task)?;
        self.task.lane_bound.store(true, Ordering::Release);
        Ok(())
    }
    /// Accounting adapter for the one fixed broker native::run callsite. It
    /// grants no experiment capacity, mount, process or verification capability.
    pub(crate) fn spawn(
        self,
        work: impl FnOnce(&Run) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.spawn_with(work, |work| {
            std::thread::Builder::new()
                .name("qualification-experiment-owner".into())
                .spawn(work)
        })
    }
    fn spawn_with(
        self,
        work: impl FnOnce(&Run) -> Result<()> + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<()> {
        let Admission { task, run } = self;
        task.validate_current()?;
        {
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if inner.capture.is_some() || !task.lane_bound.load(Ordering::Acquire) {
                return Err(UNAVAILABLE.into());
            }
        }
        let (release, wait) = mpsc::sync_channel(1);
        let handle = spawn(Box::new(move || {
            let success = match wait.recv() {
                Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run.validate_started()?;
                    work(&run)
                }))
                .is_ok_and(|r| r.is_ok()),
                Err(_) => false,
            };
            run.controls.cancel();
            run.complete(success);
        }))
        .map_err(|_| UNAVAILABLE)?;
        {
            let mut state = match task.state.lock() {
                Ok(s) => s,
                Err(p) => {
                    let mut s = p.into_inner();
                    s.handle = Some(handle);
                    s.attached = true;
                    return Err(UNAVAILABLE.into());
                }
            };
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
    pub(crate) fn validate_current(&self) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(&self.resources, &task.resources)
            || !Arc::ptr_eq(&self.controls, &task.controls)
            || !Arc::ptr_eq(&self.broker, &task.broker)
            || self.ids != task.ids
            || self.request != task.request
            || self.directory != task.directory
        {
            return Err(UNAVAILABLE.into());
        }
        task.validate_current()
    }
    fn validate_started(&self) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        {
            let state = task.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
            let inner = owner.lock()?;
            task.exact(&inner)?;
            if !state.attached || !state.released || state.returned.is_some() {
                return Err(UNAVAILABLE.into());
            }
        }
        self.validate_current()
    }
    fn complete(mut self, success: bool) {
        if let Some(task) = self.task.upgrade() {
            self.finished = task
                .finish(Some(success), State::ReturnedRecoveryRequired)
                .is_ok();
        }
    }
}
impl Drop for Run {
    fn drop(&mut self) {
        if !self.finished {
            self.controls.cancel();
            if let Some(task) = self.task.upgrade() {
                let _ = task.finish(None, State::LostRecoveryRequired);
            }
        }
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        // A lost app/ledger may request only negative cleanup. The original
        // thread/borrowed owner perform that cleanup; no Drop means settlement.
        self.controls.request_shutdown();
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::Experiment, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::Experiment, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .experiment_tasks
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(crate) fn validate_current(&self) -> Result<()> {
        if self.controls.cancelled() || self.controls.shutdown_requested() {
            return Err(UNAVAILABLE.into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        {
            let runtime = runtime.lock().map_err(|_| UNAVAILABLE)?;
            if runtime.application_directory != self.directory {
                return Err(UNAVAILABLE.into());
            }
            verify_resources(&self.resources, &runtime)?;
        }
        // Authenticate the current Core and existing reservation ledger without
        // issuing capacity. The original native owner independently validates
        // its exact reservation on effects; this read is not that capability.
        self.resources
            .service()
            .qualification_experiments()
            .snapshot(self.resources.session())
            .map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    /// Holds only the short original ledger guard across the fixed bounded
    /// mailbox send. Source checks happen before the broker mutex is acquired.
    pub(crate) fn with_queue<T>(&self, send: impl FnOnce() -> Result<T>) -> Result<T> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if inner.capture.is_some()
            || !self.lane_bound.load(Ordering::Acquire)
            || !inner
                .entries
                .get(&(Family::Experiment, self.original))
                .is_some_and(|e| e.state == State::Held)
            || self.controls.cancelled()
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        send()
    }
    fn finish(&self, returned: Option<bool>, kind: State) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if !inner
            .entries
            .get(&(Family::Experiment, self.original))
            .is_some_and(|e| e.state == State::Held)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.returned = returned;
        inner
            .entries
            .get_mut(&(Family::Experiment, self.original))
            .ok_or(UNAVAILABLE)?
            .state = kind;
        Ok(())
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if state.joining {
            return Err(UNAVAILABLE.into());
        }
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            next(&mut inner)?;
            drop(inner);
            drop(state);
            let joined = handle.join().is_ok();
            state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            inner = owner.lock()?;
            self.exact(&inner)?;
            if !state.joining || state.handle.is_some() || state.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.joining = false;
            state.joined = Some(joined);
        }
        Ok(TaskView {
            command: self.original,
            experiment: self.ids.experiment,
            thread_attached: state.attached,
            start_released: state.released,
            callback_returned: state.returned,
            original_thread_joined: state.joined,
            stop_requested: self.controls.cancelled(),
            shutdown_requested: self.controls.shutdown_requested(),
            state: inner
                .entries
                .get(&(Family::Experiment, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
        })
    }
}
fn verify_resources(resources: &Resources, runtime: &DesktopRuntime) -> Result<()> {
    if !Arc::ptr_eq(resources.service(), &runtime.service)
        || !Arc::ptr_eq(resources.session(), &runtime.execution_session)
        || !Arc::ptr_eq(resources.blobs(), &runtime.blobs)
    {
        return Err(UNAVAILABLE.into());
    }
    match (resources.application_lock(), &runtime._application_lock) {
        (
            ApplicationLockLease::Retained {
                base: left,
                selected: ls,
            },
            ApplicationLockLease::Retained {
                base: right,
                selected: rs,
            },
        ) => {
            left.verify_root(right.root_path())
                .map_err(|_| UNAVAILABLE)?;
            right
                .verify_root(left.root_path())
                .map_err(|_| UNAVAILABLE)?;
            match (ls, rs) {
                (None, None) => Ok(()),
                (Some(left), Some(right)) => {
                    left.verify_root(right.root_path())
                        .map_err(|_| UNAVAILABLE)?;
                    right
                        .verify_root(left.root_path())
                        .map_err(|_| UNAVAILABLE)?;
                    Ok(())
                }
                _ => Err(UNAVAILABLE.into()),
            }
        }
        #[cfg(test)]
        _ => Err(UNAVAILABLE.into()),
    }
}
#[allow(dead_code)] // Missing native producers/physical settlement remain explicit.
impl Collection {
    pub(crate) fn observe_experiment_tasks(&self) -> Result<ExperimentObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::Experiment)
                .collect::<Vec<_>>();
            if entries.len() != inner.experiment_tasks.len()
                || entries
                    .iter()
                    .any(|e| !inner.experiment_tasks.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.experiment_tasks.values().cloned().collect::<Vec<_>>()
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
        Ok(ExperimentObservation { activity, members })
    }
    pub(crate) fn revalidate_experiment_tasks(
        &self,
        observed: &ExperimentObservation,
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
#[cfg(test)]
#[path = "native_activity_experiment_task_tests.rs"]
mod tests;
