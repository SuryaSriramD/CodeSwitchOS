//! Non-consuming observation of one existing runner. Exit plus pipe EOF is
//! process/output evidence only, never descendant containment or writer release.
use super::*;

pub struct RetainedProcessObservation {
    runner: NativeRunner,
    stopped: bool,
    uncertain: bool,
    io_ready: bool,
}
pub struct RetainedExitObservation<'a> {
    status: ExitStatus,
    output: &'a CapturedOutput,
}
impl RetainedExitObservation<'_> {
    pub fn status(&self) -> ExitStatus {
        self.status
    }
    pub fn stdout(&self) -> &[u8] {
        &self.output.stdout
    }
    pub fn stderr(&self) -> &[u8] {
        &self.output.stderr
    }
}
impl NativeRunner {
    /// Moves the actual child/pipes into the sole retained observer. There is
    /// no path, PID, serialized observation or old-result constructor.
    pub fn retain_observation(self) -> RetainedProcessObservation {
        RetainedProcessObservation {
            runner: self,
            stopped: false,
            uncertain: false,
            io_ready: true,
        }
    }
}
impl RetainedProcessObservation {
    /// Same fixed native process-group/held-cwd mechanics as NativeRunner. A
    /// failure after creation returns the actual child and pipes, already fenced.
    pub fn spawn_in_directory(
        spec: &CommandSpec,
        directory: BorrowedFd<'_>,
    ) -> Result<Self, (io::Error, Option<Box<Self>>)> {
        Self::spawn_with_setup(spec, directory, |runner| {
            if let Some(pipe) = runner.stdout.as_ref() {
                nonblocking(pipe)?;
            }
            if let Some(pipe) = runner.stderr.as_ref() {
                nonblocking(pipe)?;
            }
            runner.drain()
        })
    }
    fn spawn_with_setup(
        spec: &CommandSpec,
        directory: BorrowedFd<'_>,
        setup: impl FnOnce(&mut NativeRunner) -> io::Result<()>,
    ) -> Result<Self, (io::Error, Option<Box<Self>>)> {
        let before = |error| (error, None);
        if !spec.program.is_absolute() || !spec.cwd.is_absolute() || spec.max_output_bytes == 0 {
            return Err(before(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute program/cwd and bounded output required",
            )));
        }
        let directory = directory.try_clone_to_owned().map_err(before)?;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .env_clear()
            .envs(&spec.environment)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        let fd = directory.as_raw_fd();
        unsafe {
            command.pre_exec(move || {
                if libc::fchdir(fd) != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().map_err(before)?;
        drop(directory);
        let runner = NativeRunner {
            stdin: child.stdin.take(),
            stdout: child.stdout.take(),
            stderr: child.stderr.take(),
            child,
            output: CapturedOutput::default(),
            max_output_bytes: spec.max_output_bytes,
            reaped: false,
            stream: None,
        };
        Self::finish_setup(runner, setup)
    }
    fn finish_setup(
        mut runner: NativeRunner,
        setup: impl FnOnce(&mut NativeRunner) -> io::Result<()>,
    ) -> Result<Self, (io::Error, Option<Box<Self>>)> {
        let result = setup(&mut runner);
        let mut owner = runner.retain_observation();
        if let Err(error) = result {
            owner.uncertain = true;
            // Either original pipe may still be blocking. No later cleanup
            // path may drain them or reinterpret setup uncertainty as EOF.
            owner.io_ready = false;
            return Err((error, Some(Box::new(owner))));
        }
        Ok(owner)
    }
    pub fn observe(&mut self) -> io::Result<Option<RetainedExitObservation<'_>>> {
        if self.stopped
            || self.uncertain
            || !self.io_ready
            || self.runner.reaped
            || self.runner.stream.is_some()
        {
            return Err(io::Error::other("original process observation is fenced"));
        }
        let status = match self.runner.poll() {
            Ok(value) => value,
            Err(error) => {
                self.uncertain = true;
                return Err(error);
            }
        };
        if self.runner.output.discarded_bytes != 0 {
            self.uncertain = true;
            return Err(io::Error::other(
                "original process output exceeded its bound",
            ));
        }
        let Some(status) = status else {
            return Ok(None);
        };
        if self.runner.stdout.is_some() || self.runner.stderr.is_some() {
            return Ok(None);
        }
        Ok(Some(RetainedExitObservation {
            status,
            output: &self.runner.output,
        }))
    }
    /// Negative-only signal to the original unreaped group. The zombie leader
    /// continues to reserve its PID; this method neither reaps nor drops custody.
    /// After any external reaper/ECHILD observation it must never signal again.
    pub fn request_stop(&mut self) -> io::Result<()> {
        if self.stopped {
            return if self.uncertain {
                Err(io::Error::other("original stop outcome is uncertain"))
            } else {
                Ok(())
            };
        }
        self.stopped = true;
        if self.runner.reaped {
            self.uncertain = true;
            return Err(io::Error::other("original process was externally reaped"));
        }
        if let Err(error) = peek_exit(self.runner.child.id()) {
            self.uncertain = true;
            if error.raw_os_error() == Some(libc::ECHILD) {
                self.runner.reaped = true;
            }
            return Err(error);
        }
        if let Err(error) = signal_group(self.runner.child.id(), libc::SIGKILL) {
            self.uncertain = true;
            return Err(error);
        }
        Ok(())
    }
    /// Cleanup observation cannot restore the positive signature/output path.
    pub fn cleanup_exited(&mut self) -> io::Result<bool> {
        if !self.stopped {
            return Err(io::Error::other("cleanup was not requested"));
        }
        if !self.io_ready {
            return Err(io::Error::other("original pipe setup remains uncertain"));
        }
        if self.runner.reaped {
            return Err(io::Error::other(
                "original process ownership is unavailable",
            ));
        }
        match self.runner.poll() {
            Ok(status) => Ok(status.is_some()
                && self.runner.stdout.is_none()
                && self.runner.stderr.is_none()),
            Err(error) => {
                self.uncertain = true;
                Err(error)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;
    fn launch(script: &str, limit: usize) -> RetainedProcessObservation {
        NativeRunner::spawn(&CommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: "/".into(),
            environment: BTreeMap::new(),
            max_output_bytes: limit,
        })
        .unwrap()
        .retain_observation()
    }
    #[test]
    fn original_complete_output_is_borrowed_repeatedly_without_reap_or_new_child() {
        let mut owner = launch("printf exact; printf diagnostic >&2", 4096);
        let id = owner.runner.id();
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(value) = owner.observe().unwrap() {
                assert!(value.status().success());
                assert_eq!(value.stdout(), b"exact");
                assert_eq!(value.stderr(), b"diagnostic");
                break;
            }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(!owner.runner.reaped);
        assert_eq!(owner.runner.id(), id);
        assert_eq!(owner.observe().unwrap().unwrap().stdout(), b"exact");
    }
    #[test]
    fn stopped_and_truncated_originals_never_become_positive_observations() {
        let mut stopped = launch("sleep 2", 4096);
        stopped.request_stop().unwrap();
        assert!(stopped.observe().is_err());
        let mut excess = launch("printf tool-output", 1);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if excess.observe().is_err() {
                break;
            }
            assert!(Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(excess.observe().is_err());
        assert!(!excess.runner.reaped);
    }
    #[test]
    fn external_reaper_fences_the_original_pid_before_negative_signal() {
        let mut owner = launch("exit 0", 4096);
        owner.runner.child.wait().unwrap();
        assert!(owner.observe().is_err());
        assert!(owner.runner.reaped);
        assert!(owner.request_stop().is_err());
        assert!(owner.cleanup_exited().is_err());
    }
    #[test]
    fn post_spawn_setup_failure_retains_the_exact_original_child_fenced() {
        let spec = CommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "sleep 1".into()],
            cwd: "/".into(),
            environment: BTreeMap::new(),
            max_output_bytes: 4096,
        };
        let directory = std::fs::File::open("/").unwrap();
        let (_, owner) =
            match RetainedProcessObservation::spawn_with_setup(&spec, directory.as_fd(), |_| {
                Err(io::Error::other(
                    "fixture setup fault before pipe configuration",
                ))
            }) {
                Ok(_) => panic!("fault must be retained"),
                Err(value) => value,
            };
        let mut owner = owner.expect("actual original child remains");
        let id = owner.runner.id();
        let pipe = owner.runner.stdout.as_ref().unwrap();
        let flags = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(flags & libc::O_NONBLOCK, 0);
        assert!(!owner.io_ready);
        assert!(owner.observe().is_err());
        assert!(!owner.runner.reaped);
        owner.request_stop().unwrap();
        assert!(owner.cleanup_exited().is_err());
        assert_eq!(owner.runner.id(), id);
        assert!(!owner.runner.reaped);
    }
}
