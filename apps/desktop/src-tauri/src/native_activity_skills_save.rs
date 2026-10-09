//! Actual Skills Save slot, chooser worker and partial output custody. A receipt
//! can be inspected elsewhere, but can never create this original native owner.
use super::{resources::Resources, *};
use crate::skills_hub::{RunningSkillSave, SkillSaveEntry, SkillSaveEntryView, SkillSaveView};
use codeswitch_orchestrator::skills::SkillSaveRequest;
use std::{
    future::Future,
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
pub(super) const LIVE: usize = 8;
const BYTES: usize = 64 * 1024 * 1024;
const RESERVATION: usize = 28 * 1024 * 1024;
type SaveResult = Result<SkillSaveView>;
struct TaskState {
    handle: Option<JoinHandle<()>>,
    attached: bool,
    released: bool,
    joining: bool,
    joined: Option<bool>,
    result: Option<SaveResult>,
    waiter: Option<Waker>,
}
/// Only the original Registry admission calls retain. The task owns actual
/// resources and the original slot; both its registry and ledger backlinks are
/// weak, including those reachable through the running callback/JoinHandle.
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    request: SkillSaveRequest,
    resources: Arc<Resources>,
    charged_bytes: AtomicUsize,
    entry: Arc<Mutex<SkillSaveEntry>>,
    state: Mutex<TaskState>,
}
pub(crate) struct Reply {
    task: Arc<Task>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub original: Uuid,
    pub project: Uuid,
    pub state: State,
    pub slot: SkillSaveEntryView,
    pub attached: bool,
    pub released: bool,
    pub callback_returned: bool,
    pub joined: Option<bool>,
}
struct Member {
    task: Arc<Task>,
    view: TaskView,
}
pub(crate) struct SkillsSaveObservation {
    activity: Observation,
    members: Vec<Member>,
}

/// Admission is before native preparation and before its durable intent. The
/// only caller already reserved the bounded real slot/paired lease. Missing
/// activity or any occupied UUID refuses, including after a lost first ACK.
pub(crate) fn retain(
    activity: &Arc<NativeActivity>,
    entry: &Arc<Mutex<SkillSaveEntry>>,
    request: &SkillSaveRequest,
) -> Result<Arc<Task>> {
    let retained = entry.lock().map_err(|_| UNAVAILABLE)?;
    let mut ticket = activity.admit(Family::SkillsSave, request.save_request_id)?;
    let resources = retained.bind(&mut ticket)?;
    if !retained.matches(&resources, request) {
        return Err(UNAVAILABLE.into());
    }
    ticket.begin()?;
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        original: ticket.original,
        generation: ticket.generation,
        request: request.clone(),
        resources,
        charged_bytes: AtomicUsize::new(RESERVATION),
        entry: Arc::clone(entry),
        state: Mutex::new(TaskState {
            handle: None,
            attached: false,
            released: false,
            joining: false,
            joined: None,
            result: None,
            waiter: None,
        }),
    });
    {
        let mut inner = activity.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.skills_saves.contains_key(&ticket.original)
            || inner
                .skills_saves
                .values()
                .try_fold(RESERVATION, |n, task| {
                    n.checked_add(task.charged_bytes.load(Ordering::Relaxed))
                })
                .is_none_or(|n| n > BYTES)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner
            .skills_saves
            .insert(ticket.original, Arc::clone(&task));
    }
    // The original task records return/loss. Keeping a strong Ticket on its
    // callback stack would create ledger -> handle -> Ticket -> ledger.
    ticket.returned = true;
    Ok(task)
}
impl Task {
    pub(crate) fn record_retained_bytes(&self, bytes: usize) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        // Original preparation was bounded before capture. Charges only shrink;
        // neither a receipt nor a Registry replacement can erase this task.
        if bytes > self.charged_bytes.load(Ordering::Relaxed) {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        self.charged_bytes.store(bytes, Ordering::Relaxed);
        Ok(())
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .entries
            .get(&(Family::SkillsSave, self.original))
            .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::SkillsSave, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
            || !inner
                .skills_saves
                .get(&self.original)
                .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    /// Existing admitted work may finish after a collection closes; it remains
    /// visible and invalidates earlier observations before any durable/file act.
    /// New preparation/chooser scheduling must additionally observe closure.
    pub(crate) fn before_effect(&self, new: bool) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if (new && inner.capture.is_some())
            || inner
                .entries
                .get(&(Family::SkillsSave, self.original))
                .ok_or(UNAVAILABLE)?
                .state
                != State::Held
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        Ok(())
    }
    pub(crate) fn spawn(
        self: &Arc<Self>,
        running: RunningSkillSave,
        choose: impl FnOnce() -> Result<Option<PathBuf>> + Send + 'static,
    ) -> Result<Reply> {
        self.spawn_with(running, choose, |work| {
            std::thread::Builder::new()
                .name("codeswitch-skills-save".into())
                .spawn(work)
        })
    }
    fn spawn_with(
        self: &Arc<Self>,
        mut running: RunningSkillSave,
        choose: impl FnOnce() -> Result<Option<PathBuf>> + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        if !running.matches_task(self, &self.entry) {
            return Err(UNAVAILABLE.into());
        }
        self.before_effect(true)?;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::downgrade(self);
        let handle = spawn(Box::new(move || {
            let result = match wait.recv() {
                Ok(()) => std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    {
                        let owner = task.upgrade().ok_or(UNAVAILABLE)?;
                        owner.validate_started(&running)?;
                    }
                    let destination = choose();
                    running.finish(destination)
                }))
                .unwrap_or_else(|_| Err(UNAVAILABLE.into())),
                Err(_) => Err(UNAVAILABLE.into()),
            };
            if let Some(task) = task.upgrade() {
                let _ = task.complete(result);
            }
            // RunningOriginal retains its permit/resources until after actual
            // callback completion. Its Drop never retries or erases a task.
        }))
        .map_err(|_| UNAVAILABLE)?;
        {
            let mut state = match self.state.lock() {
                Ok(state) => state,
                Err(poisoned) => {
                    let mut state = poisoned.into_inner();
                    state.handle = Some(handle);
                    state.attached = true;
                    return Err(UNAVAILABLE.into());
                }
            };
            // Store before any fallible post-spawn check or handoff. Sender loss
            // keeps the actual handle; the blocked callback cannot open a dialog.
            if state.attached || state.handle.is_some() {
                return Err(UNAVAILABLE.into());
            }
            state.handle = Some(handle);
            state.attached = true;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            next(&mut inner)?;
            if inner.capture.is_some()
                || inner
                    .entries
                    .get(&(Family::SkillsSave, self.original))
                    .ok_or(UNAVAILABLE)?
                    .state
                    != State::Held
            {
                return Err(UNAVAILABLE.into());
            }
            state.released = true;
            release.send(()).map_err(|_| UNAVAILABLE)?;
        }
        Ok(Reply {
            task: Arc::clone(self),
        })
    }
    fn validate_started(&self, running: &RunningSkillSave) -> Result<()> {
        let entry = self.entry.lock().map_err(|_| UNAVAILABLE)?;
        let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = owner.lock()?;
        self.exact(&inner)?;
        if !entry.matches(&self.resources, &self.request)
            || !running.matches_task(self, &self.entry)
            || !state.attached
            || !state.released
            || state.result.is_some()
            || inner
                .entries
                .get(&(Family::SkillsSave, self.original))
                .ok_or(UNAVAILABLE)?
                .state
                != State::Held
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn complete(&self, result: SaveResult) -> Result<()> {
        let wake = {
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = owner.lock()?;
            self.exact(&inner)?;
            if state.result.is_some() {
                return Err(UNAVAILABLE.into());
            }
            next(&mut inner)?;
            state.result = Some(result);
            let entry = inner
                .entries
                .get_mut(&(Family::SkillsSave, self.original))
                .ok_or(UNAVAILABLE)?;
            if entry.state == State::Held {
                entry.state = State::ReturnedRecoveryRequired;
            }
            state.waiter.take()
        };
        if let Some(wake) = wake {
            wake.wake();
        }
        Ok(())
    }
    pub(crate) fn lost(&self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let Ok(mut inner) = owner.lock() else {
            return;
        };
        if self.exact(&inner).is_err() {
            return;
        }
        let Some(entry) = inner.entries.get(&(Family::SkillsSave, self.original)) else {
            return;
        };
        if entry.state != State::Held || next(&mut inner).is_err() {
            return;
        }
        if let Some(entry) = inner.entries.get_mut(&(Family::SkillsSave, self.original)) {
            entry.state = State::LostRecoveryRequired;
        }
    }
    fn observe(&self, join: bool) -> Result<TaskView> {
        // Collection never holds ledger while waiting for slot/task locks.
        // Effect path order is slot -> task -> ledger, all reads use try_lock.
        let mut entry = self.entry.try_lock().map_err(|_| UNAVAILABLE)?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if join && state.handle.as_ref().is_some_and(|h| h.is_finished()) {
            let handle = state.handle.take().ok_or(UNAVAILABLE)?;
            state.joining = true;
            next(&mut inner)?;
            drop(inner);
            drop(state);
            drop(entry);
            let joined = handle.join().is_ok();
            entry = self.entry.try_lock().map_err(|_| UNAVAILABLE)?;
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
        if !entry.matches(&self.resources, &self.request)
            || state.joining
            || (state.attached && state.handle.is_none() && state.joined.is_none())
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(TaskView {
            original: self.original,
            project: self.request.scope.expected_project_id,
            state: inner
                .entries
                .get(&(Family::SkillsSave, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
            slot: entry.view(),
            attached: state.attached,
            released: state.released,
            callback_returned: state.result.is_some(),
            joined: state.joined,
        })
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        // A cancelled IPC future must not leave its executor/application waker
        // reachable from the retained task. Dropping the waker is negative-only
        // and occurs outside the task mutex, including after poison.
        let wake = match self.task.state.lock() {
            Ok(mut state) => state.waiter.take(),
            Err(poisoned) => poisoned.into_inner().waiter.take(),
        };
        drop(wake);
    }
}
impl Future for Reply {
    type Output = SaveResult;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Ok(mut state) = self.task.state.lock() else {
            return Poll::Ready(Err(UNAVAILABLE.into()));
        };
        if let Some(result) = &state.result {
            return Poll::Ready(result.clone());
        }
        state.waiter = Some(cx.waker().clone());
        Poll::Pending
    }
}
#[allow(dead_code)] // No all-producer collection/activation issuer exists.
impl Collection {
    pub(crate) fn observe_skills_saves(&self) -> Result<SkillsSaveObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            let entries: Vec<_> = inner
                .entries
                .values()
                .filter(|e| e.family == Family::SkillsSave)
                .collect();
            if inner.capture != Some(self.id)
                || entries.len() != inner.skills_saves.len()
                || entries
                    .iter()
                    .any(|e| !inner.skills_saves.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.skills_saves.values().cloned().collect::<Vec<_>>()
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
        Ok(SkillsSaveObservation { activity, members })
    }
    pub(crate) fn revalidate_skills_saves(&self, observed: &SkillsSaveObservation) -> Result<()> {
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
impl SkillsSaveObservation {
    pub(crate) fn tasks(&self) -> impl Iterator<Item = &TaskView> {
        self.members.iter().map(|m| &m.view)
    }
}

#[cfg(test)]
impl Task {
    pub(crate) fn test_observe(&self, join: bool) -> Result<TaskView> {
        self.observe(join)
    }
    pub(crate) fn test_handle_retained(&self) -> bool {
        self.state.lock().unwrap().handle.is_some()
    }
    pub(crate) fn test_spawn_with(
        self: &Arc<Self>,
        running: RunningSkillSave,
        choose: impl FnOnce() -> Result<Option<PathBuf>> + Send + 'static,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        self.spawn_with(running, choose, spawn)
    }
    pub(crate) fn test_lose_joined_handle(&self) {
        let handle = self.state.lock().unwrap().handle.take().unwrap();
        handle.join().unwrap();
    }
}
