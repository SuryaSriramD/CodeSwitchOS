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
            return self.classify_group_error(std::io::Error::last_os_error());
        }
        Ok(())
    }
    fn classify_group_error(&mut self, error: std::io::Error) -> std::io::Result<()> {
        // A missing group is not a lost original child. Still recheck its
        // allocation: any observed ECHILD remains a sticky refusal.
        let exited = self.original_exit()?;
        if error.raw_os_error() == Some(libc::ESRCH) {
            return Ok(());
        }
        // Darwin can report EPERM when a group's only members are zombies.
        // This is only a signal-error classification, never descendant
        // settlement, and never authority to signal an enumerated member PID.
        #[cfg(target_os = "macos")]
        if error.raw_os_error() == Some(libc::EPERM)
            && exited
            && group_has_no_live_members(self.child.id(), GROUP_MEMBERS)
            && self.original_exit()?
        {
            return Ok(());
        }
        #[cfg(not(target_os = "macos"))]
        let _ = exited;
        Err(error)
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

#[cfg(target_os = "macos")]
const GROUP_MEMBERS: usize = 65_536;
#[cfg(target_os = "macos")]
fn group_has_no_live_members(group: u32, capacity: usize) -> bool {
    // Same bounded SDK observation used by NativeRunner. Missing, truncated,
    // partial or live observations cannot turn EPERM into an accepted signal.
    // `capacity` is private; production always uses GROUP_MEMBERS, and the
    // actual truncation control uses a smaller bound without faking syscall data.
    if capacity == 0 || capacity > GROUP_MEMBERS {
        return false;
    }
    const PROC_PGRP_ONLY: u32 = 2;
    let mut members = vec![0i32; capacity];
    let bytes_capacity = (members.len() * std::mem::size_of::<i32>()) as i32;
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_PGRP_ONLY,
            group,
            members.as_mut_ptr().cast(),
            bytes_capacity,
        )
    };
    if bytes <= 0
        || bytes >= bytes_capacity
        || !(bytes as usize).is_multiple_of(std::mem::size_of::<i32>())
    {
        return false;
    }
    for pid in members
        .into_iter()
        .take(bytes as usize / std::mem::size_of::<i32>())
    {
        if pid <= 0 {
            return false;
        }
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let count = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                size,
            )
        };
        if count == size {
            // A raced/moved/foreign PID is not a complete observation of this
            // original group. No signal is ever sent using this enumeration.
            if info.pbi_pid != pid as u32
                || info.pbi_pgid != group
                || info.pbi_status != libc::SZOMB
            {
                return false;
            }
        } else if count > 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return false;
        }
    }
    true
}
