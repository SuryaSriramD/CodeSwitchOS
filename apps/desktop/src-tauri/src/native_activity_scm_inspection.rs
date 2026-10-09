//! Exact original mutation receipt workers. No Work can be reconstructed here.
//! The parent remains the only mutation owner; joining a read never settles it.
use super::*;
use crate::DesktopRuntime;
use std::sync::atomic::{AtomicBool, Ordering};
const FAMILY_OUTSTANDING: usize = 8;
const ORDINARY_OUTSTANDING: usize = FAMILY_OUTSTANDING - 1;
const PARENT_OUTSTANDING: usize = 2;
struct Slot {
    attempted: bool,
    handle: Option<JoinHandle<()>>,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    reply: Option<Result<Option<ScmOperation>>>,
    taken: bool,
    waiter: Option<Waker>,
}
pub(super) struct Read {
    parent: Weak<Task>,
    id: Uuid,
    request: ScmOperationLookup,
    runtime: Weak<Mutex<DesktopRuntime>>,
    cancelled: AtomicBool,
    slot: Mutex<Slot>,
    #[cfg(test)]
    before_publish: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    before_join: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    #[cfg(test)]
    publication_finished: AtomicBool,
}
struct Reply(Arc<Read>);
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReadView {
    id: Uuid,
    attempted: bool,
    released: bool,
    returned: bool,
    joined: Option<bool>,
    content_retained: bool,
}
pub(crate) async fn lookup(
    parent: Arc<Task>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmOperationLookup,
) -> Result<Option<ScmOperation>> {
    retain(&parent, runtime, request)?.spawn()?.await
}
pub(crate) async fn existing(
    parent: Arc<Task>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmOperationRequest,
) -> Result<ScmOperation> {
    // An occupied request ID cannot substitute a different original action.
    if serde_json::to_vec(&parent.request).map_err(|_| UNAVAILABLE)?
        != serde_json::to_vec(&request).map_err(|_| UNAVAILABLE)?
    {
        return Err(UNAVAILABLE.into());
    }
    lookup(
        parent,
        runtime,
        ScmOperationLookup {
            scope: request.scope,
            request_id: request.request_id,
        },
    )
    .await?
    .ok_or_else(|| RECOVERY.into())
}
fn matches(parent: &Task, request: &ScmOperationLookup) -> Result<()> {
    if request.request_id != parent.original
        || request.scope.expected_project_id != parent.request.scope.expected_project_id
        || request.scope.repository_id != parent.request.scope.repository_id
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}
fn current_arcs(parent: &Task, runtime: &DesktopRuntime) -> Result<()> {
    if !Arc::ptr_eq(parent.resources.service(), &runtime.service)
        || !Arc::ptr_eq(parent.resources.session(), &runtime.execution_session)
        || !Arc::ptr_eq(parent.resources.blobs(), &runtime.blobs)
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}
fn current(parent: &Task, runtime: &DesktopRuntime) -> Result<()> {
    current_arcs(parent, runtime)?;
    super::super::runtime_inspection::same_leases(
        parent.resources.application_lock(),
        &runtime._application_lock,
    )
}
fn can_shed(read: &Read) -> bool {
    read.slot.try_lock().is_ok_and(|s| {
        s.joined == Some(true)
            && s.reply.is_none()
            && (s.taken || read.cancelled.load(Ordering::Acquire))
    })
}
fn reusable(read: &Read) -> bool {
    read.slot.try_lock().is_ok_and(|s| {
        s.returned
            && (s.taken || read.cancelled.load(Ordering::Acquire))
            && s.reply.is_none()
            && !s.joining
            && s.joined.is_none()
            && s.handle.as_ref().is_some_and(JoinHandle::is_finished)
    })
}
fn join_predecessors(parent: &Task, current: &Read) -> Result<()> {
    let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
    let predecessors = {
        let ledger = owner.lock()?;
        parent.exact(&ledger)?;
        let mut reads = Vec::new();
        for original in ledger.scm_tasks.values() {
            reads.extend(
                original
                    .inspections
                    .try_lock()
                    .map_err(|_| UNAVAILABLE)?
                    .iter()
                    .cloned(),
            );
        }
        reads
    };
    // Only this retained worker may perform these joins. Finished is merely
    // eligibility; capacity becomes free only after actual join is recorded.
    for prior in predecessors {
        if !std::ptr::eq(prior.as_ref(), current) && reusable(&prior) {
            prior.observe(true)?;
        }
    }
    Ok(())
}
fn retain(
    parent: &Arc<Task>,
    runtime: &Arc<Mutex<DesktopRuntime>>,
    request: ScmOperationLookup,
) -> Result<Arc<Read>> {
    matches(parent, &request)?;
    {
        let current_runtime = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        current_arcs(parent, &current_runtime)?;
    }
    // Never OS-join on the IPC executor. Workers/explicit collection can join
    // old children; admission only sheds children already actually joined.
    let mut children = parent.inspections.lock().map_err(|_| UNAVAILABLE)?;
    let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
    let mut ledger = owner.lock()?;
    parent.exact(&ledger)?;
    // Admission serializes on the same family ledger. Opposing child/list
    // users may hold their lock before waiting on this ledger, so every scan
    // under it is nonblocking; contention is retained/unknown, never free.
    let completed: Vec<bool> = children.iter().map(|r| can_shed(r)).collect();
    let own_outstanding = completed.iter().filter(|done| !**done).count();
    let own_progress = children.iter().any(|read| reusable(read));
    if own_outstanding >= PARENT_OUTSTANDING || (own_outstanding != 0 && !own_progress) {
        return Err(RECOVERY.into());
    }
    let mut family_outstanding = own_outstanding;
    let mut progress = own_progress;
    for other in ledger.scm_tasks.values() {
        if Arc::ptr_eq(other, parent) {
            continue;
        }
        let siblings = other.inspections.try_lock().map_err(|_| UNAVAILABLE)?;
        progress |= siblings.iter().any(|read| reusable(read));
        family_outstanding = family_outstanding
            .checked_add(siblings.iter().filter(|read| !can_shed(read)).count())
            .ok_or(UNAVAILABLE)?;
        if family_outstanding >= FAMILY_OUTSTANDING {
            return Err(RECOVERY.into());
        }
    }
    if family_outstanding >= FAMILY_OUTSTANDING
        || (family_outstanding >= ORDINARY_OUTSTANDING && !progress)
    {
        return Err(RECOVERY.into());
    }
    let read = Arc::new(Read {
        parent: Arc::downgrade(parent),
        id: Uuid::new_v4(),
        request,
        runtime: Arc::downgrade(runtime),
        cancelled: AtomicBool::new(false),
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
        #[cfg(test)]
        before_publish: Mutex::new(None),
        #[cfg(test)]
        before_join: Mutex::new(None),
        #[cfg(test)]
        publication_finished: AtomicBool::new(false),
    });
    next(&mut ledger)?;
    let mut retired = Vec::new();
    let mut kept = Vec::with_capacity(children.len() + 1);
    for (prior, complete) in children.drain(..).zip(completed) {
        if complete {
            retired.push(prior);
        } else {
            kept.push(prior);
        }
    }
    kept.push(Arc::clone(&read));
    *children = kept;
    // Original recovery remains available while collection is closed; this
    // actual new child changes the same ledger generation before any release.
    drop(ledger);
    drop(children);
    drop(retired);
    Ok(read)
}
impl Read {
    fn parent(&self) -> Result<Arc<Task>> {
        self.parent.upgrade().ok_or_else(|| UNAVAILABLE.into())
    }
    fn exact(&self, parent: &Task, ledger: &Inner) -> Result<()> {
        parent.exact(ledger)?;
        matches(parent, &self.request)?;
        // Slot -> children uses try_lock only. Admission never blocks while
        // holding children on a child slot; unknown contention refuses.
        let children = parent.inspections.try_lock().map_err(|_| UNAVAILABLE)?;
        if !children.iter().any(|r| std::ptr::eq(r.as_ref(), self)) {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn spawn(self: &Arc<Self>) -> Result<Reply> {
        self.spawn_with(|run| {
            std::thread::Builder::new()
                .name("scm-original-inspection".into())
                .spawn(run)
        })
    }
    fn spawn_with(
        self: &Arc<Self>,
        spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
    ) -> Result<Reply> {
        let parent = self.parent()?;
        let mut slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
        let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut ledger = owner.lock()?;
        self.exact(&parent, &ledger)?;
        if slot.attempted || self.cancelled.load(Ordering::Acquire) {
            return Err(RECOVERY.into());
        }
        slot.attempted = true;
        next(&mut ledger)?;
        let (release, wait) = mpsc::sync_channel(1);
        let read = Arc::clone(self);
        let handle = spawn(Box::new(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                wait.recv().map_err(|_| RECOVERY)?;
                if read.cancelled.load(Ordering::Acquire) {
                    return Err(RECOVERY.into());
                }
                let parent = read.parent()?;
                // The eighth slot is reserved for progress: this same retained
                // worker joins consumed finished predecessors across the family
                // before reading. No IPC thread joins, no ninth scheduler runs.
                join_predecessors(&parent, &read)?;
                {
                    // Paired-lease checks inspect root metadata. Keep them on
                    // this retained worker, never on the async IPC executor.
                    let runtime = read.runtime.upgrade().ok_or(UNAVAILABLE)?;
                    let runtime = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
                    current(&parent, &runtime)?;
                }
                parent.inspect(&read.request)
            }))
            .unwrap_or_else(|_| Err(RECOVERY.into()));
            #[cfg(test)]
            {
                let before = read.before_publish.lock().unwrap().take();
                if let Some(before) = before {
                    before();
                }
            }
            let finished = match result {
                Ok(value) => read.publish(value),
                Err(error) => Err(error),
            };
            let wake = match finished {
                Ok(wake) => wake,
                Err(error) => read.fail(error),
            };
            if let Some(wake) = wake {
                wake.wake();
            }
            #[cfg(test)]
            read.publication_finished.store(true, Ordering::Release);
        }))
        .map_err(|_| RECOVERY)?;
        slot.handle = Some(handle);
        slot.released = true;
        release.send(()).map_err(|_| RECOVERY)?;
        Ok(Reply(Arc::clone(self)))
    }
    fn commit(&self, value: Result<Option<ScmOperation>>) -> Result<Option<Waker>> {
        let parent = self.parent()?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut ledger = owner.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&parent, &ledger)?;
        if slot.returned {
            return Err(RECOVERY.into());
        }
        next(&mut ledger)?;
        slot.returned = true;
        if !slot.taken && !self.cancelled.load(Ordering::Acquire) {
            slot.reply = Some(value);
        }
        Ok(slot.waiter.take())
    }
    fn fail(&self, error: String) -> Option<Waker> {
        // No runtime/Store guard remains. This is negative IPC completion only;
        // inaccessible/poisoned original custody never becomes content or release.
        if let Ok(wake) = self.commit(Err(error.clone())) {
            return wake;
        }
        let mut slot = self.slot.lock().unwrap_or_else(|p| p.into_inner());
        if !slot.returned {
            slot.returned = true;
            if !slot.taken && !self.cancelled.load(Ordering::Acquire) {
                slot.reply = Some(Err(error));
            }
        }
        slot.waiter.take()
    }
    fn publish(&self, value: Option<ScmOperation>) -> Result<Option<Waker>> {
        let parent = self.parent()?;
        let runtime = self.runtime.upgrade().ok_or(UNAVAILABLE)?;
        let runtime = runtime.try_lock().map_err(|_| UNAVAILABLE)?;
        current(&parent, &runtime)?;
        if self.cancelled.load(Ordering::Acquire) {
            return Err(RECOVERY.into());
        }
        parent
            .resources
            .service()
            .publish_source_control_receipt(
                parent.resources.session(),
                &self.request,
                &parent.request,
                &value,
                |value| self.commit(Ok(value)),
            )
            .map_err(|e| e.to_string())?
    }
    fn observe(&self, join: bool) -> Result<ReadView> {
        let parent = self.parent()?;
        let mut slot = self.slot.try_lock().map_err(|_| UNAVAILABLE)?;
        let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
        let mut ledger = owner.lock()?;
        self.exact(&parent, &ledger)?;
        if slot.joining {
            return Err(UNAVAILABLE.into());
        }
        if join && slot.handle.as_ref().is_some_and(JoinHandle::is_finished) {
            let handle = slot.handle.take().ok_or(UNAVAILABLE)?;
            slot.joining = true;
            next(&mut ledger)?;
            drop(ledger);
            drop(slot);
            #[cfg(test)]
            {
                let before = self.before_join.lock().unwrap().take();
                if let Some(before) = before {
                    before();
                }
            }
            let joined = handle.join().is_ok();
            slot = self.slot.lock().map_err(|_| UNAVAILABLE)?;
            ledger = owner.lock()?;
            self.exact(&parent, &ledger)?;
            if !slot.joining || slot.handle.is_some() || slot.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            slot.joining = false;
            slot.joined = Some(joined);
            next(&mut ledger)?;
        }
        Ok(ReadView {
            id: self.id,
            attempted: slot.attempted,
            released: slot.released,
            returned: slot.returned,
            joined: slot.joined,
            content_retained: slot.reply.is_some(),
        })
    }
}
pub(super) fn observe(parent: &Task, join: bool) -> Result<Vec<ReadView>> {
    let children = parent.inspections.lock().map_err(|_| UNAVAILABLE)?.clone();
    children.iter().map(|read| read.observe(join)).collect()
}
impl Future for Reply {
    type Output = Result<Option<ScmOperation>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let next = cx.waker().clone();
        let (result, prior) = {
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
                (None, slot.waiter.replace(next))
            }
        };
        drop(prior);
        result.map_or(Poll::Pending, Poll::Ready)
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        self.0.cancelled.store(true, Ordering::Release);
        let (wake, value) = {
            let mut slot = self.0.slot.lock().unwrap_or_else(|p| p.into_inner());
            (slot.waiter.take(), slot.reply.take())
        };
        drop(wake);
        drop(value);
    }
}

#[cfg(test)]
#[path = "native_activity_scm_inspection_tests.rs"]
mod tests;
