//! Actual startup task custody in the setup-created ledger. Joining this worker
//! does not settle any recovery/inbox child, certify a store, or grant activation.
use super::{resources::Resources, *};
use crate::{application_lock::ApplicationLockLease, startup::StartupControl};
use codeswitch_orchestrator::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::BlobStore;
use std::{
    sync::{
        atomic::{AtomicU8, Ordering},
        Weak,
    },
    thread::JoinHandle,
};

struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    metadata_genesis: Option<u64>,
    joined: Option<bool>,
    joining: bool,
    returned: Option<bool>,
    resources: Option<Arc<Resources>>,
}
/// Stored in the same native ledger before the actual spawn. The control's
/// progress/Stop allocations are original; no receipt/status can create this.
pub(super) struct Task {
    activity: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    control: StartupControl,
    state: Mutex<TaskState>,
    // Written once, only after joining the retained native handle. The result
    // survives a contended task lock instead of losing the consumed handle.
    native_join: AtomicU8,
}
/// Worker-side original ticket. Dropping it preserves the retained task and
/// any published resources as an unknown obligation.
pub(crate) struct Admission {
    ticket: Ticket,
    task: Arc<Task>,
}
/// StartupControl carries only a weak backlink: ledger -> task -> control does
/// not cycle back into the ledger or the published DesktopRuntime.
#[derive(Clone)]
pub(crate) struct Link {
    task: Weak<Task>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkerState {
    Running,
    JoinedPublished,
    JoinedRecoveryRequired,
    Unknown,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WorkerView {
    pub original: Uuid,
    pub state: WorkerState,
}
struct Member {
    task: Arc<Task>,
    view: WorkerView,
}
pub(crate) struct StartupObservation {
    activity: Observation,
    members: Vec<Member>,
}
impl NativeActivity {
    pub(crate) fn admit_startup(self: &Arc<Self>, control: &StartupControl) -> Result<Admission> {
        let original = control.original_id()?;
        let mut ticket = self.admit(Family::Startup, original)?;
        let task = Arc::new(Task {
            activity: Arc::downgrade(self),
            original,
            generation: ticket.generation,
            control: control.clone(),
            native_join: AtomicU8::new(0),
            state: Mutex::new(TaskState {
                handle: None,
                attached: false,
                metadata_genesis: None,
                joined: None,
                joining: false,
                returned: None,
                resources: None,
            }),
        });
        {
            let mut inner = self.lock()?;
            ticket.exact(&mut inner)?;
            if inner.startup_workers.contains_key(&original) {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            inner.startup_workers.insert(original, Arc::clone(&task));
        }
        ticket.begin()?;
        Ok(Admission { ticket, task })
    }
}
impl Admission {
    pub(crate) fn link(&self) -> Link {
        Link {
            task: Arc::downgrade(&self.task),
        }
    }
    pub(crate) fn handle_slot(&self) -> HandleSlot {
        HandleSlot {
            task: Arc::clone(&self.task),
        }
    }
    pub(crate) fn returned(self, published: bool) -> Result<()> {
        {
            let mut state = self.task.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.task.activity.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.task.exact(&inner)?;
            self.ticket.exact(&mut inner)?;
            if state.returned.is_some() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.returned = Some(published);
        }
        self.ticket.scope_returned()
    }
}
/// Main-thread handoff retained independently while the original worker owns
/// its ticket. The actual worker cannot enter initialization until this exact
/// handle has been installed and its native one-use start channel is released.
pub(crate) struct HandleSlot {
    task: Arc<Task>,
}
impl HandleSlot {
    pub(crate) fn install(self, handle: JoinHandle<()>) -> Result<()> {
        let mut state = self.task.state.lock().map_err(|_| UNAVAILABLE)?;
        if state.attached || state.handle.is_some() || state.joined.is_some() {
            return Err(UNAVAILABLE.into());
        }
        state.handle = Some(handle);
        state.attached = true;
        let owner = self.task.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.task.exact(&inner)?;
        // The actual first admission -> insertion -> begin sequence is 1,2,3.
        // Any other native mutation makes this narrow startup opportunity absent.
        let initial = self.task.generation == 1 && inner.generation == 3;
        let attached = next(&mut inner)?;
        state.metadata_genesis = initial.then_some(attached);
        Ok(())
    }
}
impl Task {
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::Startup, self.original))
            .is_some_and(|entry| entry.generation == self.generation && entry.attempted)
            || !inner
                .startup_workers
                .get(&self.original)
                .is_some_and(|task| std::ptr::eq(task.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn view(&self, state: &TaskState, entry: &Entry) -> WorkerView {
        let value = match (
            entry.state,
            state.attached,
            state.joined,
            state.returned,
            state.resources.as_ref(),
        ) {
            (State::Held, true, None, _, _) if state.handle.is_some() => WorkerState::Running,
            (State::ReturnedRecoveryRequired, true, Some(true), Some(true), Some(_)) => {
                WorkerState::JoinedPublished
            }
            (State::ReturnedRecoveryRequired, true, Some(_), _, _) => {
                WorkerState::JoinedRecoveryRequired
            }
            _ => WorkerState::Unknown,
        };
        WorkerView {
            original: self.original,
            state: value,
        }
    }
    fn observe(&self, join: bool) -> Result<WorkerView> {
        // Task -> ledger is the only nested lock order. Never wait on a worker
        // or task mutex while holding the activity mutex.
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.activity.upgrade().ok_or(UNAVAILABLE)?;
        self.finish_native_join(&mut state, &owner)?;
        if join
            && state.joined.is_none()
            && state.handle.as_ref().is_some_and(JoinHandle::is_finished)
        {
            {
                let mut inner = owner.lock()?;
                self.exact(&inner)?;
                next(&mut inner)?;
            }
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            // Actual thread teardown may still run after is_finished. Never
            // retain a task mutex across OS join or TLS destructors.
            drop(state);
            let joined = handle.join().is_ok();
            self.native_join
                .compare_exchange(
                    0,
                    if joined { 1 } else { 2 },
                    Ordering::Release,
                    Ordering::Relaxed,
                )
                .map_err(|_| UNAVAILABLE)?;
            #[cfg(test)]
            tests::after_native_join();
            state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            self.finish_native_join(&mut state, &owner)?;
        }
        let inner = owner.lock()?;
        self.exact(&inner)?;
        let entry = inner
            .entries
            .get(&(Family::Startup, self.original))
            .ok_or(UNAVAILABLE)?;
        match (
            &state.resources,
            inner.resources.get(&(Family::Startup, self.original)),
        ) {
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => {}
            (None, None) => {}
            _ => return Err(UNAVAILABLE.into()),
        }
        Ok(self.view(&state, entry))
    }
    fn finish_native_join(&self, state: &mut TaskState, owner: &NativeActivity) -> Result<()> {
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
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        next(&mut inner)?;
        state.joining = false;
        state.joined = Some(joined);
        Ok(())
    }
}
impl Link {
    pub(crate) fn publish_original(
        &self,
        control: &StartupControl,
        service: &Arc<CoordinatorService>,
        session: &Arc<CoreSession>,
        blobs: &Arc<BlobStore>,
        locks: &ApplicationLockLease,
    ) -> Result<()> {
        let task = self.task.upgrade().ok_or(UNAVAILABLE)?;
        if !task.control.same_original(control) {
            return Err(UNAVAILABLE.into());
        }
        let mut state = task.state.lock().map_err(|_| UNAVAILABLE)?;
        if !state.attached || state.returned.is_some() || state.resources.is_some() {
            return Err(UNAVAILABLE.into());
        }
        let resources = Resources::startup_original(service, session, blobs, locks)?;
        let owner = task.activity.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        task.exact(&inner)?;
        if inner.capture.is_some()
            || !inner
                .entries
                .get(&(Family::Startup, task.original))
                .is_some_and(|e| e.state == State::Held)
            || inner
                .resources
                .contains_key(&(Family::Startup, task.original))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .resources
            .insert((Family::Startup, task.original), Arc::clone(&resources));
        state.resources = Some(resources);
        Ok(())
    }
}
#[allow(dead_code)] // No positive global collector until all producer owners join.
impl Collection {
    pub(crate) fn observe_startup_workers(&self) -> Result<StartupObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::Startup)
                .map(|e| e.original)
                .collect::<Vec<_>>();
            if entries.len() != inner.startup_workers.len()
                || entries
                    .iter()
                    .any(|id| !inner.startup_workers.contains_key(id))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.startup_workers.values().cloned().collect::<Vec<_>>()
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
        Ok(StartupObservation { activity, members })
    }
    /// Describes only this original, still-closed producer collection. This
    /// cannot substitute for current Core/store or other producer settlement.
    pub(crate) fn startup_workers_joined(&self, observed: &StartupObservation) -> Result<bool> {
        self.revalidate_startup_workers(observed)?;
        Ok(observed.all_joined_and_published())
    }
    pub(crate) fn revalidate_startup_workers(&self, observed: &StartupObservation) -> Result<()> {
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
impl StartupObservation {
    pub(crate) fn workers(&self) -> impl Iterator<Item = &WorkerView> {
        self.members.iter().map(|m| &m.view)
    }
    /// Fixed producer observation only. Failed/unpublished/lost owners do not
    /// count as joined publication. Background owners remain separately held.
    fn all_joined_and_published(&self) -> bool {
        self.members
            .iter()
            .all(|m| m.view.state == WorkerState::JoinedPublished)
    }
}

#[cfg(test)]
#[path = "native_activity_startup_worker_tests.rs"]
mod tests;

#[path = "native_activity_startup_metadata.rs"]
mod metadata;
