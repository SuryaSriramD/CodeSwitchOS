//! Retained fixed receipt/reconciliation workers for originals without a live
//! mutation Task. A poll identity never replaces its mutation request identity.
use super::{resources::Resources, *};
use crate::{source_control, DesktopRuntime};
use codeswitch_orchestrator::source_control::{
    ScmOperation, ScmOperationLookup, ScmOperationRequest,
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
pub(super) fn admission_available(ledger: &Inner) -> bool {
    let count = ledger.scm_recoveries.len();
    count < ACTIVE && (count < ACTIVE - 1 || ledger.scm_recoveries.values().any(|p| p.joinable()))
}
#[derive(Clone, serde::Serialize)]
pub(crate) enum Request {
    Existing(ScmOperationRequest),
    Lookup(ScmOperationLookup),
}
impl Request {
    pub(crate) fn lookup(&self) -> ScmOperationLookup {
        match self {
            Self::Existing(r) => ScmOperationLookup {
                scope: r.scope.clone(),
                request_id: r.request_id,
            },
            Self::Lookup(r) => r.clone(),
        }
    }
    fn original(&self) -> Option<&ScmOperationRequest> {
        match self {
            Self::Existing(r) => Some(r),
            Self::Lookup(_) => None,
        }
    }
}
struct Slot {
    handle: Option<JoinHandle<()>>,
    attempted: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    reply: Option<Result<Option<ScmOperation>>>,
    consumed: bool,
    published: bool,
    waiter: Option<Waker>,
}
pub(crate) struct Task {
    owner: Weak<NativeActivity>,
    id: Uuid,
    generation: u64,
    resources: Arc<Resources>,
    runtime: Weak<Mutex<DesktopRuntime>>,
    request: Request,
    registry: source_control::owners::Registry,
    cancelled: AtomicBool,
    reply_taken: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}
struct Reply(Arc<Task>);
impl Task {
    pub(super) fn retain(
        ticket: &Ticket,
        resources: &Arc<Resources>,
        runtime: &Arc<Mutex<DesktopRuntime>>,
        request: Request,
        registry: source_control::owners::Registry,
    ) -> Result<Arc<Self>> {
        let task = Arc::new(Self {
            owner: Arc::downgrade(&ticket.owner),
            id: ticket.original,
            generation: ticket.generation,
            resources: Arc::clone(resources),
            runtime: Arc::downgrade(runtime),
            request,
            registry,
            cancelled: AtomicBool::new(false),
            reply_taken: AtomicBool::new(false),
            slot: Mutex::new(Slot {
                handle: None,
                attempted: false,
                returned: false,
                joining: false,
                joined: None,
                reply: None,
                consumed: false,
                published: false,
                waiter: None,
            }),
            #[cfg(test)]
            before_publish: Mutex::new(None),
        });
        task.current()?;
        let mut ledger = ticket.owner.lock()?;
        let count = ledger.scm_recoveries.len();
        let progress = ledger.scm_recoveries.values().any(|p| p.joinable());
        if ticket.family != Family::ScmRecovery
            || !ticket.exact(&mut ledger)?.attempted
            || count >= ACTIVE
            || (count >= ACTIVE - 1 && !progress)
            || ledger.scm_recoveries.contains_key(&task.id)
        {
            return Err(UNAVAILABLE.into());
        }
        next(&mut ledger)?;
        ledger.scm_recoveries.insert(task.id, Arc::clone(&task));
        Ok(task)
    }
    fn exact(&self, ledger: &Inner) -> Result<()> {
        if !ledger
            .scm_recoveries
            .get(&self.id)
            .is_some_and(|p| std::ptr::eq(p.as_ref(), self))
            || !ledger
                .entries
                .get(&(Family::ScmRecovery, self.id))
                .is_some_and(|e| e.generation == self.generation && e.attempted)
            || !ledger
                .resources
                .get(&(Family::ScmRecovery, self.id))
                .is_some_and(|r| Arc::ptr_eq(r, &self.resources))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn matches_runtime(&self, runtime: &DesktopRuntime) -> Result<()> {
        if !Arc::ptr_eq(self.resources.service(), &runtime.service)
            || !Arc::ptr_eq(self.resources.session(), &runtime.execution_session)
            || !Arc::ptr_eq(self.resources.blobs(), &runtime.blobs)
        {
            return Err(UNAVAILABLE.into());
        }
        super::runtime_inspection::same_leases(
            self.resources.application_lock(),
            &runtime._application_lock,
        )
    }
    fn current(&self) -> Result<()> {
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let held = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&held)
    }
    fn joinable(&self) -> bool {
        self.slot.try_lock().is_ok_and(|s| {
            s.returned
                && s.consumed
                && s.published
                && !s.joining
                && s.joined.is_none()
                && s.handle.as_ref().is_some_and(JoinHandle::is_finished)
        })
    }
    fn collect_predecessors(&self) -> Result<()> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let prior = {
            let ledger = owner.lock()?;
            self.exact(&ledger)?;
            ledger
                .scm_recoveries
                .values()
                .filter(|p| !std::ptr::eq(p.as_ref(), self))
                .cloned()
                .collect::<Vec<_>>()
        };
        for task in prior {
            if task.joinable() {
                task.join_and_retire()?;
            }
        }
        Ok(())
    }
    fn join_and_retire(&self) -> Result<()> {
        let handle = {
            let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
            if !slot.returned
                || !slot.consumed
                || !slot.published
                || slot.joining
                || slot.joined.is_some()
                || !slot.handle.as_ref().is_some_and(JoinHandle::is_finished)
            {
                return Err(UNAVAILABLE.into());
            }
            slot.joining = true;
            slot.handle.take().ok_or(UNAVAILABLE)?
        };
        let joined = handle.join().is_ok();
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        slot.joining = false;
        slot.joined = Some(joined);
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut ledger = owner.lock()?;
        self.exact(&ledger)?;
        next(&mut ledger)?;
        if !joined || !slot.consumed || !slot.published || self.cancelled.load(Ordering::Acquire) {
            return Ok(());
        }
        let task = ledger.scm_recoveries.remove(&self.id);
        let resources = ledger.resources.remove(&(Family::ScmRecovery, self.id));
        ledger.entries.remove(&(Family::ScmRecovery, self.id));
        drop(ledger);
        drop(slot);
        drop(task);
        drop(resources);
        Ok(())
    }
    fn spawn(self: &Arc<Self>) -> Result<Reply> {
        self.current()?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        let mut ledger = owner.lock()?;
        self.exact(&ledger)?;
        if ledger.capture.is_some() || slot.attempted || self.cancelled.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        slot.attempted = true;
        next(&mut ledger)?;
        let (release, wait) = mpsc::sync_channel(1);
        let task = Arc::clone(self);
        slot.handle = Some(
            std::thread::Builder::new()
                .name("scm-recovery-original".into())
                .spawn(move || {
                    let result = if wait.recv().is_ok() {
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| task.run()))
                            .unwrap_or_else(|_| Err(UNAVAILABLE.into()))
                    } else {
                        Err(UNAVAILABLE.into())
                    };
                    let mut wakes = Vec::new();
                    let outcome = match result {
                        Ok(wake) => {
                            wakes.extend(wake);
                            Ok(())
                        }
                        Err(error) => Err(error),
                    };
                    let final_wake = match task.finish_error_or_return(outcome) {
                        Ok(wake) => wake,
                        Err(error) => task.fail_reply(error),
                    };
                    wakes.extend(final_wake);
                    for wake in wakes {
                        wake.wake();
                    }
                })
                .map_err(|_| UNAVAILABLE)?,
        );
        release.send(()).map_err(|_| UNAVAILABLE)?;
        Ok(Reply(Arc::clone(self)))
    }
    fn run(&self) -> Result<Option<Waker>> {
        self.collect_predecessors()?;
        self.current()?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let interval = codeswitch_workspace::source_control::GitLaunchObservation::begin();
        let value = source_control::inspect_recovery_request(
            &self.resources,
            &self.request,
            &self.registry,
        )?;
        #[cfg(test)]
        {
            let before = self.before_publish.lock().map_err(|_| UNAVAILABLE)?.take();
            if let Some(before) = before {
                before();
            }
        }
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        self.matches_runtime(&runtime)?;
        // A normal reply poll may briefly own this slot. Wait before acquiring
        // Store, so an observer cannot turn a valid receipt into a permanent
        // failed publication. No slot owner waits for Store; ledger acquisition
        // inside the final Store gate remains nonblocking.
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        self.resources
            .service()
            .publish_source_control_recovery_receipt(
                self.resources.session(),
                &self.request.lookup(),
                self.request.original(),
                &value,
                |value| {
                    let no_launch = interval.finish();
                    let successful = no_launch.is_some() && value.is_some();
                    self.publish(&mut slot, Ok(value), successful)
                },
            )
            .map_err(|e| e.to_string())?
    }
    fn publish(
        &self,
        slot: &mut Slot,
        result: Result<Option<ScmOperation>>,
        verified: bool,
    ) -> Result<Option<Waker>> {
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        // Other native custody paths can hold the ledger before Store. Never
        // wait for that lock while this final source-publication gate is held.
        let mut ledger = owner.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&ledger)?;
        if slot.reply.is_some() || slot.consumed || self.cancelled.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        next(&mut ledger)?;
        slot.published = verified;
        slot.reply = Some(result);
        Ok(slot.waiter.take())
    }
    fn finish_error_or_return(&self, result: Result<()>) -> Result<Option<Waker>> {
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        let owner = self.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut ledger = owner.lock()?;
        self.exact(&ledger)?;
        match result {
            Ok(()) => {}
            Err(error) => {
                slot.published = false;
                if slot.reply.is_none() && !slot.consumed && !self.cancelled.load(Ordering::Acquire)
                {
                    slot.reply = Some(Err(error));
                }
            }
        }
        next(&mut ledger)?;
        slot.returned = true;
        ledger
            .entries
            .get_mut(&(Family::ScmRecovery, self.id))
            .ok_or(UNAVAILABLE)?
            .state = State::ReturnedRecoveryRequired;
        Ok(slot.waiter.take())
    }
    // Called only after the fixed run and all Store/runtime guards have ended.
    // Poisoned/lost ledger custody must still end the IPC negatively; it never
    // supplies a proof or removes any retained entry, resource, or thread.
    fn fail_reply(&self, error: String) -> Option<Waker> {
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        slot.published = false;
        slot.returned = true;
        if !slot.consumed && !self.cancelled.load(Ordering::Acquire) {
            slot.reply = Some(Err(error));
        }
        slot.waiter.take()
    }
}
impl Future for Reply {
    type Output = Result<Option<ScmOperation>>;
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let waker = context.waker().clone();
        let Ok(mut slot) = self.0.slot.try_lock() else {
            waker.wake_by_ref();
            return Poll::Pending;
        };
        if slot.consumed {
            return Poll::Ready(Err(UNAVAILABLE.into()));
        }
        if let Some(reply) = slot.reply.take() {
            slot.consumed = true;
            self.0.reply_taken.store(true, Ordering::Release);
            let old = slot.waiter.take();
            drop(slot);
            drop(old);
            return Poll::Ready(reply);
        }
        let old = slot.waiter.replace(waker);
        drop(slot);
        drop(old);
        Poll::Pending
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        if self.0.reply_taken.load(Ordering::Acquire) {
            return;
        }
        self.0.cancelled.store(true, Ordering::Release);
        let held = self
            .0
            .slot
            .try_lock()
            .ok()
            .map(|mut s| (s.reply.take(), s.waiter.take()));
        drop(held);
    }
}
pub(crate) async fn inspect(
    original: workbench::Original,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: Request,
    registry: source_control::owners::Registry,
) -> Result<Option<ScmOperation>> {
    original
        .retain_scm_recovery(runtime, request, registry)?
        .spawn()?
        .await
}

#[cfg(test)]
#[path = "native_activity_scm_recovery_tests.rs"]
mod tests;
