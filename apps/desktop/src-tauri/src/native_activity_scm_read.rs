//! Original fixed Git read threads, not mutation or descendant-settlement owners.
//! The actual handle precedes release. The worker checks current access and
//! publishes one reply under Store/runtime guards, then releases all before wake.
//! Poll does no Store work; payloads may be shed after consumption and real join.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::source_control::{
    ProcessFreeScmRead, ScmDiff, ScmDiffRead, ScmDiffRequest, ScmHistory, ScmHistoryRead,
    ScmHistoryRequest, ScmRepositoryRead, ScmRepositoryRequest, ScmRepositoryValue, ScmScope,
    ScmStatus, ScmStatusRead, ScmWorkingCopies, ScmWorkingCopiesRead, ScmWorkingCopiesRequest,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Weak,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
const ACTIVE: usize = 8;
const ORDINARY: usize = ACTIVE - 1;
#[path = "native_activity_scm_read_retirement.rs"]
mod retirement;
pub(super) fn admission_available(inner: &Inner) -> bool {
    retirement::admission_available(inner)
}
const RECOVERY: &str = "Original Git read is unavailable; its native work remains unresolved";
#[derive(Clone, serde::Serialize)]
pub(crate) enum Request {
    Status(ScmScope),
    Diff(ScmDiffRequest),
    WorkingCopies(ScmWorkingCopiesRequest),
    History(ScmHistoryRequest),
    Repository(ScmRepositoryRequest),
}
impl Request {
    pub(crate) fn project(&self) -> Uuid {
        match self {
            Self::Status(r) => r.expected_project_id,
            Self::Diff(r) => r.scope.expected_project_id,
            Self::WorkingCopies(r) => r.scope.expected_project_id,
            Self::History(r) => r.scope.expected_project_id,
            Self::Repository(r) => r.scope().expected_project_id,
        }
    }
}
enum Content {
    Status(Box<ScmStatusRead>),
    Diff(Box<ScmDiffRead>),
    WorkingCopies(Box<ScmWorkingCopiesRead>),
    History(Box<ScmHistoryRead>),
    Repository(Box<ScmRepositoryRead>),
}
enum Delivered {
    Status(Box<ScmStatus>),
    Diff(Box<ScmDiff>),
    WorkingCopies(Box<ScmWorkingCopies>),
    History(Box<ScmHistory>),
    Repository(Box<ScmRepositoryValue>),
}
// Constructed only at successful exact runtime/Store-guarded publication
// consuming the original fixed process-free read proof.
// Moving this marker through the actual successful Reply consumption is not
// mutable caller status and supplies no permission for a later IPC.
struct Published {
    original: Uuid,
    generation: u64,
}
struct Slot {
    attempted: bool,
    handle: Option<JoinHandle<()>>,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    reply: Option<Result<Delivered>>,
    taken: bool,
    published: Option<Published>,
    consumed: Option<Published>,
    waiter: Option<Waker>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    resources: Mutex<Option<Arc<Resources>>>,
    resource_original: Weak<Resources>,
    resources_shed: AtomicBool,
    retired: AtomicBool,
    runtime: Weak<Mutex<DesktopRuntime>>,
    request: Request,
    cancelled: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_join: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_commit: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    publication_finished: AtomicBool,
}
struct Reply(Arc<Task>);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadView {
    pub original: Uuid,
    pub attempted: bool,
    pub released: bool,
    pub returned: bool,
    pub joined: Option<bool>,
    pub content_retained: bool,
    pub resources_shed: bool,
    pub state: State,
}
pub(crate) struct ReadObservation {
    activity: Observation,
    members: Vec<(Arc<Task>, ReadView)>,
    // Aggregate historical observation only, never contiguous-range authority.
    retired: (u64, u64),
}

pub(crate) async fn status(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmScope,
) -> Result<ScmStatus> {
    let task = original.retain_scm_read(runtime, Request::Status(request))?;
    match task.spawn()?.await? {
        Delivered::Status(v) => Ok(*v),
        _ => Err(RECOVERY.into()),
    }
}
pub(crate) async fn diff(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmDiffRequest,
) -> Result<ScmDiff> {
    let task = original.retain_scm_read(runtime, Request::Diff(request))?;
    match task.spawn()?.await? {
        Delivered::Diff(v) => Ok(*v),
        _ => Err(RECOVERY.into()),
    }
}
pub(crate) async fn working_copies(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmWorkingCopiesRequest,
) -> Result<ScmWorkingCopies> {
    let task = original.retain_scm_read(runtime, Request::WorkingCopies(request))?;
    match task.spawn()?.await? {
        Delivered::WorkingCopies(value) => Ok(*value),
        _ => Err(RECOVERY.into()),
    }
}
pub(crate) async fn history(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmHistoryRequest,
) -> Result<ScmHistory> {
    let task = original.retain_scm_read(runtime, Request::History(request))?;
    match task.spawn()?.await? {
        Delivered::History(value) => Ok(*value),
        _ => Err(RECOVERY.into()),
    }
}
pub(crate) async fn repository(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmRepositoryRequest,
) -> Result<ScmRepositoryValue> {
    let task = original.retain_scm_read(runtime, Request::Repository(request))?;
    match task.spawn()?.await? {
        Delivered::Repository(value) => Ok(*value),
        _ => Err(RECOVERY.into()),
    }
}
impl Task {
    pub(super) fn retain(
        ticket: &Ticket,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: Request,
    ) -> Result<Arc<Self>> {
        if ticket.family != Family::ScmRead {
            return Err(UNAVAILABLE.into());
        }
        let owner = &ticket.owner;
        let task = Arc::new(Self {
            owner: Arc::downgrade(owner),
            original: ticket.original,
            generation: ticket.generation,
            resources: Mutex::new(Some(Arc::clone(resources))),
            resource_original: Arc::downgrade(resources),
            resources_shed: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            runtime: Arc::downgrade(runtime),
            request,
            cancelled: AtomicBool::new(false),
            #[cfg(test)]
            before_join: Mutex::new(None),
            #[cfg(test)]
            before_publish: Mutex::new(None),
            #[cfg(test)]
            before_commit: Mutex::new(None),
            #[cfg(test)]
            publication_finished: AtomicBool::new(false),
            slot: Mutex::new(Slot {
                attempted: false,
                handle: None,
                released: false,
                returned: false,
                joining: false,
                joined: None,
                reply: None,
                taken: false,
                published: None,
                consumed: None,
                waiter: None,
            }),
        });
        task.current_arcs()?;
        let mut inner = owner.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.scm_reads.contains_key(&ticket.original)
            || !inner
                .resources
                .get(&(Family::ScmRead, ticket.original))
                .is_some_and(|r| Arc::ptr_eq(r, resources))
            || inner
                .entries
                .keys()
                .filter(|(family, _)| *family == Family::ScmRead)
                .count()
                > ACTIVE
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        inner.scm_reads.insert(ticket.original, Arc::clone(&task));
        Ok(task)
    }
    fn exact(&self, inner: &Inner) -> Result<()> {
        if !inner
            .scm_reads
            .get(&self.original)
            .is_some_and(|t| std::ptr::eq(t.as_ref(), self))
            || !inner
                .entries
                .get(&(Family::ScmRead, self.original))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
            || if self.resources_shed.load(Ordering::Acquire) {
                inner
                    .resources
                    .contains_key(&(Family::ScmRead, self.original))
            } else {
                !inner
                    .resources
                    .get(&(Family::ScmRead, self.original))
                    .is_some_and(|held| {
                        self.resource_original
                            .upgrade()
                            .is_some_and(|original| Arc::ptr_eq(held, &original))
                    })
            }
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn resources(&self) -> Result<Arc<Resources>> {
        self.resources
            .lock()
            .map_err(|_| UNAVAILABLE)?
            .as_ref()
            .cloned()
            .ok_or_else(|| RECOVERY.into())
    }
    fn current_arcs(&self) -> Result<()> {
        let resources = self.resources()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self) -> Result<()> {
        let resources = self.resources()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&current, &resources)
    }
    fn matches_runtime(&self, current: &DesktopRuntime, resources: &Resources) -> Result<()> {
        if !Arc::ptr_eq(resources.service(), &current.service)
            || !Arc::ptr_eq(resources.session(), &current.execution_session)
            || !Arc::ptr_eq(resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            resources.application_lock(),
            &current._application_lock,
        )
    }
    fn spawn(self: &Arc<Self>) -> Result<Reply> {
        self.spawn_with(|run| {
            std::thread::Builder::new()
                .name("scm-read-original".into())
                .spawn(run)
        })
    }
    fn spawn_with(
        self: &Arc<Self>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        self.current_arcs()?;
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if inner.capture.is_some() || slot.attempted || self.cancelled.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        slot.attempted = true;
        next(&mut inner)?;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        let handle = spawn(Box::new(move || {
            let result = if wait.recv().is_ok() {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    task.join_predecessors()?;
                    task.read()
                }))
                .unwrap_or_else(|_| Err(RECOVERY.into()))
            } else {
                Err(RECOVERY.into())
            };
            #[cfg(test)]
            {
                let before = task.before_publish.lock().unwrap().take();
                if let Some(before) = before {
                    before();
                }
            }
            // Final SQL/dispatch work stays on this retained original worker.
            let published = match result {
                Ok(content) => task.publish(content),
                Err(error) => Err(error),
            };
            let waiter = match published {
                Ok(waiter) => waiter,
                Err(error) => task.fail_reply(error),
            };
            // In particular never invoke/drop arbitrary executor hooks while
            // holding runtime, Store dispatch, activity or reply-slot guards.
            if let Some(waiter) = waiter {
                waiter.wake();
            }
            #[cfg(test)]
            task.publication_finished.store(true, Ordering::Release);
        }))
        .map_err(|_| RECOVERY)?;
        slot.handle = Some(handle); // Before every fallible post-spawn handoff.
        slot.released = true;
        release.send(()).map_err(|_| RECOVERY)?; // Same closed-admission gate.
        Ok(Reply(Arc::clone(self)))
    }
    fn read(&self) -> Result<Content> {
        self.current()?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(RECOVERY.into());
        }
        let resources = self.resources()?;
        let service = resources.service();
        let session = resources.session();
        match &self.request {
            Request::Repository(r) => service
                .observe_source_control_repository(session, r)
                .map(|value| Content::Repository(Box::new(value))),
            Request::Status(r) => service
                .observe_source_control_status(session, r)
                .map(|v| Content::Status(Box::new(v))),
            Request::Diff(r) => service
                .observe_source_control_diff(session, r)
                .map(|v| Content::Diff(Box::new(v))),
            Request::History(request) => service
                .observe_source_control_history(session, request)
                .map(|value| Content::History(Box::new(value))),
            Request::WorkingCopies(request) => service
                .observe_source_control_working_copies(session, request)
                .map(|value| Content::WorkingCopies(Box::new(value))),
        }
        .map_err(|e| e.to_string())
    }
    fn commit_reply(
        &self,
        result: Result<Delivered>,
        no_launch: Option<ProcessFreeScmRead>,
    ) -> Result<Option<Waker>> {
        if result.is_ok() && no_launch.is_none() {
            return Err(RECOVERY.into());
        }
        // Called under Store/runtime guards. Other native families hold the
        // activity lock before acquiring Store; neither acquisition may wait.
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&inner)?;
        if slot.returned {
            return Err(RECOVERY.into());
        }
        next(&mut inner)?;
        inner
            .entries
            .get_mut(&(Family::ScmRead, self.original))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        slot.returned = true;
        // The successful slot publication is the read's linearization, under
        // actual runtime and Store guards. It is for this IPC only, not a cache.
        if !slot.taken && !self.cancelled.load(Ordering::Acquire) {
            if let (true, Some(_original_interval)) = (result.is_ok(), no_launch) {
                slot.published = Some(Published {
                    original: self.original,
                    generation: self.generation,
                });
            }
            slot.reply = Some(result);
        }
        Ok(slot.waiter.take())
    }
    // No Store/runtime guard is held here. Even lost/poisoned custody must
    // finish the IPC negatively; it never turns uncertainty into content.
    fn fail_reply(&self, error: String) -> Option<Waker> {
        if let Ok(waiter) = self.commit_reply(Err(error.clone()), None) {
            return waiter;
        }
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if !slot.returned {
            slot.returned = true;
            if !slot.taken && !self.cancelled.load(Ordering::Acquire) {
                slot.reply = Some(Err(error));
            }
        }
        // The activity entry stays Held/Lost when it cannot be updated. Task
        // observation still sees this changed slot; no completion is minted.
        slot.waiter.take()
    }
    fn publish_value(
        &self,
        value: Delivered,
        original_read: ProcessFreeScmRead,
    ) -> Result<Option<Waker>> {
        #[cfg(test)]
        {
            let before = self.before_commit.lock().unwrap().take();
            if let Some(before) = before {
                before();
            }
        }
        self.commit_reply(Ok(value), Some(original_read))
    }
    fn publish(&self, content: Content) -> Result<Option<Waker>> {
        let resources = self.resources()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&current, &resources)?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(RECOVERY.into());
        }
        let service = resources.service();
        let session = resources.session();
        match content {
            Content::Repository(value) => {
                value.publish_process_free(service, session, |value, proof| {
                    self.publish_value(Delivered::Repository(Box::new(value)), proof)
                })
            }
            Content::Status(value) => {
                value.publish_process_free(service, session, |value, proof| {
                    self.publish_value(Delivered::Status(Box::new(value)), proof)
                })
            }
            Content::Diff(value) => value.publish_process_free(service, session, |value, proof| {
                self.publish_value(Delivered::Diff(Box::new(value)), proof)
            }),
            Content::History(value) => {
                value.publish_process_free(service, session, |value, proof| {
                    self.publish_value(Delivered::History(Box::new(value)), proof)
                })
            }
            Content::WorkingCopies(value) => {
                value.publish_process_free(service, session, |value, proof| {
                    self.publish_value(Delivered::WorkingCopies(Box::new(value)), proof)
                })
            }
        }
        .map_err(|error| error.to_string())?
        // The current-runtime guard and native Store guard are gone on return;
        // the caller may then wake. No native guard waits for the executor.
    }
    /// Only read-stack resources are shed. Entry, exact typed request and
    /// original generation remain; descendants/global readiness stay unknown.
    /// Returned Arcs MUST be dropped after both slot and activity guards.
    fn shed_locked(
        &self,
        slot: &mut Slot,
        inner: &mut Inner,
    ) -> Result<Option<(Arc<Resources>, Arc<Resources>)>> {
        self.exact(inner)?;
        if self.resources_shed.load(Ordering::Acquire) {
            return Ok(None);
        }
        let eligible = slot.attempted
            && slot.released
            && slot.returned
            && !slot.joining
            && slot.joined == Some(true)
            && slot.handle.is_none()
            && slot.reply.is_none()
            && slot.waiter.is_none()
            && slot.taken
            && slot.published.is_none()
            && slot.consumed.as_ref().is_some_and(|proof| {
                proof.original == self.original && proof.generation == self.generation
            })
            && !self.cancelled.load(Ordering::Acquire);
        if !eligible {
            return Ok(None);
        }
        let key = (Family::ScmRead, self.original);
        if inner
            .entries
            .get(&key)
            .is_none_or(|entry| entry.state != State::ReturnedRecoveryRequired)
        {
            return Err(UNAVAILABLE.into());
        }
        let mut resources = self.resources.try_lock().map_err(|_| UNAVAILABLE)?;
        let held = resources.as_ref().ok_or(UNAVAILABLE)?;
        if !inner
            .resources
            .get(&key)
            .is_some_and(|registered| Arc::ptr_eq(held, registered))
        {
            return Err(UNAVAILABLE.into());
        }
        next(inner)?;
        // All fallible checks precede these exact two owned removals. The same
        // slot/activity guards exclude a second retirement or replacement.
        let held = resources.take().ok_or(UNAVAILABLE)?;
        let Some(registered) = inner.resources.remove(&key) else {
            // Preserve the actual owner even if an internal invariant fails.
            *resources = Some(held);
            return Err(UNAVAILABLE.into());
        };
        self.resources_shed.store(true, Ordering::Release);
        Ok(Some((held, registered)))
    }
    fn observe(&self, join: bool) -> Result<ReadView> {
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut inner = owner.lock()?;
        self.exact(&inner)?;
        if slot.joining {
            return Err(UNAVAILABLE.into());
        }
        if join && slot.handle.as_ref().is_some_and(JoinHandle::is_finished) {
            let handle = slot.handle.take().ok_or(UNAVAILABLE)?;
            slot.joining = true;
            next(&mut inner)?;
            drop(inner);
            drop(slot);
            #[cfg(test)]
            {
                let observe = self.before_join.lock().unwrap().take();
                if let Some(observe) = observe {
                    observe();
                }
            }
            let joined = handle.join().is_ok();
            slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
            inner = owner.lock()?;
            self.exact(&inner)?;
            if !slot.joining || slot.handle.is_some() || slot.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            slot.joining = false;
            slot.joined = Some(joined);
            next(&mut inner)?;
        }
        let state = inner
            .entries
            .get(&(Family::ScmRead, self.original))
            .ok_or(UNAVAILABLE)?
            .state;
        let retired = if join {
            self.shed_locked(&mut slot, &mut inner)?
        } else {
            None
        };
        let view = ReadView {
            original: self.original,
            attempted: slot.attempted,
            released: slot.released,
            returned: slot.returned,
            joined: slot.joined,
            content_retained: slot.reply.is_some(),
            resources_shed: self.resources_shed.load(Ordering::Acquire),
            state,
        };
        drop(inner);
        drop(slot);
        drop(retired);
        Ok(view)
    }
}
impl Future for Reply {
    type Output = Result<Delivered>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let next_waker = cx.waker().clone();
        let (reply, prior) = {
            let mut slot = match self.0.slot.lock() {
                Ok(s) => s,
                Err(_) => return Poll::Ready(Err(RECOVERY.into())),
            };
            if slot.taken {
                return Poll::Ready(Err(RECOVERY.into()));
            }
            if slot.returned {
                slot.taken = true;
                let result = slot.reply.take().unwrap_or_else(|| Err(RECOVERY.into()));
                if result.is_ok() {
                    slot.consumed = slot.published.take();
                }
                (Some(result), slot.waiter.take())
            } else {
                (None, slot.waiter.replace(next_waker))
            }
        };
        drop(prior);
        match reply {
            Some(result) => Poll::Ready(result),
            None => Poll::Pending,
        }
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        let (waiter, content) = {
            let mut slot = self.0.slot.lock().unwrap_or_else(|p| p.into_inner());
            // Normal Drop after actual successful consumption is not abandonment.
            // A lost/error reply remains negative and cannot earn shedding.
            if slot.consumed.is_none() {
                self.0.cancelled.store(true, Ordering::Release);
            }
            (slot.waiter.take(), slot.reply.take())
        };
        drop(waiter);
        drop(content);
    }
}
#[allow(dead_code)] // Thread census only; descendant/workbench coverage stays open.
impl Collection {
    pub(crate) fn observe_scm_reads(&self) -> Result<ReadObservation> {
        let tasks = {
            let inner = self.owner.lock()?;
            if inner.capture != Some(self.id) {
                return Err(UNAVAILABLE.into());
            }
            let entries = inner
                .entries
                .values()
                .filter(|e| e.family == Family::ScmRead)
                .collect::<Vec<_>>();
            if entries.len() != inner.scm_reads.len()
                || entries
                    .iter()
                    .any(|e| !inner.scm_reads.contains_key(&e.original))
            {
                return Err(UNAVAILABLE.into());
            }
            inner.scm_reads.values().cloned().collect::<Vec<_>>()
        };
        for task in &tasks {
            if !task.retired.load(Ordering::Acquire) {
                task.observe(true)?;
                task.retire_success()?;
            }
        }
        let activity = self.observe()?;
        let (tasks, retired) = {
            let inner = self.owner.lock()?;
            (
                inner.scm_reads.values().cloned().collect::<Vec<_>>(),
                (
                    inner.scm_reads_retired,
                    inner.scm_reads_latest_retired_generation,
                ),
            )
        };
        let mut members = Vec::new();
        for task in tasks {
            let view = task.observe(false)?;
            members.push((task, view));
        }
        self.revalidate(&activity)?;
        Ok(ReadObservation {
            activity,
            members,
            retired,
        })
    }
    pub(crate) fn revalidate_scm_reads(&self, view: &ReadObservation) -> Result<()> {
        self.revalidate(&view.activity)?;
        {
            let inner = self.owner.lock()?;
            if view.retired
                != (
                    inner.scm_reads_retired,
                    inner.scm_reads_latest_retired_generation,
                )
            {
                return Err(UNAVAILABLE.into());
            }
        }
        for (task, observed) in &view.members {
            if &task.observe(false)? != observed {
                return Err(UNAVAILABLE.into());
            }
        }
        self.revalidate(&view.activity)
    }
}
#[cfg(test)]
#[path = "native_activity_scm_read_tests.rs"]
mod tests;
