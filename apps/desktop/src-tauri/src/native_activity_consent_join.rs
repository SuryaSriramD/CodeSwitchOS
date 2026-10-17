//! One shared typed original-join implementation for both consent families.
//! This owner carries one actual local thread and its result, no grant or effect.
use super::{Result, UNAVAILABLE};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{Context, Poll, Waker},
    thread::JoinHandle,
};
use uuid::Uuid;
pub(super) struct Slot<T> {
    pub(super) original: Option<Uuid>,
    pub(super) attempted: bool,
    pub(super) handle: Option<JoinHandle<Result<T>>>,
    pub(super) join: Option<Arc<OriginalJoin<T>>>,
    pub(super) observer: Option<tauri::async_runtime::JoinHandle<()>>,
    pub(super) observer_complete: bool,
    pub(super) observer_failed: bool,
    pub(super) joined: bool,
    pub(super) pending: Option<Result<T>>,
}
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self {
            original: None,
            attempted: false,
            handle: None,
            join: None,
            observer: None,
            observer_complete: false,
            observer_failed: false,
            joined: false,
            pending: None,
        }
    }
}
pub(super) struct OriginalJoin<T> {
    original: Uuid,
    handle: Mutex<Option<JoinHandle<Result<T>>>>,
    native_joined: AtomicBool,
    result: Mutex<Option<Result<T>>>,
}
impl<T> OriginalJoin<T> {
    fn join(&self) {
        let original = match self.handle.lock() {
            Ok(mut held) => held.take(),
            Err(_) => return,
        };
        let Some(original) = original else {
            return;
        };
        let joined = original.join();
        // The OS join is a sticky fact before any fallible metadata lock or
        // destruction of a user panic payload. Status cannot consume it alone.
        self.native_joined.store(true, Ordering::Release);
        let (outcome, panic) = match joined {
            Ok(value) => (value, None),
            Err(payload) => (Err(UNAVAILABLE.into()), Some(payload)),
        };
        if let Ok(mut result) = self.result.lock() {
            *result = Some(outcome);
        }
        drop(panic);
    }
}
/// Retain the actual observer before releasing a newly created native worker.
/// The existing observation path also uses this fixed custody transfer.
pub(super) fn retain_observer<T: Send + 'static>(slot: &mut Slot<T>) -> Result<()> {
    let original = slot.original.filter(|id| !id.is_nil()).ok_or(UNAVAILABLE)?;
    if !slot.attempted
        || slot.joined
        || slot.join.is_some()
        || slot.observer.is_some()
        || slot.observer_complete
    {
        return Err(UNAVAILABLE.into());
    }
    let owner = Arc::new(OriginalJoin {
        original,
        handle: Mutex::new(Some(slot.handle.take().ok_or(UNAVAILABLE)?)),
        native_joined: AtomicBool::new(false),
        result: Mutex::new(None),
    });
    slot.join = Some(Arc::clone(&owner));
    slot.observer = Some(tauri::async_runtime::spawn_blocking(move || owner.join()));
    Ok(())
}
pub(super) fn observe<T: Send + 'static>(slot: &mut Slot<T>) -> Result<()> {
    observe_with_context(slot, &mut Context::from_waker(Waker::noop()))
}
/// Registers the waiting adapter with the actual async observer. The legacy
/// finished hint only retains an observer; completion still requires real join.
/// This never joins an OS thread on the caller.
pub(super) fn observe_with_context<T: Send + 'static>(
    slot: &mut Slot<T>,
    context: &mut Context<'_>,
) -> Result<()> {
    if slot.join.is_none() && slot.handle.as_ref().is_some_and(JoinHandle::is_finished) {
        retain_observer(slot)?;
    }
    if let Some(observer) = slot.observer.as_mut() {
        if let Poll::Ready(result) = Pin::new(observer).poll(context) {
            slot.observer = None;
            slot.observer_complete = true;
            slot.observer_failed = result.is_err();
        }
    }
    if slot.joined || !slot.observer_complete {
        return Ok(());
    }
    let owner = slot.join.as_ref().ok_or(UNAVAILABLE)?;
    if slot.original != Some(owner.original) || !owner.native_joined.load(Ordering::Acquire) {
        return Err(UNAVAILABLE.into());
    }
    let mut result = owner.result.try_lock().map_err(|_| UNAVAILABLE)?;
    let outcome = result.take().ok_or(UNAVAILABLE)?;
    slot.pending = Some(if slot.observer_failed {
        Err(UNAVAILABLE.into())
    } else {
        outcome
    });
    slot.joined = true;
    Ok(())
}

#[cfg(test)]
#[path = "native_activity_consent_join_tests.rs"]
mod tests;
#[cfg(test)]
pub(super) use tests::consent_join_regressions;
