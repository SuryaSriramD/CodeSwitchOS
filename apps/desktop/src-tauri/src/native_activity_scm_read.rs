//! Original status/diff threads, not mutation or descendant-settlement owners.
//! The actual handle precedes release. The worker checks current access and
//! publishes one reply under Store/runtime guards, then releases all before wake.
//! Poll does no Store work; payloads may be shed after consumption and real join.
use super::{resources::Resources, *};
use crate::DesktopRuntime;
use codeswitch_orchestrator::source_control::{
    ScmDiff, ScmDiffRead, ScmDiffRequest, ScmScope, ScmStatus, ScmStatusRead,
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
const RECOVERY: &str = "Original Git read is unavailable; its native work remains unresolved";
#[derive(Clone, serde::Serialize)]
pub(crate) enum Request {
    Status(ScmScope),
    Diff(ScmDiffRequest),
}
impl Request {
    pub(crate) fn project(&self) -> Uuid {
        match self {
            Self::Status(r) => r.expected_project_id,
            Self::Diff(r) => r.scope.expected_project_id,
        }
    }
}
enum Content {
    Status(Box<ScmStatusRead>),
    Diff(Box<ScmDiffRead>),
}
enum Delivered {
    Status(Box<ScmStatus>),
    Diff(Box<ScmDiff>),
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
    waiter: Option<Waker>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    original: Uuid,
    generation: u64,
    resources: Arc<Resources>,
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
    pub state: State,
}
pub(crate) struct ReadObservation {
    activity: Observation,
    members: Vec<(Arc<Task>, ReadView)>,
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
impl Task {
    pub(super) fn retain(
        ticket: &Ticket,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: Request,
    ) -> Result<Arc<Self>> {
        if ticket.family != Family::ScmInspection {
            return Err(UNAVAILABLE.into());
        }
        let owner = &ticket.owner;
        let prior = owner
            .lock()?
            .scm_reads
            .values()
            .cloned()
            .collect::<Vec<_>>();
        for task in prior {
            let _ = task.observe(true);
        }
        let task = Arc::new(Self {
            owner: Arc::downgrade(owner),
            original: ticket.original,
            generation: ticket.generation,
            resources: Arc::clone(resources),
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
                waiter: None,
            }),
        });
        task.current()?;
        let mut inner = owner.lock()?;
        if inner.capture.is_some()
            || !ticket.exact(&mut inner)?.attempted
            || inner.scm_reads.contains_key(&ticket.original)
            || !inner
                .resources
                .get(&(Family::ScmInspection, ticket.original))
                .is_some_and(|r| Arc::ptr_eq(r, resources))
            || inner
                .scm_reads
                .values()
                .filter(|t| {
                    !t.slot
                        .try_lock()
                        .is_ok_and(|s| s.joined == Some(true) && s.reply.is_none())
                })
                .count()
                >= ACTIVE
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
                .get(&(Family::ScmInspection, self.original))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !inner
                .resources
                .get(&(Family::ScmInspection, self.original))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn current(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&current)
    }
    fn matches_runtime(&self, current: &DesktopRuntime) -> Result<()> {
        if !Arc::ptr_eq(self.resources.service(), &current.service)
            || !Arc::ptr_eq(self.resources.session(), &current.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &current.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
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
        self.current()?;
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
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task.read()))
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
        let service = self.resources.service();
        let session = self.resources.session();
        match &self.request {
            Request::Status(r) => service
                .observe_source_control_status(session, r)
                .map(|v| Content::Status(Box::new(v))),
            Request::Diff(r) => service
                .observe_source_control_diff(session, r)
                .map(|v| Content::Diff(Box::new(v))),
        }
        .map_err(|e| e.to_string())
    }
    fn commit_reply(&self, result: Result<Delivered>) -> Result<Option<Waker>> {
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
            .get_mut(&(Family::ScmInspection, self.original))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        slot.returned = true;
        // The successful slot publication is the read's linearization, under
        // actual runtime and Store guards. It is for this IPC only, not a cache.
        if !slot.taken && !self.cancelled.load(Ordering::Acquire) {
            slot.reply = Some(result);
        }
        Ok(slot.waiter.take())
    }
    // No Store/runtime guard is held here. Even lost/poisoned custody must
    // finish the IPC negatively; it never turns uncertainty into content.
    fn fail_reply(&self, error: String) -> Option<Waker> {
        if let Ok(waiter) = self.commit_reply(Err(error.clone())) {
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
    fn publish_value(&self, value: Delivered) -> Result<Option<Waker>> {
        #[cfg(test)]
        {
            let before = self.before_commit.lock().unwrap().take();
            if let Some(before) = before {
                before();
            }
        }
        self.commit_reply(Ok(value))
    }
    fn publish(&self, content: Content) -> Result<Option<Waker>> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let current = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&current)?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(RECOVERY.into());
        }
        let service = self.resources.service();
        let session = self.resources.session();
        match content {
            Content::Status(value) => value.publish(service, session, |value| {
                self.publish_value(Delivered::Status(Box::new(value)))
            }),
            Content::Diff(value) => value.publish(service, session, |value| {
                self.publish_value(Delivered::Diff(Box::new(value)))
            }),
        }
        .map_err(|error| error.to_string())?
        // The current-runtime guard and native Store guard are gone on return;
        // the caller may then wake. No native guard waits for the executor.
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
        Ok(ReadView {
            original: self.original,
            attempted: slot.attempted,
            released: slot.released,
            returned: slot.returned,
            joined: slot.joined,
            content_retained: slot.reply.is_some(),
            state: inner
                .entries
                .get(&(Family::ScmInspection, self.original))
                .ok_or(UNAVAILABLE)?
                .state,
        })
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
                (
                    Some(slot.reply.take().unwrap_or_else(|| Err(RECOVERY.into()))),
                    slot.waiter.take(),
                )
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
        self.0.cancelled.store(true, Ordering::Release);
        let (waiter, content) = {
            let mut slot = self.0.slot.lock().unwrap_or_else(|p| p.into_inner());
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
                .filter(|e| e.family == Family::ScmInspection)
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
            task.observe(true)?;
        }
        let activity = self.observe()?;
        let mut members = Vec::new();
        for task in tasks {
            let view = task.observe(false)?;
            members.push((task, view));
        }
        self.revalidate(&activity)?;
        Ok(ReadObservation { activity, members })
    }
    pub(crate) fn revalidate_scm_reads(&self, view: &ReadObservation) -> Result<()> {
        self.revalidate(&view.activity)?;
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
