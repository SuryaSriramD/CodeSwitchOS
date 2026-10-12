//! Retained native join observers. Status never waits for OS/TLS teardown,
//! and an actual join result alone never releases broker resource custody.
use super::*;
use std::{
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
};
pub(super) struct StarterJoin {
    original: Mutex<Option<JoinHandle<Result<()>>>>,
    outcome: AtomicU8,
}
impl StarterJoin {
    fn join(&self) {
        let original = match self.original.lock() {
            Ok(mut held) => held.take(),
            Err(_) => return,
        };
        if let Some(original) = original {
            let result = original.join();
            self.outcome.store(
                if matches!(&result, Ok(Ok(()))) { 1 } else { 2 },
                Ordering::Release,
            );
            drop(result);
        }
    }
}
pub(super) fn observe(owner: &mut Owner) -> Result<bool> {
    if owner.starter_join.is_none() && owner.starter.as_ref().is_some_and(JoinHandle::is_finished) {
        if owner.starter_joined || owner.starter_observer.is_some() {
            return Err(UNAVAILABLE.into());
        }
        let original = Arc::new(StarterJoin {
            original: Mutex::new(Some(owner.starter.take().ok_or(UNAVAILABLE)?)),
            outcome: AtomicU8::new(0),
        });
        owner.starter_join = Some(Arc::clone(&original));
        owner.starter_observer = Some(tauri::async_runtime::spawn_blocking(move || {
            original.join()
        }));
    }
    if owner.sdk_join.is_none()
        && owner
            .worker
            .as_ref()
            .is_some_and(NativeBrokerWorker::finished)
    {
        if owner.sdk_joined || owner.sdk_observer.is_some() {
            return Err(UNAVAILABLE.into());
        }
        let original = owner
            .worker
            .as_mut()
            .ok_or(UNAVAILABLE)?
            .take_finished_join()
            .map_err(|_| UNAVAILABLE)?;
        owner.sdk_join = Some(Arc::clone(&original));
        owner.sdk_observer = Some(tauri::async_runtime::spawn_blocking(move || {
            original.join()
        }));
    }
    let mut recovery = owner.sdk_joined;
    if let Some(observer) = owner.starter_observer.as_mut() {
        let mut context = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
            owner.starter_observer = None;
            let outcome = owner
                .starter_join
                .as_ref()
                .ok_or(UNAVAILABLE)?
                .outcome
                .load(Ordering::Acquire);
            recovery |= result.is_err() || outcome != 1;
            owner.starter_joined = matches!(outcome, 1 | 2);
        }
    }
    if let Some(observer) = owner.sdk_observer.as_mut() {
        let mut context = Context::from_waker(Waker::noop());
        if let Poll::Ready(result) = Pin::new(observer).poll(&mut context) {
            owner.sdk_observer = None;
            let outcome = owner.sdk_join.as_ref().ok_or(UNAVAILABLE)?.outcome();
            recovery |= result.is_err() || outcome != Some(true);
            owner.sdk_joined = outcome.is_some();
            recovery |= owner.sdk_joined;
        }
    }
    // Missing/poisoned native outcome keeps its owner and never reschedules.
    Ok(recovery)
}
#[cfg(test)]
#[path = "native_activity_external_broker_join_tests.rs"]
mod tests;
