//! Actual candidate/review worker custody. Receipt observation, callback return
//! and process settlement are separate. Completed synchronous workers may shed
//! heavy resources only after exact original receipt revalidation and joins.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::{
    integration_candidates::custody::{Completion, Request},
    DesktopRuntime,
};
use codeswitch_workspace::{NativeReviewTimers, VolumeCancellation};
use std::{
    future::Future,
    pin::Pin,
    sync::{mpsc, Weak},
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};

const ACTIVE_LIMIT: usize = 8;
struct TaskState {
    resources: Option<Arc<Resources>>,
    handle: Option<JoinHandle<()>>,
    observer: Option<tauri::async_runtime::JoinHandle<()>>,
    observer_done: Option<bool>,
    native_joined: Option<bool>,
    native_timers_joined: bool,
    attempted: bool,
    attached: bool,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    completion: Option<Completion>,
    shed: bool,
    timers_joined: bool,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Mutex<Option<Weak<Mutex<DesktopRuntime>>>>,
    original: Uuid,
    generation: u64,
    request: Request,
    pub(crate) stop: VolumeCancellation,
    timers: Arc<NativeReviewTimers>,
    state: Mutex<TaskState>,
}
pub(crate) enum Admission {
    Existing(Arc<Task>),
    New(Arc<Task>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TaskView {
    pub original: Uuid,
    pub family: Family,
    pub attached: bool,
    pub released: bool,
    pub returned: bool,
    pub joined: Option<bool>,
    pub heavy_resources_shed: bool,
    pub original_timers_joined: bool,
}
pub(crate) struct CandidateObservation {
    activity: Observation,
    members: Vec<(Arc<Task>, TaskView)>,
}

/// Fix exact request and negative control before runtime/resource extraction.
pub(crate) fn admit(activity: &Arc<NativeActivity>, request: Request) -> Result<Admission> {
    request.validate()?;
    // At most eight heavy originals can need observation. Completed compact
    // identities remain occupied and are never removed by this sweep.
    let held: Vec<_> = activity
        .lock()?
        .candidate_tasks
        .values()
        .filter(|task| !task.state.try_lock().is_ok_and(|state| state.shed))
        .cloned()
        .collect();
    for task in held {
        let _ = task.observe(true);
    }
    let key = (request.family(), request.id());
    let mut inner = activity.lock()?;
    if let Some(task) = inner.candidate_tasks.get(&key).cloned() {
        if !task.request.same(&request)? {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Admission::Existing(task));
    }
    if inner.capture.is_some()
        || inner.entries.contains_key(&key)
        || inner.entries.len() >= LIMIT
        || inner
            .candidate_tasks
            .values()
            .filter(|task| !task.state.try_lock().is_ok_and(|state| state.shed))
            .count()
            >= ACTIVE_LIMIT
    {
        return Err(UNAVAILABLE.into());
    }
    let generation = next(&mut inner)?;
    inner.entries.insert(
        key,
        Entry {
            family: key.0,
            original: key.1,
            generation,
            state: State::Held,
            attempted: false,
        },
    );
    let task = Arc::new(Task {
        owner: Arc::downgrade(activity),
        runtime: Mutex::new(None),
        original: key.1,
        generation,
        request,
        stop: VolumeCancellation::default(),
        timers: NativeReviewTimers::new(),
        state: Mutex::new(TaskState {
            resources: None,
            handle: None,
            observer: None,
            observer_done: None,
            native_joined: None,
            native_timers_joined: false,
            attempted: false,
            attached: false,
            released: false,
            returned: false,
            joining: false,
            joined: None,
            completion: None,
            shed: false,
            timers_joined: false,
        }),
    });
    inner.candidate_tasks.insert(key, Arc::clone(&task));
    Ok(Admission::New(task))
}
impl Task {
    fn key(&self) -> (Family, Uuid) {
        (self.request.family(), self.original)
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if inner
            .candidate_tasks
            .get(&self.key())
            .is_none_or(|task| !std::ptr::eq(task.as_ref(), self))
            || inner
                .entries
                .get(&self.key())
                .is_none_or(|entry| entry.generation != self.generation)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(crate) fn bind(
        self: &Arc<Self>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
    ) -> Result<Arc<Resources>> {
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut selected = self.runtime.lock().map_err(|_| UNAVAILABLE)?;
        if selected.is_some() {
            return Err(UNAVAILABLE.into());
        }
        *selected = Some(Arc::downgrade(runtime));
        drop(selected);
        let mut ticket = Ticket {
            owner: activity,
            family: self.request.family(),
            original: self.original,
            generation: self.generation,
            returned: false,
        };
        let resources = ticket.bind_runtime(
            runtime,
            Scope::CandidateTask {
                project: self.request.project(),
                original: self.original,
                family: self.request.family(),
            },
        )?;
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if state.resources.is_some() {
            return Err(UNAVAILABLE.into());
        }
        state.resources = Some(Arc::clone(&resources));
        drop(state);
        ticket.begin()?;
        // Task/ledger retain the original; no strong Ticket backlink in worker.
        ticket.returned = true;
        Ok(resources)
    }
    pub(crate) fn resources(&self) -> Result<Arc<Resources>> {
        self.state
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .resources
            .as_ref()
            .cloned()
            .ok_or_else(|| UNAVAILABLE.into())
    }
    pub(crate) fn validate_live_if_retained(&self) -> Result<()> {
        if self.state.lock().map_err(|_| UNAVAILABLE)?.shed {
            return Ok(());
        }
        self.validate_current()
    }
    pub(crate) fn validate_current(&self) -> Result<()> {
        let resources = self.resources()?;
        let runtime = self
            .runtime
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            resources.application_lock(),
            &current._application_lock,
        )?;
        drop(current);
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.lock()?;
        self.exact(&inner)?;
        if inner
            .resources
            .get(&self.key())
            .is_none_or(|held| !Arc::ptr_eq(held, &resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    /// Fixed adapters pass their original synchronous callback. No callback is
    /// released until this exact handle is retained under the admission gate.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        work: impl FnOnce() -> Result<Option<Completion>> + Send + 'static,
    ) -> Result<()> {
        self.validate_current()?;
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        {
            let mut inner = activity.lock()?;
            self.exact(&inner)?;
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            if inner.capture.is_some() || state.attempted || self.stop.is_cancelled() {
                return Err(UNAVAILABLE.into());
            }
            state.attempted = true;
            next(&mut inner)?;
        }
        let (release, wait) = mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        let timers = Arc::clone(&self.timers);
        let handle = std::thread::Builder::new()
            .name("candidate-original".into())
            .spawn(move || {
                let result = if wait.recv().is_ok() {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let _timers = timers.enter().map_err(|error| error.to_string())?;
                        work()
                    }))
                    .ok()
                    .and_then(std::result::Result::ok)
                    .flatten()
                } else {
                    None
                };
                if let Some(task) = original.upgrade() {
                    if let Some(owner) = task.owner.upgrade() {
                        if let Ok(mut inner) = owner.lock() {
                            if task.exact(&inner).is_ok() {
                                if let Ok(mut state) = task.state.lock() {
                                    state.returned = true;
                                    state.completion = result;
                                    if let Some(entry) = inner.entries.get_mut(&task.key()) {
                                        entry.state = State::ReturnedRecoveryRequired;
                                    }
                                    let _ = next(&mut inner);
                                }
                            }
                        }
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        let mut inner = match activity.lock() {
            Ok(inner) => inner,
            Err(error) => {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                state.handle = Some(handle);
                state.attached = true;
                self.attach_observer(&mut state)?;
                return Err(error);
            }
        };
        let exact = self.exact(&inner);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.handle = Some(handle);
        state.attached = true;
        self.attach_observer(&mut state)?;
        exact?;
        if self.state.is_poisoned() || inner.capture.is_some() || self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.released = true;
        release.send(()).map_err(|_| UNAVAILABLE.to_string())
    }
    pub(crate) fn cancel(&self) {
        self.stop.cancel();
    }
    fn attach_observer(self: &Arc<Self>, state: &mut TaskState) -> Result<()> {
        if state.observer.is_some() || state.observer_done.is_some() {
            return Err(UNAVAILABLE.into());
        }
        let (release, wait) = mpsc::sync_channel(1);
        let original = Arc::downgrade(self);
        let observer = tauri::async_runtime::spawn_blocking(move || {
            if wait.recv().is_ok() {
                if let Some(original) = original.upgrade() {
                    original.join_original();
                }
            }
        });
        // The original native handle and its only observer are both retained
        // before any callback is released. No replacement owner is constructed.
        state.observer = Some(observer);
        release.try_send(()).map_err(|_| UNAVAILABLE.to_string())
    }
    fn join_original(&self) {
        let handle = {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            if state.joining || state.native_joined.is_some() {
                return;
            }
            let Some(handle) = state.handle.take() else {
                return;
            };
            state.joining = true;
            handle
        };
        let outcome = handle.join();
        {
            let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
            state.joining = false;
            state.native_joined = Some(outcome.is_ok());
        }
        // Preserve the actual native result before dropping a possible panic
        // payload. No task/source/activity mutex spans that destructor or join.
        drop(outcome);
        let timers_joined = self.timers.join_after_original().unwrap_or(false);
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .native_timers_joined = timers_joined;
    }
    fn observe_join(&self) -> Result<()> {
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        let observed = match state.observer.as_mut() {
            Some(observer) => {
                let mut cx = Context::from_waker(Waker::noop());
                match Pin::new(observer).poll(&mut cx) {
                    Poll::Pending => None,
                    Poll::Ready(result) => Some(result),
                }
            }
            None => None,
        };
        if let Some(result) = &observed {
            state.observer = None;
            state.observer_done = Some(result.is_ok());
        }
        drop(state);
        drop(observed);
        // Native facts survive contention or a broken ledger. Publication can
        // be attempted later against the same original without another join.
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        if let (None, Some(observer_ok)) = (state.joined, state.observer_done) {
            next(&mut inner)?;
            state.joined = Some(observer_ok && state.native_joined == Some(true));
            state.timers_joined = observer_ok && state.native_timers_joined;
        }
        Ok(())
    }
    pub(crate) fn observe(&self, join: bool) -> Result<TaskView> {
        if join {
            self.observe_join()?;
            self.try_shed()?;
        }
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let inner = activity.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        let state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        Ok(TaskView {
            original: self.original,
            family: self.request.family(),
            attached: state.attached,
            released: state.released,
            returned: state.returned,
            joined: state.joined,
            heavy_resources_shed: state.shed,
            original_timers_joined: state.timers_joined,
        })
    }
    fn try_shed(&self) -> Result<()> {
        let completion = {
            let state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            if state.shed || state.joined != Some(true) || !state.returned || !state.timers_joined {
                return Ok(());
            }
            state.completion.clone()
        };
        let Some(completion) = completion else {
            return Ok(());
        };
        // The closed original timer scope was drained by the retained observer;
        // no timer/native join is permitted on an IPC observation path.
        self.validate_current()?;
        let resources = self.resources()?;
        // Exact native receipt read, independent of the same original worker's
        // completion marker. A missing/corrupt receipt leaves all custody held.
        self.request.verify_completion(&resources, &completion)?;
        self.validate_current()?;
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = activity.lock()?;
        self.exact(&inner)?;
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if state.joined != Some(true)
            || state
                .resources
                .as_ref()
                .is_none_or(|held| !Arc::ptr_eq(held, &resources))
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.resources.remove(&self.key());
        state.resources.take();
        state.completion.take();
        state.shed = true;
        // Entry + exact request survive. No new original or resume is permitted.
        Ok(())
    }
}
pub(crate) fn cancel(activity: &Arc<NativeActivity>, request: &Request) -> Result<bool> {
    request.validate()?;
    let inner = activity
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let Some(task) = inner.candidate_tasks.get(&(request.family(), request.id())) else {
        return Ok(false);
    };
    if !task.request.same(request)? {
        return Err(UNAVAILABLE.into());
    }
    task.cancel();
    Ok(true)
}
#[allow(dead_code)] // Collection is explicitly incomplete; no activation/backup issuer.
impl Collection {
    pub(crate) fn observe_candidate_tasks(&self) -> Result<CandidateObservation> {
        let tasks: Vec<_> = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id)
                || inner
                    .entries
                    .keys()
                    .filter(|(family, _)| {
                        matches!(family, Family::CandidateCreate | Family::CandidateReview)
                    })
                    .count()
                    != inner.candidate_tasks.len()
                || inner
                    .entries
                    .keys()
                    .filter(|(family, _)| {
                        matches!(family, Family::CandidateCreate | Family::CandidateReview)
                    })
                    .any(|key| !inner.candidate_tasks.contains_key(key))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.candidate_tasks.values().cloned().collect()
        };
        let members = tasks
            .into_iter()
            .map(|task| task.observe(true).map(|view| (task, view)))
            .collect::<Result<Vec<_>>>()?;
        let result = CandidateObservation {
            activity: self.observe()?,
            members,
        };
        self.revalidate_candidate_tasks(&result)?;
        Ok(result)
    }
    pub(crate) fn revalidate_candidate_tasks(
        &self,
        observation: &CandidateObservation,
    ) -> Result<()> {
        self.revalidate(&observation.activity)?;
        let inner = self.owner.lock()?;
        if inner.candidate_tasks.len() != observation.members.len() {
            return Err(UNAVAILABLE.into());
        }
        for (task, _) in &observation.members {
            task.exact(&inner)?;
        }
        drop(inner);
        for (task, view) in &observation.members {
            if task.observe(false)? != *view {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&observation.activity)
    }
}
#[allow(dead_code)] // Fixed source observation only until complete collection is composed.
impl CandidateObservation {
    pub(crate) fn owners(&self) -> impl Iterator<Item = &TaskView> {
        self.members.iter().map(|(_, view)| view)
    }
}

pub(crate) fn refresh(
    activity: &Arc<NativeActivity>,
    request: &Request,
) -> Result<Option<TaskView>> {
    request.validate()?;
    let task = activity
        .lock()?
        .candidate_tasks
        .get(&(request.family(), request.id()))
        .cloned();
    let Some(task) = task else {
        return Ok(None);
    };
    if !task.request.same(request)? {
        return Err(UNAVAILABLE.into());
    }
    task.observe(true).map(Some)
}
#[cfg(test)]
#[path = "native_activity_candidate_task_tests.rs"]
mod tests;
