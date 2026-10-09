//! Negative cleanup authority comes only from the retained unreaped child.
//! Exit/EOF does not prove descendant settlement. A concurrent foreign reaper
//! between observation and signal is not atomically excluded by this primitive.
use super::*;
use std::process::ExitStatus;

pub(super) struct OwnedChild {
    pub(super) child: Child,
    reaped: bool,
}
impl OwnedChild {
    pub(super) fn new(child: Child) -> Self {
        Self {
            child,
            reaped: false,
        }
    }
    pub(super) fn original_exit(&mut self) -> std::io::Result<bool> {
        if self.reaped {
            return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
        }
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::waitid(
                libc::P_PID,
                self.child.id(),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        } < 0
        {
            let error = std::io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::ECHILD) {
                self.reaped = true;
            }
            return Err(error);
        }
        Ok(info.si_signo != 0)
    }
    pub(super) fn signal_group(&mut self) -> std::io::Result<()> {
        self.original_exit()?;
        #[cfg(test)]
        signal_observer::attempt();
        if unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL) } < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    }
    fn signal_leader(&mut self) -> std::io::Result<()> {
        self.original_exit()?;
        #[cfg(test)]
        signal_observer::attempt();
        self.child.kill()
    }
    pub(super) fn reap(&mut self) -> std::io::Result<ExitStatus> {
        if self.reaped {
            return Err(std::io::Error::from_raw_os_error(libc::ECHILD));
        }
        match self.child.wait() {
            Ok(status) => {
                self.reaped = true;
                Ok(status)
            }
            Err(error) => {
                if error.raw_os_error() == Some(libc::ECHILD) {
                    self.reaped = true;
                }
                Err(error)
            }
        }
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        // Each numeric signal performs its own retained-original check.
        let _ = self.signal_group();
        let _ = self.signal_leader();
        if self.original_exit().is_ok() {
            let _ = self.reap();
        }
    }
}
#[cfg(test)]
mod signal_observer {
    use std::cell::Cell;
    thread_local! { static ATTEMPTS: Cell<usize> = const { Cell::new(0) }; }
    pub(super) fn attempt() {
        ATTEMPTS.with(|v| v.set(v.get() + 1));
    }
    pub(super) fn count() -> usize {
        ATTEMPTS.with(Cell::get)
    }
}
#[cfg(test)]
#[path = "source_control_process_owner_tests.rs"]
mod tests;
