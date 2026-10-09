//! Read-only joining of original release workers. No returned metadata settles
//! child processes, retires activity or grants installation/backup permission.
use super::*;

pub(super) struct Observation {
    pub attempted: bool,
    pub present: bool,
    pub joined: bool,
    pub failed: bool,
}
fn snapshot(state: &ThreadState) -> Observation {
    Observation {
        attempted: state.attempted,
        present: state.original.is_some(),
        joined: state.joined && !state.joining,
        failed: state.failed,
    }
}
pub(super) fn observe(thread: &Mutex<ThreadState>) -> Result<Observation> {
    let original = {
        let mut state = thread.lock().map_err(|_| UNAVAILABLE)?;
        if state.joining
            || state
                .original
                .as_ref()
                .is_none_or(|handle| !handle.is_finished())
        {
            return Ok(snapshot(&state));
        }
        if !state.attempted || state.joined {
            return Err(UNAVAILABLE.into());
        }
        state.joining = true;
        state.original.take().ok_or(UNAVAILABLE)?
    };
    // is_finished can precede TLS destruction. Neither this mutex nor any
    // caller broker/Store/activity/runtime lock may span the actual join.
    let joined = original.join().is_ok();
    let mut state = thread.lock().map_err(|_| UNAVAILABLE)?;
    if !state.attempted || !state.joining || state.joined || state.original.is_some() {
        state.failed = true;
        return Err(UNAVAILABLE.into());
    }
    state.joined = true;
    state.joining = false;
    state.failed |= !joined;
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
