//! Borrowed negative cleanup keeps the original runner after any I/O error.
//! The existing consuming APIs retain their behavior through finish_retained.
use super::*;

impl NativeRunner {
    pub(crate) fn stop_retained_with_stream(
        &mut self,
        grace: Duration,
        sink: &mut dyn FnMut(OutputChunk) -> io::Result<()>,
    ) -> io::Result<ProcessOutcome> {
        match self.terminate(grace, Some(&mut *sink)) {
            Ok(()) => self.finish_retained(true, false, Some(sink)),
            Err(first) => {
                // The old consuming path's Drop still attempted final cleanup
                // after a grace/read error. Retain that negative attempt through
                // the same original-child fence, without consuming this owner
                // or replacing the first error with an apparently clean result.
                // Sticky ECHILD refuses before any further signal.
                let _ = self.finish_retained(true, false, Some(sink));
                Err(first)
            }
        }
    }
}

#[cfg(test)]
#[path = "runner_retained_cleanup_tests.rs"]
mod tests;
