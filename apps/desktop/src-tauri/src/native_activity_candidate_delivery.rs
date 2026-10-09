//! Fixed read-only response workers. Original sampling is never replayed.
use super::*;
use crate::integration_candidates::{CandidateBroker, ReviewReadView};
use std::sync::atomic::{AtomicBool, Ordering};
const HANDLES: usize = 8;
// Keep one handle available for a delivery that joins consumed predecessors.
const ORDINARY_HANDLES: usize = HANDLES - 1;
struct State {
    handle: Option<JoinHandle<()>>,
    attempted: bool,
    released: bool,
    returned: bool,
    joining: bool,
    joined: Option<bool>,
    taken: bool,
    reply: Option<Result<Option<ReviewReadView>>>,
    waiter: Option<Waker>,
}
#[cfg(test)]
#[derive(Default)]
pub(super) struct Hooks {
    pub(super) before: Option<Box<dyn FnOnce() + Send>>,
    pub(super) commit: Option<Box<dyn FnOnce() + Send>>,
}
pub(super) struct Delivery {
    parent: Weak<Task>,
    broker: Weak<CandidateBroker>,
    abandoned: AtomicBool,
    state: Mutex<State>,
    #[cfg(test)]
    hooks: Mutex<Hooks>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct View {
    attempted: bool,
    released: bool,
    returned: bool,
    joining: bool,
    pub(super) joined: Option<bool>,
    taken: bool,
    content: bool,
}
pub(super) struct Reply(Arc<Delivery>);
impl Delivery {
    fn reusable(&self) -> bool {
        self.state.try_lock().is_ok_and(|s| {
            s.returned
                && (s.taken || self.abandoned.load(Ordering::Acquire))
                && !s.joining
                && s.joined != Some(false)
                && (s.joined == Some(true)
                    || s.handle.as_ref().is_some_and(JoinHandle::is_finished))
        })
    }
    fn handle_count(&self) -> Result<usize> {
        let s = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        Ok(usize::from(
            s.handle.is_some()
                || s.joining
                || s.reply.is_some()
                || !s.returned
                || s.joined != Some(true),
        ))
    }
    fn exact(&self, parent: &Task, inner: &Inner) -> Result<()> {
        parent.exact(inner)?;
        if !parent
            .deliveries
            .try_lock()
            .map_err(|_| UNAVAILABLE)?
            .iter()
            .any(|v| std::ptr::eq(v.as_ref(), self))
        {
            return Err(UNAVAILABLE.into());
        }
        Ok(())
    }
    fn publish(&self, value: Result<Option<ReviewReadView>>) -> Result<Option<Waker>> {
        #[cfg(test)]
        {
            let hook = self.hooks.lock().unwrap().commit.take();
            if let Some(hook) = hook {
                hook();
            }
        }
        let parent = self.parent.upgrade().ok_or(UNAVAILABLE)?;
        let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
        // Other families hold activity while entering Store. Never wait for
        // that mutex from this final Store-gated publication callback.
        let mut inner = owner.inner.try_lock().map_err(|_| UNAVAILABLE)?;
        self.exact(&parent, &inner)?;
        let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        if state.returned {
            return Err(UNAVAILABLE.into());
        }
        next(&mut inner)?;
        state.returned = true;
        if !state.taken && !self.abandoned.load(Ordering::Acquire) {
            state.reply = Some(value);
        }
        Ok(state.waiter.take())
    }
    fn failed(&self, error: String) -> Option<Waker> {
        // Called only after every native gate has gone. In particular failure
        // to try-lock activity must still complete the waiting IPC negatively.
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !state.returned {
            state.returned = true;
            if !state.taken && !self.abandoned.load(Ordering::Acquire) {
                state.reply = Some(Err(error));
            }
        }
        state.waiter.take()
    }
    fn work(&self) -> Result<Option<Waker>> {
        let parent = self.parent.upgrade().ok_or(UNAVAILABLE)?;
        let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
        // Join only actual finished predecessors, on this retained worker and
        // outside every runtime, Store, activity and response lock.
        let predecessors = snapshot(&owner)?;
        for prior in predecessors {
            if !std::ptr::eq(prior.as_ref(), self) && prior.reusable() {
                prior.observe(true)?;
            }
        }
        reap_consumed(&owner)?;
        // Cleanup refusal keeps original custody; final source/access checks
        // independently decide whether this read-only response can be published.
        let _ = parent.observe(true);
        if self.abandoned.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        let broker = self.broker.upgrade().ok_or(UNAVAILABLE)?;
        #[cfg(test)]
        {
            let before = self.hooks.lock().unwrap().before.take();
            if let Some(before) = before {
                before();
            }
        }
        if self.abandoned.load(Ordering::Acquire) {
            return Err(UNAVAILABLE.into());
        }
        parent.publish_content(&broker, |content| self.publish(Ok(content)))
    }
    pub(super) fn observe(&self, join: bool) -> Result<View> {
        let handle = {
            let mut state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
            if state.joining {
                return Err(UNAVAILABLE.into());
            }
            if join && state.handle.as_ref().is_some_and(JoinHandle::is_finished) {
                state.joining = true;
                state.handle.take()
            } else {
                None
            }
        };
        if let Some(handle) = handle {
            let joined = handle.join().is_ok();
            let mut state = self.state.lock().map_err(|_| UNAVAILABLE)?;
            if !state.joining || state.handle.is_some() || state.joined.is_some() {
                return Err(UNAVAILABLE.into());
            }
            state.joining = false;
            state.joined = Some(joined);
        }
        let state = self.state.try_lock().map_err(|_| UNAVAILABLE)?;
        Ok(View {
            attempted: state.attempted,
            released: state.released,
            returned: state.returned,
            joining: state.joining,
            joined: state.joined,
            taken: state.taken,
            content: state.reply.is_some(),
        })
    }
}
fn snapshot(owner: &NativeActivity) -> Result<Vec<Arc<Delivery>>> {
    let inner = owner.lock()?;
    let mut all = Vec::new();
    for task in inner.candidate_reads.values() {
        all.extend(
            task.deliveries
                .try_lock()
                .map_err(|_| UNAVAILABLE)?
                .iter()
                .cloned(),
        );
    }
    Ok(all)
}
fn reap_consumed(owner: &NativeActivity) -> Result<()> {
    let mut dropped = Vec::new();
    {
        let mut inner = owner.lock()?;
        for task in inner.candidate_reads.values() {
            let mut entries = task.deliveries.try_lock().map_err(|_| UNAVAILABLE)?;
            let mut index = 0;
            while index < entries.len() {
                let remove = entries[index].state.try_lock().is_ok_and(|s| {
                    s.joined == Some(true)
                        && s.reply.is_none()
                        && (s.taken || entries[index].abandoned.load(Ordering::Acquire))
                });
                if remove {
                    dropped.push(entries.remove(index));
                } else {
                    index += 1;
                }
            }
        }
        if !dropped.is_empty() {
            next(&mut inner)?;
        }
    }
    // Even final Arc/waker destruction cannot run under activity.
    drop(dropped);
    Ok(())
}
pub(super) fn start(parent: &Arc<Task>, broker: &Arc<CandidateBroker>) -> Result<Reply> {
    start_with(parent, broker, |run| {
        std::thread::Builder::new()
            .name("review-content-delivery".into())
            .spawn(run)
    })
}
fn start_with(
    parent: &Arc<Task>,
    broker: &Arc<CandidateBroker>,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<JoinHandle<()>>,
) -> Result<Reply> {
    parent.matches_broker(broker)?;
    let owner = parent.owner.upgrade().ok_or(UNAVAILABLE)?;
    let delivery = Arc::new(Delivery {
        parent: Arc::downgrade(parent),
        broker: Arc::downgrade(broker),
        abandoned: AtomicBool::new(false),
        #[cfg(test)]
        hooks: Mutex::new(std::mem::take(
            &mut *parent.next_delivery_hooks.lock().unwrap(),
        )),
        state: Mutex::new(State {
            handle: None,
            attempted: false,
            released: false,
            returned: false,
            joining: false,
            joined: None,
            taken: false,
            reply: None,
            waiter: None,
        }),
    });
    let mut inner = owner.lock()?;
    parent.exact(&inner)?;
    if inner.capture.is_some() {
        return Err(UNAVAILABLE.into());
    }
    let mut handles = 0usize;
    let mut reusable = false;
    for task in inner.candidate_reads.values() {
        let entries = task.deliveries.try_lock().map_err(|_| UNAVAILABLE)?;
        for prior in entries.iter() {
            let count = prior.handle_count()?;
            handles += count;
            reusable |= count != 0 && prior.reusable();
        }
    }
    if handles >= HANDLES || (handles >= ORDINARY_HANDLES && !reusable) {
        return Err(UNAVAILABLE.into());
    }
    {
        let mut entries = parent.deliveries.try_lock().map_err(|_| UNAVAILABLE)?;
        if entries.iter().any(|prior| {
            !prior.state.try_lock().is_ok_and(|s| {
                s.returned
                    && (s.taken || prior.abandoned.load(Ordering::Acquire))
                    && s.joined != Some(false)
            })
        }) {
            return Err(UNAVAILABLE.into());
        }
        entries.push(Arc::clone(&delivery));
    }
    next(&mut inner)?;
    let mut state = delivery.state.lock().map_err(|_| UNAVAILABLE)?;
    state.attempted = true;
    #[cfg(test)]
    parent.delivery_started.fetch_add(1, Ordering::AcqRel);
    let (release, wait) = mpsc::sync_channel(1);
    let original = Arc::downgrade(&delivery);
    let handle = spawn(Box::new(move || {
        let Some(original) = original.upgrade() else {
            return;
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            wait.recv().map_err(|_| UNAVAILABLE.to_string())?;
            original.work()
        }))
        .unwrap_or_else(|_| Err(UNAVAILABLE.into()));
        let waiter = match result {
            Ok(waiter) => waiter,
            Err(error) => original.failed(error),
        };
        if let Some(waiter) = waiter {
            waiter.wake();
        }
        #[cfg(test)]
        if let Some(parent) = original.parent.upgrade() {
            parent.delivery_finished.fetch_add(1, Ordering::Release);
        }
    }))
    .map_err(|_| UNAVAILABLE)?;
    state.handle = Some(handle);
    state.released = true;
    release.send(()).map_err(|_| UNAVAILABLE)?;
    drop(state);
    drop(inner);
    Ok(Reply(delivery))
}
impl Future for Reply {
    type Output = Result<Option<ReviewReadView>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let next_waiter = cx.waker().clone();
        let (reply, old) = {
            let mut state = match self.0.state.lock() {
                Ok(v) => v,
                Err(_) => return Poll::Ready(Err(UNAVAILABLE.into())),
            };
            if state.taken {
                return Poll::Ready(Err(UNAVAILABLE.into()));
            }
            if state.returned {
                state.taken = true;
                (
                    Some(
                        state
                            .reply
                            .take()
                            .unwrap_or_else(|| Err(UNAVAILABLE.into())),
                    ),
                    state.waiter.take(),
                )
            } else {
                (None, state.waiter.replace(next_waiter))
            }
        };
        drop(old);
        reply.map_or(Poll::Pending, Poll::Ready)
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        self.0.abandoned.store(true, Ordering::Release);
        let (waiter, content) = {
            let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
            (state.waiter.take(), state.reply.take())
        };
        drop(waiter);
        drop(content);
    }
}

#[cfg(test)]
pub(super) fn finished(parent: &Task) -> bool {
    parent.deliveries.lock().unwrap().iter().all(|entry| {
        let state = entry.state.lock().unwrap();
        state.joined.is_some() || state.handle.as_ref().is_some_and(JoinHandle::is_finished)
    })
}
#[cfg(test)]
pub(super) fn scheduler_refusal(parent: &Arc<Task>, broker: &Arc<CandidateBroker>) -> Result<()> {
    start_with(parent, broker, |_| {
        Err(std::io::Error::other("fixture scheduler refusal"))
    })
    .map(drop)
}

#[cfg(test)]
pub(super) fn locks_free(parent: &Task) -> bool {
    let Ok(entries) = parent.deliveries.try_lock() else {
        return false;
    };
    entries.iter().all(|entry| entry.state.try_lock().is_ok())
}
