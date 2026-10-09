//! Actual managed-probe preparation and one original workspace queue handoff.
//! The inner borrowed process owner stays in the existing retained WorkspaceTask.
use super::{resources::Resources, *};
use crate::{
    application_lock::ApplicationLockLease,
    managed_runtime_probe::{ManagedProbePhase, ManagedRuntimeProbeBroker},
    DesktopRuntime, WorkspaceExecutor,
};
use codeswitch_orchestrator::managed_runtime_probe::StartManagedRuntimeProbeRequest;
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    thread::JoinHandle,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QueueState {
    Unclaimed,
    Claimed,
    Entered,
    ReturnedRecoveryRequired,
    LostRecoveryRequired,
}
struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    returned: Option<bool>,
    joining: bool,
    joined: Option<bool>,
    queue: QueueState,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    broker: Arc<ManagedRuntimeProbeBroker>,
    workspaces: Arc<WorkspaceExecutor>,
    pub(crate) request: StartManagedRuntimeProbeRequest,
    pub(crate) stop: Arc<AtomicBool>,
    bound: AtomicBool,
    state: Mutex<TaskState>,
}
pub(crate) struct Admission {
    task: Arc<Task>,
    run: Run,
}
pub(crate) struct Run {
    task: Weak<Task>,
    finished: bool,
    pub(crate) resources: Arc<Resources>,
    pub(crate) broker: Arc<ManagedRuntimeProbeBroker>,
    pub(crate) workspaces: Arc<WorkspaceExecutor>,
    pub(crate) request: StartManagedRuntimeProbeRequest,
    stop: Arc<AtomicBool>,
}
pub(crate) struct Queued {
    task: Weak<Task>,
    resources: Arc<Resources>,
    stop: Arc<AtomicBool>,
    finished: bool,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    command: Uuid,
    probe: Uuid,
    job: Uuid,
    attached: bool,
    released: bool,
    returned: Option<bool>,
    joined: Option<bool>,
    queue: QueueState,
    stop: bool,
    state: State,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct ProbeObservation {
    activity: Observation,
    members: Vec<Member>,
}
impl Ticket {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn managed_probe(
        mut self,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        broker: &Arc<ManagedRuntimeProbeBroker>,
        workspaces: &Arc<WorkspaceExecutor>,
        request: &StartManagedRuntimeProbeRequest,
        stop: &Arc<AtomicBool>,
    ) -> Result<Admission> {
        if self.family != Family::ManagedProbe
            || self.original != request.command_id
            || !resources.managed_probe_matches(request)
            || !workspaces.belongs_to_activity(&self.owner)
        {
            return Err(UNAVAILABLE.into());
        }
        {
            let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
            verify_resources(resources, &current)?;
        }
        let task = Arc::new(Task {
            owner: Arc::downgrade(&self.owner),
            runtime: Arc::downgrade(runtime),
            original: self.original,
            generation: self.generation,
            resources: Arc::clone(resources),
            broker: Arc::clone(broker),
            workspaces: Arc::clone(workspaces),
            request: request.clone(),
            stop: Arc::clone(stop),
            bound: AtomicBool::new(false),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                released: false,
                returned: None,
                joining: false,
                joined: None,
                queue: QueueState::Unclaimed,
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
                || inner.managed_probes.contains_key(&self.original)
                || inner.managed_probes.values().any(|t| {
                    Arc::ptr_eq(&t.broker, broker)
                        && (t.request.job_id == request.job_id
                            || t.request.probe_id == request.probe_id)
                })
            {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner
                .managed_probes
                .insert(self.original, Arc::clone(&task));
        }
        self.returned = true;
        Ok(Admission {
            run: Run {
                task: Arc::downgrade(&task),
                finished: false,
                resources: Arc::clone(resources),
                broker: Arc::clone(broker),
                workspaces: Arc::clone(workspaces),
                request: request.clone(),
                stop: Arc::clone(stop),
            },
            task,
        })
    }
}
impl Admission {
    pub(crate) fn bind(&self) -> Result<()> {
        if self.task.bound.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        self.task.broker.bind_task(&self.task)?;
        self.task.bound.store(true, Ordering::Release);
        Ok(())
    }
    pub(crate) fn spawn(
        self,
        work: impl FnOnce(&Run) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        self.spawn_with(work, |work| {
            std::thread::Builder::new()
                .name("managed-probe-preparation".into())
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
            if inner.capture.is_some() || !task.bound.load(Ordering::Acquire) {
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
        if !Arc::ptr_eq(&task.resources, &self.resources)
            || !Arc::ptr_eq(&task.broker, &self.broker)
            || !Arc::ptr_eq(&task.workspaces, &self.workspaces)
            || !Arc::ptr_eq(&task.stop, &self.stop)
            || task.request != self.request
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
    /// This claim does not send or hold a ledger lock across WorkspaceExecutor.
    /// Its existing queue gate independently checks the same setup ledger.
    pub(crate) fn claim_queue(&self) -> Result<Queued> {
        self.validate_current()?;
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        let mut state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        task.exact(&inner)?;
        if inner.capture.is_some()
            || state.queue != QueueState::Unclaimed
            || state.returned.is_some()
            || self.stop.load(Ordering::Acquire)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.queue = QueueState::Claimed;
        Ok(Queued {
            task: self.task.clone(),
            resources: Arc::clone(&self.resources),
            stop: Arc::clone(&self.stop),
            finished: false,
        })
    }
    fn complete(mut self, success: bool) {
        if !success {
            self.stop.store(true, Ordering::Release);
            self.broker.update(
                self.request.probe_id,
                ManagedProbePhase::Interrupted,
                false,
                false,
                None,
            );
        }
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
            self.stop.store(true, Ordering::Release);
            self.broker.update(
                self.request.probe_id,
                ManagedProbePhase::Interrupted,
                false,
                false,
                None,
            );
            if let Some(task) = self.task.upgrade() {
                let _ = task.finish(None, State::LostRecoveryRequired);
            }
        }
    }
}
impl Queued {
    /// Called only on the actual existing workspace thread before its first
    /// probe effect. Saved queue/phase observations cannot manufacture this value.
    pub(crate) fn enter(self) -> Result<Self> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        task.validate_current()?;
        self.transition(&task, QueueState::Claimed, QueueState::Entered)?;
        Ok(self)
    }
    pub(crate) fn returned(mut self) {
        if let Some(task) = self.task.upgrade() {
            self.finished = self
                .transition(
                    &task,
                    QueueState::Entered,
                    QueueState::ReturnedRecoveryRequired,
                )
                .is_ok();
        }
    }
    fn transition(&self, task: &Task, expected: QueueState, next_state: QueueState) -> Result<()> {
        if !Arc::ptr_eq(&task.resources, &self.resources) || !Arc::ptr_eq(&task.stop, &self.stop) {
            return Err(UNAVAILABLE.into());
        }
        let mut state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = task.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        task.exact(&inner)?;
        if state.queue != expected {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.queue = next_state;
        Ok(())
    }
}
impl Drop for Queued {
    fn drop(&mut self) {
        if !self.finished {
            self.stop.store(true, Ordering::Release);
            if let Some(task) = self.task.upgrade() {
                if let Ok(mut state) = task.state.lock() {
                    if let Some(owner) = task.owner.upgrade() {
                        if let Ok(mut inner) = owner.lock() {
                            if task.exact(&inner).is_ok() && next(&mut inner).is_ok() {
                                state.queue = QueueState::LostRecoveryRequired;
                            }
                        }
                    }
                }
            }
        }
    }
}
impl Drop for Task {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::ManagedProbe, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::ManagedProbe, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .managed_probes
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn validate_current(&self) -> Result<()> {
        if self.stop.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        if !self.workspaces.belongs_to_activity(&owner) {
            return Err(UNAVAILABLE.into());
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        {
            let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
            verify_resources(&self.resources, &current)?;
        }
        if !self
            .resources
            .service()
            .managed_runtime_probe_owner_current(self.resources.session())
            .map_err(|_| UNAVAILABLE)?
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn finish(&self, returned: Option<bool>, kind: State) -> Result<()> {
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if state.returned.is_some() {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.returned = returned;
        inner
            .entries
            .get_mut(&(Family::ManagedProbe, self.original))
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
            probe: self.request.probe_id,
            job: self.request.job_id,
            attached: state.attached,
            released: state.released,
            returned: state.returned,
            joined: state.joined,
            queue: state.queue,
            stop: self.stop.load(Ordering::Acquire),
            state: inner
                .entries
                .get(&(Family::ManagedProbe, self.original))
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
                base: a,
                selected: sa,
            },
            ApplicationLockLease::Retained {
                base: b,
                selected: sb,
            },
        ) => {
            a.verify_root(b.root_path()).map_err(|_| UNAVAILABLE)?;
            b.verify_root(a.root_path()).map_err(|_| UNAVAILABLE)?;
            match (sa, sb) {
                (None, None) => Ok(()),
                (Some(a), Some(b)) => {
                    a.verify_root(b.root_path()).map_err(|_| UNAVAILABLE)?;
                    b.verify_root(a.root_path()).map_err(|_| UNAVAILABLE)?;
                    Ok(())
                }
                _ => Err(UNAVAILABLE.into()),
            }
        }
        #[cfg(test)]
        _ => Err(UNAVAILABLE.into()),
    }
}
#[allow(dead_code)] // Remains incomplete; original task presence is not quiescence.
impl Collection {
    pub(crate) fn observe_managed_probes(&self) -> Result<ProbeObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::ManagedProbe)
                .collect::<Vec<_>>();
            if entries.len() != inner.managed_probes.len()
                || entries
                    .iter()
                    .any(|e| !inner.managed_probes.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.managed_probes.values().cloned().collect::<Vec<_>>()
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
        Ok(ProbeObservation { activity, members })
    }
    pub(crate) fn revalidate_managed_probes(&self, observed: &ProbeObservation) -> Result<()> {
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
#[path = "native_activity_managed_probe_tests.rs"]
mod tests;
