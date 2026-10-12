//! Nonblocking observation of original release workers. Actual OS joins run
//! outside caller/Store/activity locks in a retained native observer task.
//! Neither join completion nor returned metadata grants child settlement.
use super::*;
use std::{
    future::Future,
    pin::Pin,
    sync::atomic::{AtomicU8, Ordering},
    task::{Context, Poll, Waker},
};

/// Retained before scheduling the observer, so a lost scheduling handoff cannot
/// detach the original handle or make status start another worker.
pub(super) struct JoinOwner {
    original: Mutex<Option<JoinHandle<()>>>,
    // 0 = unknown, 1 = actual native join returned normally, 2 = worker panicked.
    outcome: AtomicU8,
}
impl JoinOwner {
    fn join(&self) {
        let original = match self.original.lock() {
            Ok(mut held) => held.take(),
            Err(_) => return,
        };
        if let Some(original) = original {
            let result = original.join();
            // Publish before dropping any worker panic payload. The original OS
            // join has returned even if that payload's destructor also panics.
            self.outcome
                .store(if result.is_ok() { 1 } else { 2 }, Ordering::Release);
        }
    }
}
pub(super) struct Observation {
    pub attempted: bool,
    pub present: bool,
    pub joined: bool,
    pub failed: bool,
}
fn snapshot(state: &ThreadState) -> Observation {
    Observation {
        attempted: state.attempted,
        present: state.original.is_some()
            || (state.joining && state.join_owner.is_some() && state.join_observer.is_some()),
        joined: state.joined && !state.joining,
        failed: state.failed,
    }
}
pub(super) fn observe(thread: &Mutex<ThreadState>) -> Result<Observation> {
    let mut state = thread.try_lock().map_err(|_| UNAVAILABLE)?;
    if !state.joining && state.original.as_ref().is_some_and(JoinHandle::is_finished) {
        if !state.attempted
            || state.joined
            || state.join_owner.is_some()
            || state.join_observer.is_some()
        {
            return Err(UNAVAILABLE.into());
        }
        let owner = Arc::new(JoinOwner {
            original: Mutex::new(Some(state.original.take().ok_or(UNAVAILABLE)?)),
            outcome: AtomicU8::new(0),
        });
        state.join_owner = Some(Arc::clone(&owner));
        state.joining = true;
        // This closure never accesses ThreadState. It may block through TLS
        // destruction without holding any status/broker/native activity mutex.
        state.join_observer = Some(tauri::async_runtime::spawn_blocking(move || owner.join()));
    }
    if let Some(observer) = state.join_observer.as_mut() {
        let mut context = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
            state.join_observer = None; // Ready is consumed exactly once.
            let outcome = state
                .join_owner
                .as_ref()
                .ok_or(UNAVAILABLE)?
                .outcome
                .load(Ordering::Acquire);
            if !state.attempted || state.joined || !state.joining || state.original.is_some() {
                state.failed = true;
                return Err(UNAVAILABLE.into());
            }
            state.failed |= result.is_err() || outcome != 1;
            if matches!(outcome, 1 | 2) {
                state.joined = true;
                state.joining = false;
            }
            // A missing actual native outcome remains unresolved. The original
            // owner stays retained and no status call may reschedule it.
        }
    }
    Ok(snapshot(&state))
}

#[cfg(test)]
type StartHook = Box<dyn FnOnce(&ThreadState)>;
#[cfg(test)]
thread_local! {pub(super) static START_HOOK:std::cell::RefCell<Option<StartHook>>=const{std::cell::RefCell::new(None)};}
#[cfg(test)]
pub(super) fn before_release(state: &ThreadState) {
    let hook = START_HOOK.with_borrow_mut(Option::take);
    if let Some(hook) = hook {
        hook(state);
    }
}
#[cfg(not(test))]
pub(super) fn before_release(_: &ThreadState) {}

#[cfg(test)]
#[path = "release_update_worker_tests.rs"]
mod tests;
