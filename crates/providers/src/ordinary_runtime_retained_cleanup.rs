//! Original negative cleanup does not consume physical process custody.
use super::*;

impl OrdinaryRuntimeOwner {
    /// Stop only this retained process, preserving its owner on success or
    /// error. Input is irreversibly fenced before cleanup; this grants no new
    /// admission, restart, provider acknowledgment or descendant settlement.
    /// The caller retains the one original result/uncertainty and decides when
    /// its enclosing owner may be destroyed under its separate lifetime rules.
    pub fn stop_retained_with_stream(
        &mut self,
        grace: Duration,
        sink: &mut impl FnMut(OutputChunk) -> io::Result<()>,
    ) -> io::Result<ProcessOutcome> {
        self.close_stdin();
        self.runner.stop_retained_with_stream(grace, sink)
    }
}

#[cfg(test)]
#[path = "ordinary_runtime_retained_cleanup_tests.rs"]
mod tests;
