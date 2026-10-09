//! Negative launch evidence for a fixed, synchronous native call graph only.
//! This is not process settlement, a global census or permission to execute.
//! GitEngine's single command launcher increments before every spawn attempt;
//! nested observations and unwinding never restore the counter.
use std::{cell::Cell, marker::PhantomData, rc::Rc};

thread_local! {
    static ATTEMPTS: Cell<Option<u64>> = const { Cell::new(Some(0)) };
}

/// Must be created on the original callback thread before any working-copy or
/// Git validation. It cannot follow work handed to another thread.
pub struct GitLaunchObservation {
    before: Option<u64>,
    _thread: PhantomData<Rc<()>>,
}
/// Unforgeable, non-Clone, non-Send evidence of no GitEngine spawn attempts in
/// that one synchronous interval. It says nothing about other launchers/tasks.
pub struct NoGitLaunches {
    _thread: PhantomData<Rc<()>>,
}

impl GitLaunchObservation {
    pub fn begin() -> Self {
        Self {
            before: ATTEMPTS.with(Cell::get),
            _thread: PhantomData,
        }
    }
    pub fn finish(self) -> Option<NoGitLaunches> {
        (self.before.is_some() && ATTEMPTS.with(Cell::get) == self.before).then_some(
            NoGitLaunches {
                _thread: PhantomData,
            },
        )
    }
}

pub(super) fn note_attempt() {
    ATTEMPTS.with(|attempts| attempts.set(increment(attempts.get())));
}
fn increment(previous: Option<u64>) -> Option<u64> {
    previous.and_then(|n| n.checked_add(1))
}

#[cfg(test)]
#[path = "source_control_launch_observation_tests.rs"]
mod tests;
