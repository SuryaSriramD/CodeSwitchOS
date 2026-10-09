//! Actual saved-review read worker custody. Receipt observation, callback return
//! and process settlement are separate. Completed synchronous workers may shed
//! heavy resources only after exact original receipt revalidation and joins.
use super::{
    resources::{Resources, Scope},
    *,
};
use crate::{
    integration_candidates::tracked_reads::{Completion, Request},
    DesktopRuntime,
};
use codeswitch_workspace::{NativeReviewTimers, VolumeCancellation};
use std::{
    future::Future,
    pin::Pin,
    sync::{mpsc, OnceLock, Weak},
    task::{Context, Poll, Waker},
    thread::JoinHandle,
    time::Instant,
};

const ACTIVE_LIMIT: usize = 8;
struct TaskState {
    resources: Option<Arc<Resources>>,
    handle: Option<JoinHandle<()>>,
    attempted: bool,
    attached: bool,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    completion: Option<Completion>,
    shed: bool,
    timers_joined: bool,
    error: Option<String>,
    waiter: Option<Waker>,
}
struct Access {
    service: Weak<codeswitch_orchestrator::service::CoordinatorService>,
    session: Weak<codeswitch_orchestrator::execution::CoreSession>,
    blobs: Weak<codeswitch_storage::BlobStore>,
    lease: crate::application_lock::ApplicationLockLease,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    runtime: Mutex<Option<Weak<Mutex<DesktopRuntime>>>>,
    access: OnceLock<Access>,
    broker: OnceLock<Weak<crate::integration_candidates::CandidateBroker>>,
    deliveries: Mutex<Vec<Arc<delivery::Delivery>>>,
    #[cfg(test)]
    next_delivery_hooks: Mutex<delivery::Hooks>,
    #[cfg(test)]
    delivery_started: std::sync::atomic::AtomicUsize,
    #[cfg(test)]
    delivery_finished: std::sync::atomic::AtomicUsize,
    original: Uuid,
    generation: u64,
    request: Request,
    pub(crate) stop: VolumeCancellation,
    pub(crate) requested: Arc<std::sync::atomic::AtomicBool>,
    timers: Arc<NativeReviewTimers>,
    deadline: Instant,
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
    pub deliveries: Vec<delivery::View>,
}
pub(crate) struct CandidateReadObservation {
    activity: Observation,
    members: Vec<(Arc<Task>, TaskView)>,
}

/// Fix exact request and negative control before runtime/resource extraction.
pub(crate) fn admit(activity: &Arc<NativeActivity>, request: Request) -> Result<Admission> {
    request.validate()?;
    // Receipt checks and joins belong to retained workers, never this adapter.
    let key = (request.family(), request.id());
    let mut inner = activity.lock()?;
    if let Some(task) = inner.candidate_reads.get(&key).cloned() {
        if !task.request.same(&request)? {
            return Err(UNAVAILABLE.into());
        }
        return Ok(Admission::Existing(task));
    }
    if inner.capture.is_some()
        || inner.entries.contains_key(&key)
        || inner.entries.len() >= LIMIT
        || inner
            .candidate_reads
            .values()
            .filter(|task| !task.state.try_lock().is_ok_and(|state| state.shed))
            .count()
            >= ACTIVE_LIMIT
    {
        return Err(UNAVAILABLE.into());
    }
    let request_deadline = request.deadline()?;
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
        access: OnceLock::new(),
        broker: OnceLock::new(),
        deliveries: Mutex::new(Vec::new()),
        #[cfg(test)]
        next_delivery_hooks: Mutex::new(delivery::Hooks::default()),
        #[cfg(test)]
        delivery_started: std::sync::atomic::AtomicUsize::new(0),
        #[cfg(test)]
        delivery_finished: std::sync::atomic::AtomicUsize::new(0),
        original: key.1,
        generation,
        request,
        stop: VolumeCancellation::default(),
        requested: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        timers: NativeReviewTimers::new(),
        deadline: request_deadline,
        state: Mutex::new(TaskState {
            resources: None,
            handle: None,
            attempted: false,
            attached: false,
            released: false,
            returned: false,
            joining: false,
            joined: None,
            completion: None,
            shed: false,
            timers_joined: false,
            error: None,
            waiter: None,
        }),
    });
    inner.candidate_reads.insert(key, Arc::clone(&task));
    Ok(Admission::New(task))
}
impl Task {
    fn key(&self) -> (Family, Uuid) {
        (self.request.family(), self.original)
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if inner
            .candidate_reads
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
            Scope::CandidateRead {
                project: self.request.project(),
                original: self.original,
            },
        )?;
        let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
        if state.resources.is_some() {
            return Err(UNAVAILABLE.into());
        }
        state.resources = Some(Arc::clone(&resources));
        self.access
            .set(Access {
                service: Arc::downgrade(resources.service()),
                session: Arc::downgrade(resources.session()),
                blobs: Arc::downgrade(resources.blobs()),
                lease: resources
                    .application_lock()
                    .try_clone()
                    .map_err(|_| UNAVAILABLE)?,
            })
            .map_err(|_| UNAVAILABLE)?;
        drop(state);
        ticket.begin()?;
        // Task/ledger retain the original; no strong Ticket backlink in worker.
        ticket.returned = true;
        Ok(resources)
    }
    pub(crate) fn deadline(&self) -> Instant {
        self.deadline
    }
    pub(crate) fn reply(self: &Arc<Self>) -> Reply {
        Reply {
            task: Arc::clone(self),
        }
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
    #[cfg(test)]
    fn current_access(
        &self,
    ) -> Result<(
        Arc<codeswitch_orchestrator::service::CoordinatorService>,
        Arc<codeswitch_orchestrator::execution::CoreSession>,
    )> {
        let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        {
            let inner = activity.lock()?;
            self.exact(&inner)?;
        }
        let access = self.access.get().ok_or(UNAVAILABLE)?;
        let runtime = self
            .runtime
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        let service = access.service.upgrade().ok_or(UNAVAILABLE)?;
        let session = access.session.upgrade().ok_or(UNAVAILABLE)?;
        let blobs = access.blobs.upgrade().ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(&service, &current.service)
            || !Arc::ptr_eq(&session, &current.execution_session)
            || !Arc::ptr_eq(&blobs, &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(&access.lease, &current._application_lock)?;
        Ok((service, session))
    }
    /// Read delivery is not authorized by a shed/status marker. Upgrade only
    /// original native allocations and use current project access for the clone.
    #[cfg(test)]
    pub(crate) fn deliver<T>(
        &self,
        project_content: impl FnOnce(
            &codeswitch_orchestrator::integration_candidate::ApplicationReviewReceipt,
        ) -> Result<T>,
    ) -> Result<T> {
        let (service, session) = self.current_access()?;
        // current_access drops runtime and lease observation locks before Store.
        let result = service
            .integration_candidates()
            .read_application_review_content(&session, self.request.review_request(), |receipt| {
                project_content(receipt).map_err(codeswitch_orchestrator::Error::InvalidState)
            })
            .map_err(|e| e.to_string())?;
        let (after_service, after_session) = self.current_access()?;
        if !Arc::ptr_eq(&service, &after_service) || !Arc::ptr_eq(&session, &after_session) {
            return Err(UNAVAILABLE.into());
        }
        Ok(result)
    }
    pub(crate) fn bind_broker(
        &self,
        broker: &Arc<crate::integration_candidates::CandidateBroker>,
    ) -> Result<()> {
        self.broker
            .set(Arc::downgrade(broker))
            .map_err(|_| UNAVAILABLE.into())
    }
    fn matches_broker(
        &self,
        broker: &Arc<crate::integration_candidates::CandidateBroker>,
    ) -> Result<()> {
        if !self
            .broker
            .get()
            .and_then(Weak::upgrade)
            .is_some_and(|original| Arc::ptr_eq(&original, broker))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    pub(crate) async fn content(
        self: &Arc<Self>,
        broker: &Arc<crate::integration_candidates::CandidateBroker>,
    ) -> Result<Option<crate::integration_candidates::ReviewReadView>> {
        delivery::start(self, broker)?.await
    }
    fn publish_content<T>(
        &self,
        broker: &Arc<crate::integration_candidates::CandidateBroker>,
        publish: impl FnOnce(Option<crate::integration_candidates::ReviewReadView>) -> Result<T>,
    ) -> Result<T> {
        self.matches_broker(broker)?;
        // Keep the exact runtime allocations fixed until one-use publication.
        // All activity acquisition under this runtime/Store interval is try_lock.
        let access = self.access.get().ok_or(UNAVAILABLE)?;
        let runtime = self
            .runtime
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .and_then(Weak::upgrade)
            .ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        let service = access.service.upgrade().ok_or(UNAVAILABLE)?;
        let session = access.session.upgrade().ok_or(UNAVAILABLE)?;
        let blobs = access.blobs.upgrade().ok_or(UNAVAILABLE)?;
        if !Arc::ptr_eq(&service, &current.service)
            || !Arc::ptr_eq(&session, &current.execution_session)
            || !Arc::ptr_eq(&blobs, &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(&access.lease, &current._application_lock)?;
        service
            .integration_candidates()
            .publish_application_review_content(
                &session,
                self.request.review_request(),
                |receipt| {
                    crate::integration_candidates::tracked_reads::project_cached(
                        broker,
                        &self.request,
                        receipt,
                    )
                    .map_err(codeswitch_orchestrator::Error::InvalidState)
                },
                publish,
            )
            .map_err(|e| e.to_string())?
    }
    /// Fixed adapters pass their original synchronous callback. No callback is
    /// released until this exact handle is retained under the admission gate.
    pub(crate) fn spawn(
        self: &Arc<Self>,
        work: impl FnOnce() -> (Result<()>, Option<Completion>) + Send + 'static,
    ) -> Result<()> {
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
            .name("review-read-original".into())
            .spawn(move || {
                let (result, completion) = if wait.recv().is_ok() {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        let current = original
                            .upgrade()
                            .ok_or_else(|| UNAVAILABLE.to_string())
                            .and_then(|task| task.validate_current());
                        if let Err(error) = current {
                            return (Err(error), None);
                        }
                        let _timers = match timers.enter() {
                            Ok(scope) => scope,
                            Err(error) => return (Err(error.to_string()), None),
                        };
                        work()
                    }))
                    .unwrap_or_else(|_| (Err(UNAVAILABLE.into()), None))
                } else {
                    (Err(UNAVAILABLE.into()), None)
                };
                if let Some(task) = original.upgrade() {
                    let mut result = result;
                    if let Some(owner) = task.owner.upgrade() {
                        match owner.lock() {
                            Ok(mut inner) if task.exact(&inner).is_ok() => {
                                if let Some(entry) = inner.entries.get_mut(&task.key()) {
                                    entry.state = State::ReturnedRecoveryRequired;
                                }
                                if next(&mut inner).is_err() {
                                    result = Err(UNAVAILABLE.into());
                                }
                            }
                            _ => result = Err(UNAVAILABLE.into()),
                        }
                    } else {
                        result = Err(UNAVAILABLE.into());
                    }
                    let waiter = {
                        let mut state = task.state.lock().unwrap_or_else(|p| p.into_inner());
                        state.returned = true;
                        state.error = result.err();
                        state.completion = if state.error.is_none() {
                            completion
                        } else {
                            None
                        };
                        state.waiter.take()
                    };
                    // A waking executor must never run under task/ledger locks.
                    if let Some(waiter) = waiter {
                        waiter.wake();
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
        exact?;
        if self.state.is_poisoned() || inner.capture.is_some() || self.stop.is_cancelled() {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.released = true;
        release.send(()).map_err(|_| UNAVAILABLE.to_string())
    }
    pub(crate) fn cancel(&self) {
        self.requested
            .store(true, std::sync::atomic::Ordering::Release);
        self.stop.cancel();
    }
    pub(crate) fn observe(&self, join: bool) -> Result<TaskView> {
        let mut handle = None;
        {
            let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = activity.lock()?;
            self.exact(&inner)?;
            let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            if join && state.handle.as_ref().is_some_and(JoinHandle::is_finished) {
                state.joining = true;
                handle = state.handle.take();
                next(&mut inner)?;
            }
        }
        if let Some(handle) = handle {
            // In particular, thread-local destructors may observe this task.
            let joined = handle.join().is_ok();
            let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
            let mut inner = activity.lock()?;
            self.exact(&inner)?;
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            if !state.joining || state.handle.is_some() || state.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            state.joining = false;
            state.joined = Some(joined);
            next(&mut inner)?;
        }
        if join {
            let ready = {
                let state = self.state.lock().map_err(|_| UNAVAILABLE)?;
                state.joined.is_some() && !state.timers_joined
            };
            if ready
                && self
                    .timers
                    .join_finished()
                    .map_err(|error| error.to_string())?
            {
                let activity = self.owner.upgrade().ok_or(UNAVAILABLE)?;
                let mut inner = activity.lock()?;
                self.exact(&inner)?;
                let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
                if !state.timers_joined {
                    next(&mut inner)?;
                    state.timers_joined = true;
                }
            }
            self.try_shed()?;
        }
        let deliveries = self.delivery_views(false)?;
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
            deliveries,
        })
    }
    fn delivery_views(&self, join: bool) -> Result<Vec<delivery::View>> {
        let entries = self.deliveries.lock().map_err(|_| UNAVAILABLE)?.clone();
        entries.iter().map(|entry| entry.observe(join)).collect()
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
        if !self
            .timers
            .join_finished()
            .map_err(|error| error.to_string())?
        {
            return Ok(());
        }
        self.validate_current()?;
        let resources = self.resources()?;
        // Exact native source receipt read, independent of the same original
        // fixed read callback completion marker. A missing/corrupt receipt leaves all custody held.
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
/// Negative lookup uses only the existing original request, never runtime/Store.
pub(crate) fn cancel(
    activity: &Arc<NativeActivity>,
    request: &crate::integration_candidates::ReviewReadRequest,
) -> Result<bool> {
    let inner = activity.inner.lock().unwrap_or_else(|p| p.into_inner());
    let Some(task) = inner
        .candidate_reads
        .get(&(Family::CandidateRead, request.read_id))
    else {
        return Ok(false);
    };
    if !task.request.matches_original(request) {
        return Err(UNAVAILABLE.into());
    }
    task.cancel();
    Ok(true)
}
pub(crate) struct Reply {
    task: Arc<Task>,
}
impl Future for Reply {
    type Output = Result<()>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        // A custom executor waker may reenter during clone or Drop. Neither
        // operation may run while this original's state mutex is held.
        let next_waiter = cx.waker().clone();
        let (result, previous) = {
            let mut state = match self.task.state.lock() {
                Ok(state) => state,
                Err(_) => return Poll::Ready(Err(UNAVAILABLE.into())),
            };
            if state.returned {
                (Poll::Ready(state.error.clone().map_or(Ok(()), Err)), None)
            } else {
                (Poll::Pending, state.waiter.replace(next_waiter))
            }
        };
        drop(previous);
        result
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        let previous = {
            self.task
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .waiter
                .take()
        };
        drop(previous);
    }
}
#[allow(dead_code)] // Collection is explicitly incomplete; no activation/backup issuer.
impl Collection {
    pub(crate) fn observe_candidate_reads(&self) -> Result<CandidateReadObservation> {
        let tasks: Vec<_> = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id)
                || inner
                    .entries
                    .keys()
                    .filter(|(family, _)| *family == Family::CandidateRead)
                    .count()
                    != inner.candidate_reads.len()
                || inner
                    .entries
                    .keys()
                    .filter(|(family, _)| *family == Family::CandidateRead)
                    .any(|key| !inner.candidate_reads.contains_key(key))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.candidate_reads.values().cloned().collect()
        };
        let members = tasks
            .into_iter()
            .map(|task| {
                task.delivery_views(true)?;
                task.observe(true).map(|view| (task, view))
            })
            .collect::<Result<Vec<_>>>()?;
        let result = CandidateReadObservation {
            activity: self.observe()?,
            members,
        };
        self.revalidate_candidate_reads(&result)?;
        Ok(result)
    }
    pub(crate) fn revalidate_candidate_reads(
        &self,
        observation: &CandidateReadObservation,
    ) -> Result<()> {
        self.revalidate(&observation.activity)?;
        let inner = self.owner.lock()?;
        if inner.candidate_reads.len() != observation.members.len() {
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
impl CandidateReadObservation {
    pub(crate) fn owners(&self) -> impl Iterator<Item = &TaskView> {
        self.members.iter().map(|(_, view)| view)
    }
}

pub(crate) fn original(
    activity: &Arc<NativeActivity>,
    request: &crate::integration_candidates::ReviewReadRequest,
) -> Result<Option<Arc<Task>>> {
    let task = activity
        .lock()?
        .candidate_reads
        .get(&(Family::CandidateRead, request.read_id))
        .cloned();
    if task
        .as_ref()
        .is_some_and(|task| !task.request.matches_original(request))
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(task)
}
#[cfg(test)]
pub(crate) fn refresh(
    activity: &Arc<NativeActivity>,
    request: &crate::integration_candidates::ReviewReadRequest,
) -> Result<Option<TaskView>> {
    let task = activity
        .lock()?
        .candidate_reads
        .get(&(Family::CandidateRead, request.read_id))
        .cloned();
    let Some(task) = task else { return Ok(None) };
    if !task.request.matches_original(request) {
        return Err(UNAVAILABLE.into());
    }
    task.observe(true).map(Some)
}
#[cfg(test)]
#[path = "native_activity_candidate_read_tests.rs"]
mod tests;

#[path = "native_activity_candidate_delivery.rs"]
mod delivery;

#[cfg(test)]
impl Task {
    pub(crate) fn delivery_hooks(
        &self,
        before: Option<Box<dyn FnOnce() + Send>>,
        commit: Option<Box<dyn FnOnce() + Send>>,
    ) {
        *self.next_delivery_hooks.lock().unwrap() = delivery::Hooks { before, commit };
    }
    pub(crate) fn delivery_locks_free(&self) -> bool {
        let Some(owner) = self.owner.upgrade() else {
            return false;
        };
        owner.inner.try_lock().is_ok() && delivery::locks_free(self)
    }
    pub(crate) fn finished_deliveries(&self) -> bool {
        self.delivery_finished
            .load(std::sync::atomic::Ordering::Acquire)
            == self
                .delivery_started
                .load(std::sync::atomic::Ordering::Acquire)
            && delivery::finished(self)
    }
    pub(crate) fn refuse_delivery_schedule(
        self: &Arc<Self>,
        broker: &Arc<crate::integration_candidates::CandidateBroker>,
    ) -> Result<()> {
        delivery::scheduler_refusal(self, broker)
    }
    pub(crate) fn joined_deliveries(&self) -> Result<bool> {
        // Never poll a lock that the real final publication deliberately only
        // try-locks. This signal is after finalization and arbitrary Wake.
        if self
            .delivery_finished
            .load(std::sync::atomic::Ordering::Acquire)
            != self
                .delivery_started
                .load(std::sync::atomic::Ordering::Acquire)
        {
            return Ok(false);
        }
        let entries = self.deliveries.lock().map_err(|_| UNAVAILABLE)?.clone();
        for entry in &entries {
            if entry.observe(true)?.joined != Some(true) {
                return Ok(false);
            }
        }
        Ok(true)
    }
    pub(crate) fn failed_delivery_joined(&self) -> Result<bool> {
        // Called after the actual Wake-panic signal, so this observation cannot
        // race the deliberate publication try_lock. It still joins the real
        // finished handle and never invents a completion flag.
        Ok(self
            .delivery_views(true)?
            .iter()
            .any(|view| view.joined == Some(false)))
    }
    pub(crate) fn with_activity_for_test(&self, run: impl FnOnce()) {
        let owner = self.owner.upgrade().unwrap();
        let _gate = owner.inner.lock().unwrap();
        run();
    }
}
