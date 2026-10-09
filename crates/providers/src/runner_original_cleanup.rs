//! Negative cleanup must retain the original child anchor. A known or newly
//! observed ECHILD is sticky; a PID, pipe, cached status or new process cannot
//! reopen it. This adds no descendant-settlement or atomic foreign-reaper proof.
use super::*;

impl NativeRunner {
    pub(super) fn original_exit(&mut self) -> io::Result<Option<ExitStatus>> {
        if self.reaped {
            return Err(io::Error::from_raw_os_error(libc::ECHILD));
        }
        match peek_exit(self.child.id()) {
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                self.reaped = true;
                Err(error)
            }
            observed => observed,
        }
    }
    pub(super) fn signal_original_group(&mut self, signal: i32) -> io::Result<()> {
        // Running and unreaped-zombie originals both retain the group anchor.
        // This read never creates authority from a numeric process identifier.
        self.original_exit()?;
        signal_group(self.child.id(), signal)
    }
    pub(super) fn cleanup_original_on_drop(&mut self) {
        if self.original_exit().is_err() {
            return;
        }
        let _ = self.signal_original_group(libc::SIGKILL);
        // Preserve the existing leader fallback, but never invoke it after a
        // group attempt discovers that the original child was externally reaped.
        if self.original_exit().is_err() {
            return;
        }
        #[cfg(test)]
        record_signal_attempt();
        let _ = self.child.kill();
        if self.child.wait().is_ok() {
            self.reaped = true;
        }
    }
}

#[cfg(test)]
thread_local! { static SIGNAL_ATTEMPTS: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) }; }
/// Test-only observation at the actual group and leader syscall boundaries.
/// It cannot suppress, replace, or authorize any production signal.
#[cfg(test)]
pub(crate) fn record_signal_attempt() {
    SIGNAL_ATTEMPTS.with(|value| {
        if let Some(count) = value.get() {
            value.set(Some(count.checked_add(1).expect("fixture signal count")));
        }
    });
}
#[cfg(test)]
pub(crate) struct SignalAttempts;
#[cfg(test)]
impl SignalAttempts {
    pub(crate) fn begin() -> Self {
        SIGNAL_ATTEMPTS.with(|value| assert!(value.replace(Some(0)).is_none()));
        Self
    }
    pub(crate) fn count(&self) -> usize {
        SIGNAL_ATTEMPTS.with(|value| value.get().expect("original observer"))
    }
}
#[cfg(test)]
impl Drop for SignalAttempts {
    fn drop(&mut self) {
        SIGNAL_ATTEMPTS.with(|value| value.set(None));
    }
}

#[cfg(test)]
#[path = "runner_original_cleanup_tests.rs"]
mod tests;
