//! Retained local simulation metadata. No agent, repository, archive output,
//! provider or process owner is released by this family.
use super::{consent_join, resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::{
    simulation_commands::{NativeSimulationCommand, SimulationRequest},
    AppSnapshot,
};
use serde::Serialize;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, MutexGuard, Weak,
};
use std::time::{Duration, Instant};
const ACTIVE: usize = 4;
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct View {
    pub request_id: Uuid,
    pub returned: bool,
    pub joined: bool,
    pub stopped: bool,
    pub recovery_required: bool,
    pub request_digest: String,
    pub snapshot: Option<AppSnapshot>,
    pub error: Option<String>,
    pub publication: Option<Uuid>,
}
struct Reply {
    join: consent_join::Slot<AppSnapshot>,
    publication: Uuid,
    offered: bool,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    original: Uuid,
    request: SimulationRequest,
    request_digest: String,
    prepared: Mutex<Option<NativeSimulationCommand>>,
    generation: u64,
    resources: Arc<Resources>,
    stopped: Arc<AtomicBool>,
    returned: AtomicBool,
    effect_entered: AtomicBool,
    reply: Mutex<Reply>,
    #[cfg(test)]
    cleanup: Mutex<Option<tests::TlsCleanup>>,
    #[cfg(test)]
    boundary: Mutex<Option<tests::BoundaryPause>>,
    #[cfg(test)]
    contentions: std::sync::atomic::AtomicUsize,
}
pub(crate) fn submit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: SimulationRequest,
) -> Result<View> {
    let task = admit(activity, runtime, request)?;
    task.spawn()?;
    task.view()
}
fn admit(
    activity: &Arc<NativeActivity>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: SimulationRequest,
) -> Result<Arc<Task>> {
    let original = request.command_id;
    let request_digest = request.digest().map_err(|e| e.to_string())?;
    if original.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .simulation_controls
        .lock()
        .map_err(|_| UNAVAILABLE)?;
    if let Some(task) = inner.simulation_tasks.get(&original) {
        if task.request_digest != request_digest || !task.runtime.ptr_eq(&Arc::downgrade(runtime)) {
            return Err(UNAVAILABLE.into());
        }
        task.current(&current)?;
        task.exact(&inner)?;
        if !controls
            .get(&original)
            .is_some_and(|held| Arc::ptr_eq(held, &task.stopped))
        {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Arc::clone(task));
    }
    if inner
        .entries
        .contains_key(&(Family::SimulationCommand, original))
        || inner
            .resources
            .contains_key(&(Family::SimulationCommand, original))
        || controls.contains_key(&original)
    {
        return Err(UNAVAILABLE.into());
    }
    if inner.capture.is_some()
        || inner.entries.len() >= LIMIT
        || inner.simulation_tasks.len() >= ACTIVE
    {
        return Err(UNAVAILABLE.into());
    }
    let resources = Resources::simulation_command(&current, original, request_digest.clone())?;
    let generation = next(&mut inner)?;
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        runtime: Arc::downgrade(runtime),
        original,
        request,
        request_digest,
        prepared: Mutex::new(None),
        generation,
        resources: Arc::clone(&resources),
        stopped: Arc::new(AtomicBool::new(false)),
        returned: AtomicBool::new(false),
        effect_entered: AtomicBool::new(false),
        reply: Mutex::new(Reply {
            join: consent_join::Slot::default(),
            publication: Uuid::new_v4(),
            offered: false,
        }),
        #[cfg(test)]
        cleanup: Mutex::new(None),
        #[cfg(test)]
        boundary: Mutex::new(None),
        #[cfg(test)]
        contentions: std::sync::atomic::AtomicUsize::new(0),
    });
    // Every map was checked before publication; partial originals cannot be replaced.
    controls.insert(original, Arc::clone(&task.stopped));
    inner.entries.insert(
        (Family::SimulationCommand, original),
        Entry {
            family: Family::SimulationCommand,
            original,
            generation,
            state: State::Held,
            attempted: true,
        },
    );
    inner
        .resources
        .insert((Family::SimulationCommand, original), resources);
    inner.simulation_tasks.insert(original, Arc::clone(&task));
    Ok(task)
}
fn task(activity: &Arc<NativeActivity>, original: Uuid) -> Result<Arc<Task>> {
    activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .simulation_tasks
        .get(&original)
        .cloned()
        .ok_or_else(|| UNAVAILABLE.into())
}
pub(crate) fn status(activity: &Arc<NativeActivity>, original: Uuid) -> Result<View> {
    task(activity, original)?.view()
}
pub(crate) fn list(activity: &Arc<NativeActivity>) -> Result<Vec<View>> {
    let tasks: Vec<_> = activity
        .inner
        .try_lock()
        .map_err(|_| UNAVAILABLE)?
        .simulation_tasks
        .values()
        .cloned()
        .collect();
    tasks.iter().map(|task| task.view()).collect()
}
pub(crate) fn stop(activity: &Arc<NativeActivity>, original: Uuid) -> Result<()> {
    let stopped = activity
        .simulation_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&original)
        .cloned()
        .ok_or(UNAVAILABLE)?;
    stopped.store(true, Ordering::Release);
    Ok(())
}
pub(crate) fn stop_all(activity: &Arc<NativeActivity>) {
    for stopped in activity
        .simulation_controls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .values()
    {
        stopped.store(true, Ordering::Release);
    }
}
pub(crate) fn acknowledge(
    activity: &Arc<NativeActivity>,
    original: Uuid,
    publication: Uuid,
) -> Result<()> {
    if original.is_nil() || publication.is_nil() {
        return Err(UNAVAILABLE.into());
    }
    let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
    let mut controls = activity
        .simulation_controls
        .try_lock()
        .map_err(|_| UNAVAILABLE)?;
    let Some(task) = inner.simulation_tasks.get(&original).cloned() else {
        if inner
            .entries
            .contains_key(&(Family::SimulationCommand, original))
            || inner
                .resources
                .contains_key(&(Family::SimulationCommand, original))
            || controls.contains_key(&original)
        {
            return Err(UNAVAILABLE.into());
        }
        return Ok(());
    };
    task.exact(&inner)?;
    if !controls
        .get(&original)
        .is_some_and(|control| Arc::ptr_eq(control, &task.stopped))
    {
        return Err(UNAVAILABLE.into());
    }
    let reply = task.reply.try_lock().map_err(|_| UNAVAILABLE)?;
    if (task.effect_entered.load(Ordering::Acquire)
        && reply
            .join
            .pending
            .as_ref()
            .is_some_and(|value| value.is_err()))
        || !reply.join.joined
        || reply.join.pending.is_none()
        || !reply.offered
        || reply.publication != publication
    {
        return Err(UNAVAILABLE.into());
    }
    next(&mut inner)?;
    inner.entries.remove(&(Family::SimulationCommand, original));
    inner
        .resources
        .remove(&(Family::SimulationCommand, original));
    inner.simulation_tasks.remove(&original);
    controls.remove(&original);
    Ok(())
}
enum BoundaryError {
    Contended,
    Invalid(String),
}
fn boundary_lock<T>(value: &Mutex<T>) -> std::result::Result<MutexGuard<'_, T>, BoundaryError> {
    value.try_lock().map_err(|error| match error {
        std::sync::TryLockError::WouldBlock => BoundaryError::Contended,
        std::sync::TryLockError::Poisoned(_) => BoundaryError::Invalid(UNAVAILABLE.into()),
    })
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .simulation_tasks
            .get(&self.original)
            .is_some_and(|owner| std::ptr::eq(owner.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::SimulationCommand, self.original))
                .is_some_and(|entry| entry.generation == self.generation && entry.attempted)
            || !inner
                .resources
                .get(&(Family::SimulationCommand, self.original))
                .is_some_and(|held| Arc::ptr_eq(held, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self, current: &DesktopRuntime) -> Result<()> {
        if !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        runtime_inspection::same_leases(
            self.resources.application_lock(),
            &current._application_lock,
        )
    }
    fn live(&self, deadline: Instant) -> Result<()> {
        if self.stopped.load(Ordering::Acquire) || Instant::now() >= deadline {
            return Err(
                "Original simulation command stopped or reached its bounded deadline.".into(),
            );
        }
        Ok(())
    }
    fn spawn(self: &Arc<Self>) -> Result<()> {
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        if reply.join.attempted {
            return Ok(());
        }
        reply.join.attempted = true;
        reply.join.original = Some(self.original);
        let (release, wait) = mpsc::sync_channel(1);
        let owner = Arc::clone(self);
        reply.join.handle = Some(
            std::thread::Builder::new()
                .name(format!("simulation-command-{}", self.original))
                .spawn(move || {
                    wait.recv().map_err(|_| UNAVAILABLE)?;
                    #[cfg(test)]
                    if let Some(cleanup) = owner.cleanup.lock().map_err(|_| UNAVAILABLE)?.take() {
                        tests::install_cleanup(cleanup);
                    }
                    let result = owner.perform();
                    owner.returned.store(true, Ordering::Release);
                    result
                })
                .map_err(|_| UNAVAILABLE)?,
        );
        // Both actual handles are retained before the original effect can run.
        consent_join::retain_observer(&mut reply.join)?;
        release.try_send(()).map_err(|_| UNAVAILABLE)?;
        Ok(())
    }
    fn perform(&self) -> Result<AppSnapshot> {
        let deadline = Instant::now() + Duration::from_secs(120);
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let service = self.resources.service();
        let session = self.resources.session();
        {
            let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
            self.current(&current)?;
        }
        let prepared = service
            .prepare_simulation_command(session, &self.request, &self.stopped)
            .map_err(|e| e.to_string())?;
        let mut held = self.prepared.lock().map_err(|_| UNAVAILABLE)?;
        if held.is_some() {
            return Err(UNAVAILABLE.into());
        }
        *held = Some(prepared);
        let original = held.as_mut().ok_or(UNAVAILABLE)?;
        while !original.complete() {
            self.live(deadline)?;
            {
                let current = runtime.lock().map_err(|_| UNAVAILABLE)?;
                self.current(&current)?;
            }
            service
                .advance_simulation_command(session, original, &self.stopped)
                .map_err(|e| e.to_string())?;
        }
        #[cfg(test)]
        if let Some(boundary) = self.boundary.lock().map_err(|_| UNAVAILABLE)?.take() {
            boundary.wait()?;
        }
        self.commit_prepared(&runtime, original, deadline)
    }
    // Wait only on typed native mutex contention, on this already-retained
    // worker and preparation. Every failed acquisition drops runtime/Store and
    // partial native guards before the wait; neither prepare nor commit retries.
    fn commit_prepared(
        &self,
        runtime: &Mutex<DesktopRuntime>,
        original: &mut NativeSimulationCommand,
        deadline: Instant,
    ) -> Result<AppSnapshot> {
        loop {
            if Instant::now() >= deadline {
                return Err(UNAVAILABLE.into());
            }
            match self.try_commit_prepared(runtime, original) {
                Ok(snapshot) => return Ok(snapshot),
                Err(BoundaryError::Invalid(error)) => return Err(error),
                Err(BoundaryError::Contended) => {
                    #[cfg(test)]
                    self.contentions.fetch_add(1, Ordering::Release);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
    fn try_commit_prepared(
        &self,
        runtime: &Mutex<DesktopRuntime>,
        original: &mut NativeSimulationCommand,
    ) -> std::result::Result<AppSnapshot, BoundaryError> {
        let current = boundary_lock(runtime)?;
        self.current(&current).map_err(BoundaryError::Invalid)?;
        // original → runtime → Store → nonblocking native ledger. No status
        // or admission path takes the original preparation lock. The real
        // transaction observes the same Stop control directly before apply.
        let dispatch = self
            .resources
            .service()
            .simulation_command_dispatch(self.resources.session(), original, &self.stopped)
            .map_err(|e| BoundaryError::Invalid(e.to_string()))?;
        let activity = self
            .owner
            .upgrade()
            .ok_or_else(|| BoundaryError::Invalid(UNAVAILABLE.into()))?;
        let inner = boundary_lock(&activity.inner)?;
        self.exact(&inner).map_err(BoundaryError::Invalid)?;
        let controls = boundary_lock(&activity.simulation_controls)?;
        if inner.capture.is_some()
            || !controls
                .get(&self.original)
                .is_some_and(|held| Arc::ptr_eq(held, &self.stopped))
        {
            return Err(BoundaryError::Invalid(UNAVAILABLE.into()));
        }
        drop(controls);
        self.effect_entered.store(true, Ordering::Release);
        dispatch
            .commit()
            .map_err(|e| BoundaryError::Invalid(e.to_string()))
    }
    fn view(&self) -> Result<View> {
        let mut reply = self.reply.try_lock().map_err(|_| UNAVAILABLE)?;
        consent_join::observe(&mut reply.join)?;
        if reply.join.joined && reply.join.pending.is_some() {
            reply.offered = true;
        }
        let result = reply
            .join
            .joined
            .then_some(reply.join.pending.as_ref())
            .flatten();
        Ok(View {
            request_id: self.original,
            returned: self.returned.load(Ordering::Acquire),
            joined: reply.join.joined,
            stopped: self.stopped.load(Ordering::Acquire),
            recovery_required: self.effect_entered.load(Ordering::Acquire)
                && result.is_some_and(|value| value.is_err()),
            request_digest: self.request_digest.clone(),
            snapshot: result.and_then(|r| r.as_ref().ok()).cloned(),
            error: result.and_then(|r| r.as_ref().err()).cloned(),
            publication: reply.offered.then_some(reply.publication),
        })
    }
}
#[cfg(test)]
#[path = "native_activity_simulation_command_tests.rs"]
mod tests;
