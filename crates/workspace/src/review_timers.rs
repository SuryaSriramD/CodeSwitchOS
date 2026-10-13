//! Actual cancellation-only review timers. A native outer worker may retain
//! their handles through its own completion. This is custody, never an effect
//! settlement or all-producer proof. Legacy unscoped callers keep their old
//! wake-on-drop behavior and do not gain a tracked-completion claim.
use crate::VolumeCancellation;
use std::{
    cell::RefCell,
    collections::BTreeMap,
    io,
    marker::PhantomData,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex, Weak,
    },
    thread::JoinHandle,
    time::Instant,
};

const MAX_TIMERS: usize = 64;
thread_local! {
    static CURRENT: RefCell<Option<Weak<NativeReviewTimers>>> = const { RefCell::new(None) };
}
fn unavailable() -> io::Error {
    io::Error::other("original review timer custody is unavailable")
}
#[derive(Default)]
struct State {
    entered: bool,
    closed: bool,
    next: u64,
    timers: BTreeMap<u64, Timer>,
}
struct Timer {
    handle: Option<JoinHandle<()>>,
    owner_dropped: bool,
    joining: bool,
    joined: Option<bool>,
}
/// Retained by the actual native task, without any task/ledger backlink.
pub struct NativeReviewTimers(Mutex<State>);
/// Same-thread instrumentation of the original fixed callback, not authority.
pub struct ReviewTimerScope {
    owner: Arc<NativeReviewTimers>,
    _thread: PhantomData<Rc<()>>,
}
impl NativeReviewTimers {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(State::default())))
    }
    pub fn enter(self: &Arc<Self>) -> io::Result<ReviewTimerScope> {
        CURRENT.with_borrow_mut(|current| {
            if current.is_some() {
                return Err(unavailable());
            }
            let mut state = self.0.lock().map_err(|_| unavailable())?;
            if state.entered || state.closed {
                return Err(unavailable());
            }
            state.entered = true;
            *current = Some(Arc::downgrade(self));
            Ok(ReviewTimerScope {
                owner: Arc::clone(self),
                _thread: PhantomData,
            })
        })
    }
    /// Call only after the original callback/thread has ended. Every join is
    /// outside this mutex; no Store, runtime or native ledger is accessed here.
    pub fn join_finished(&self) -> io::Result<bool> {
        loop {
            let next = {
                let mut state = self.0.lock().map_err(|_| unavailable())?;
                if !state.closed {
                    return Ok(false);
                }
                let Some((id, timer)) = state.timers.iter_mut().find(|(_, timer)| {
                    timer.owner_dropped
                        && timer.handle.as_ref().is_some_and(JoinHandle::is_finished)
                }) else {
                    return Ok(state
                        .timers
                        .values()
                        .all(|timer| timer.owner_dropped && timer.joined == Some(true)));
                };
                timer.joining = true;
                (*id, timer.handle.take().ok_or_else(unavailable)?)
            };
            let result = next.1.join().is_ok();
            let mut state = self.0.lock().map_err(|_| unavailable())?;
            let timer = state.timers.get_mut(&next.0).ok_or_else(unavailable)?;
            if !timer.joining || timer.handle.is_some() || timer.joined.is_some() {
                return Err(unavailable());
            }
            timer.joining = false;
            timer.joined = Some(result);
        }
    }
    /// Fixed outer cleanup after the original native worker has joined. This
    /// may block and belongs only on its retained blocking observer. The closed
    /// scope cannot accept new timers; missing or still-owned timers stay unknown.
    pub fn join_after_original(&self) -> io::Result<bool> {
        loop {
            let next = {
                let mut state = self.0.lock().map_err(|_| unavailable())?;
                if !state.closed {
                    return Ok(false);
                }
                let Some((id, timer)) = state.timers.iter_mut().find(|(_, timer)| {
                    timer.owner_dropped && timer.handle.is_some() && !timer.joining
                }) else {
                    return Ok(state.timers.values().all(|timer| {
                        timer.owner_dropped && !timer.joining && timer.joined == Some(true)
                    }));
                };
                timer.joining = true;
                (*id, timer.handle.take().ok_or_else(unavailable)?)
            };
            let outcome = next.1.join();
            {
                let mut state = self.0.lock().map_err(|_| unavailable())?;
                let timer = state.timers.get_mut(&next.0).ok_or_else(unavailable)?;
                if !timer.joining || timer.handle.is_some() || timer.joined.is_some() {
                    return Err(unavailable());
                }
                timer.joining = false;
                timer.joined = Some(outcome.is_ok());
            }
            // A panic payload can itself block or panic during destruction.
            // Preserve the actual join first and release the timer mutex.
            drop(outcome);
        }
    }
    #[cfg(test)]
    pub(crate) fn retained_timer_count(&self) -> usize {
        self.0.lock().unwrap().timers.len()
    }
    fn reserve(&self) -> io::Result<u64> {
        let mut state = self.0.lock().map_err(|_| unavailable())?;
        if !state.entered || state.closed || state.timers.len() >= MAX_TIMERS {
            return Err(unavailable());
        }
        let id = state.next.checked_add(1).ok_or_else(unavailable)?;
        state.next = id;
        state.timers.insert(
            id,
            Timer {
                handle: None,
                owner_dropped: false,
                joining: false,
                joined: None,
            },
        );
        Ok(id)
    }
}
impl Drop for ReviewTimerScope {
    fn drop(&mut self) {
        CURRENT.with_borrow_mut(|current| {
            if current
                .as_ref()
                .is_some_and(|old| old.ptr_eq(&Arc::downgrade(&self.owner)))
            {
                *current = None;
            }
        });
        if let Ok(mut state) = self.owner.0.lock() {
            state.closed = true;
        }
    }
}
/// Its sole worker waits until the fixed deadline or original wake disconnect,
/// then may only set the supplied original cancellation atomics.
pub struct ReviewDeadline {
    wake: Option<mpsc::SyncSender<()>>,
    tracked: Option<(Arc<NativeReviewTimers>, u64)>,
    legacy: Option<JoinHandle<()>>,
}
impl ReviewDeadline {
    pub fn new(
        end: Instant,
        stop: VolumeCancellation,
        requested: Option<Arc<AtomicBool>>,
    ) -> io::Result<Self> {
        let tracked = CURRENT
            .with_borrow(|current| {
                current
                    .as_ref()
                    .map(|owner| owner.upgrade().ok_or_else(unavailable))
            })
            .transpose()?;
        let tracked = tracked
            .map(|owner| owner.reserve().map(|id| (owner, id)))
            .transpose()?;
        let (wake, wait) = mpsc::sync_channel(0);
        let (start, ready) = mpsc::sync_channel(1);
        let handle = std::thread::Builder::new()
            .name("native-review-deadline".into())
            .spawn(move || {
                if ready.recv().is_err() {
                    return;
                }
                if matches!(
                    wait.recv_timeout(end.saturating_duration_since(Instant::now())),
                    Err(mpsc::RecvTimeoutError::Timeout)
                ) {
                    if let Some(requested) = requested {
                        requested.store(true, Ordering::Release);
                    }
                    stop.cancel();
                }
            })?;
        let legacy = if let Some((owner, id)) = &tracked {
            // Even poison after spawn retains the actual handle, but never
            // releases the timer. The lost slot remains an unknown observation.
            let mut state = match owner.0.lock() {
                Ok(state) => state,
                Err(poisoned) => {
                    if let Some(timer) = poisoned.into_inner().timers.get_mut(id) {
                        timer.handle = Some(handle);
                    }
                    return Err(unavailable());
                }
            };
            let timer = state.timers.get_mut(id).ok_or_else(unavailable)?;
            if timer.handle.is_some() {
                return Err(unavailable());
            }
            timer.handle = Some(handle);
            None
        } else {
            Some(handle)
        };
        start.send(()).map_err(|_| unavailable())?;
        Ok(Self {
            wake: Some(wake),
            tracked,
            legacy,
        })
    }
}
impl Drop for ReviewDeadline {
    fn drop(&mut self) {
        self.wake.take();
        if let Some((owner, id)) = &self.tracked {
            if let Ok(mut state) = owner.0.lock() {
                if let Some(timer) = state.timers.get_mut(id) {
                    timer.owner_dropped = true;
                }
            }
        }
        // No join on an inner native/Store stack. The tracked outer task retains
        // its actual handle; an unscoped legacy call makes no custody claim.
        self.legacy.take();
    }
}

#[cfg(test)]
#[path = "review_timers_tests.rs"]
mod tests;
