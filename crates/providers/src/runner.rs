//! Bounded local process lifecycle for probes and subsequent qualified execution.
//!
//! A Unix process group cleans up cooperating descendants. It is NOT a sandbox:
//! a descendant that calls setsid can escape it. Native execution must remain
//! disabled until the separate containment/parent-death gate is qualified.
use std::{
    collections::{BTreeMap, VecDeque},
    ffi::OsString,
    io::{self, Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::process::{CommandExt, ExitStatusExt},
    },
    path::PathBuf,
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    /// Environment is cleared first; never implicitly inherit credential variables.
    pub environment: BTreeMap<OsString, OsString>,
    pub max_output_bytes: usize,
}

#[derive(Debug, Default)]
pub struct CapturedOutput {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub discarded_bytes: u64,
    /// False when bytes were discarded or a pipe remained open past cleanup
    /// (for example, an escaped descendant held it).
    pub capture_complete: bool,
}

#[derive(Debug)]
pub struct ProcessOutcome {
    pub status: ExitStatus,
    pub output: CapturedOutput,
    pub cancelled: bool,
    pub timed_out: bool,
    pub stream: Option<StreamSummary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStream {
    Stdout,
    Stderr,
}

#[derive(Debug)]
pub struct OutputChunk {
    pub stream: ProcessStream,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct StreamSummary {
    pub stdout_bytes: u64,
    pub stderr_bytes: u64,
    /// Every read byte was offered to the sink successfully and both output
    /// pipes reached EOF. This says nothing about provider acknowledgment.
    pub complete: bool,
}

#[derive(Default)]
struct StreamCapture {
    chunks: VecDeque<OutputChunk>,
    queued_bytes: usize,
    stdout_bytes: u64,
    stderr_bytes: u64,
    delivery_failed: bool,
}

const STREAM_QUEUE_BYTES: usize = 256 * 1024;
const STREAM_QUEUE_CHUNKS: usize = 64;

pub struct NativeRunner {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    stderr: Option<ChildStderr>,
    output: CapturedOutput,
    max_output_bytes: usize,
    reaped: bool,
    stream: Option<StreamCapture>,
}

impl NativeRunner {
    pub fn spawn(spec: &CommandSpec) -> io::Result<Self> {
        Self::spawn_internal(spec, false, false, None)
    }

    pub(crate) fn spawn_private_stdio(spec: &CommandSpec) -> io::Result<Self> {
        Self::spawn_internal(spec, true, false, None)
    }

    /// Production watchdog transport. This does not admit execution or qualify
    /// a sandbox. The caller must drain chunks and service writes/cancellation.
    pub fn spawn_duplex(spec: &CommandSpec) -> io::Result<Self> {
        Self::spawn_internal(spec, true, true, None)
    }

    /// Use the already held directory as the actual cwd. `spec.cwd` remains
    /// provenance; callers verify its identity before this operation. This does
    /// not confine absolute paths, descendants, network or provider tools.
    pub fn spawn_in_directory(spec: &CommandSpec, directory: BorrowedFd<'_>) -> io::Result<Self> {
        Self::spawn_internal(spec, false, false, Some(directory))
    }

    pub fn spawn_duplex_in_directory(
        spec: &CommandSpec,
        directory: BorrowedFd<'_>,
    ) -> io::Result<Self> {
        Self::spawn_internal(spec, true, true, Some(directory))
    }

    fn spawn_internal(
        spec: &CommandSpec,
        piped_stdin: bool,
        streaming: bool,
        directory: Option<BorrowedFd<'_>>,
    ) -> io::Result<Self> {
        if !spec.program.is_absolute() || !spec.cwd.is_absolute() || spec.max_output_bytes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "absolute program/cwd and nonzero output bound required",
            ));
        }
        // A CLOEXEC duplicate belongs only to this spawn. The callback uses
        // async-signal-safe fchdir; no process-global cwd or parent flags change.
        let directory = directory.map(|fd| fd.try_clone_to_owned()).transpose()?;
        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .env_clear()
            .envs(&spec.environment)
            .stdin(if piped_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0);
        if let Some(directory) = directory.as_ref() {
            let fd = directory.as_raw_fd();
            unsafe {
                command.pre_exec(move || {
                    if libc::fchdir(fd) != 0 {
                        return Err(io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        } else {
            command.current_dir(&spec.cwd);
        }
        let mut child = command.spawn()?;
        drop(directory);
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let stdin = child.stdin.take();
        let mut runner = Self {
            child,
            stdin,
            stdout,
            stderr,
            output: CapturedOutput::default(),
            max_output_bytes: spec.max_output_bytes,
            reaped: false,
            stream: streaming.then(StreamCapture::default),
        };
        if let Some(pipe) = runner.stdout.as_ref() {
            nonblocking(pipe)?;
        }
        if let Some(pipe) = runner.stderr.as_ref() {
            nonblocking(pipe)?;
        }
        if let Some(pipe) = runner.stdin.as_ref() {
            nonblocking(pipe)?;
        }
        // Keep all cleanup in Drop, including failure to configure either pipe.
        runner.drain()?;
        Ok(runner)
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Read-only liveness of this original child, without reaping or draining.
    /// WNOWAIT preserves its numeric identity; external reaping refuses rather
    /// than adopting any subsequently recycled process. No signaling authority.
    pub(crate) fn verify_unreaped_running(&mut self) -> io::Result<()> {
        if self.reaped {
            return Err(io::Error::other("Original child is no longer running"));
        }
        match peek_exit(self.child.id()) {
            Ok(None) => Ok(()),
            Ok(Some(_)) => Err(io::Error::other("Original child is no longer running")),
            Err(error) => {
                if error.raw_os_error() == Some(libc::ECHILD) {
                    // Match poll(): a foreign reaper invalidates later numeric
                    // signaling, including Drop cleanup.
                    self.reaped = true;
                }
                Err(error)
            }
        }
    }

    /// One nonblocking OS write only. WouldBlock and partial writes leave the
    /// byte offset with the caller; this function never waits on the child.
    pub fn try_write_stdin(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() || bytes.len() > 16 * 1024 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.stdin
            .as_mut()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .write(bytes)
    }

    pub fn close_stdin(&mut self) {
        self.stdin.take();
    }

    pub fn take_stream_chunks(&mut self) -> VecDeque<OutputChunk> {
        let Some(stream) = self.stream.as_mut() else {
            return VecDeque::new();
        };
        stream.queued_bytes = 0;
        std::mem::take(&mut stream.chunks)
    }

    /// Pump remaining output during termination grace and final pipe cleanup.
    /// Sinks must do bounded synchronous work; the deadline is checked between
    /// chunks. A first error fences later callbacks while physical cleanup
    /// continues, and makes stream completeness false.
    pub fn stop_with_stream(
        mut self,
        grace: Duration,
        sink: &mut dyn FnMut(OutputChunk) -> io::Result<()>,
    ) -> io::Result<ProcessOutcome> {
        self.terminate(grace, Some(&mut *sink))?;
        self.finish(true, false, Some(sink))
    }

    pub fn finish_exited_with_stream(
        mut self,
        sink: &mut dyn FnMut(OutputChunk) -> io::Result<()>,
    ) -> io::Result<ProcessOutcome> {
        if self.poll()?.is_none() {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        self.finish(false, false, Some(sink))
    }

    /// Crate-private, bounded writes for the allowlisted status protocol. On a
    /// partial-write error the caller must close the session, never reuse it.
    pub(crate) fn write_private_stdin(
        &mut self,
        bytes: &[u8],
        timeout: Duration,
    ) -> io::Result<()> {
        if bytes.len() > 65_536 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "control frame exceeds limit",
            ));
        }
        let deadline = Instant::now() + timeout;
        let mut offset = 0;
        while offset < bytes.len() {
            let pipe = self.stdin.as_mut().ok_or_else(|| {
                io::Error::new(io::ErrorKind::BrokenPipe, "private stdin is closed")
            })?;
            match pipe.write(&bytes[offset..]) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "private stdin closed",
                    ))
                }
                Ok(count) => offset += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    self.drain()?;
                    thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub(crate) fn close_private_stdin(&mut self) {
        self.stdin.take();
    }

    pub(crate) fn take_private_output(&mut self) -> CapturedOutput {
        std::mem::take(&mut self.output)
    }

    pub(crate) fn stdout_closed(&self) -> bool {
        self.stdout.is_none()
    }

    pub fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        self.drain()?;
        match peek_exit(self.child.id()) {
            Err(error) if error.raw_os_error() == Some(libc::ECHILD) => {
                // An external SIGCHLD reaper violated runner ownership. Never
                // signal this numeric PID again because it may have recycled.
                self.reaped = true;
                Err(error)
            }
            result => result,
        }
    }

    /// Wait up to the deadline. Timeout kills this process group and returns an
    /// explicit timed_out outcome; it must never be reported as successful work.
    pub fn wait(mut self, timeout: Duration) -> io::Result<ProcessOutcome> {
        let deadline = Instant::now() + timeout;
        loop {
            if self.poll()?.is_some() {
                return self.finish(false, false, None);
            }
            if Instant::now() >= deadline {
                self.terminate(Duration::from_millis(100), None)?;
                return self.finish(true, true, None);
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn stop(mut self, grace: Duration) -> io::Result<ProcessOutcome> {
        self.terminate(grace, None)?;
        self.finish(true, false, None)
    }

    fn terminate(
        &mut self,
        grace: Duration,
        mut sink: Option<&mut dyn FnMut(OutputChunk) -> io::Result<()>>,
    ) -> io::Result<()> {
        signal_group(self.child.id(), libc::SIGTERM)?;
        let deadline = Instant::now() + grace;
        loop {
            if Instant::now() >= deadline {
                break;
            }
            let exited = self.poll()?.is_some();
            // A terminating child can still be writing its final evidence.
            // Empty the bounded queue during grace so our own backpressure
            // does not prevent its exit and force SIGKILL before its tail.
            self.deliver_stream(deadline, &mut sink);
            if exited {
                break;
            }
            thread::sleep(
                Duration::from_millis(5).min(deadline.saturating_duration_since(Instant::now())),
            );
        }
        // Do not kill/reap here. finish() first cleans the whole group while its
        // original leader PID remains allocated, even if already a zombie.
        Ok(())
    }

    fn deliver_stream(
        &mut self,
        deadline: Instant,
        sink: &mut Option<&mut dyn FnMut(OutputChunk) -> io::Result<()>>,
    ) {
        // Sinks must perform bounded work. A synchronous callback cannot be
        // preempted, but no later callback may extend this cleanup phase after
        // its original deadline, or accept more evidence after a first error.
        while Instant::now() < deadline {
            let Some(stream) = self.stream.as_mut() else {
                break;
            };
            let Some(chunk) = stream.chunks.pop_front() else {
                break;
            };
            stream.queued_bytes -= chunk.bytes.len();
            if !stream.delivery_failed && sink.as_mut().is_none_or(|sink| sink(chunk).is_err()) {
                stream.delivery_failed = true;
            }
        }
    }

    fn finish(
        mut self,
        cancelled: bool,
        timed_out: bool,
        mut sink: Option<&mut dyn FnMut(OutputChunk) -> io::Result<()>>,
    ) -> io::Result<ProcessOutcome> {
        signal_group(self.child.id(), libc::SIGKILL)?;
        let status = self.child.wait()?;
        self.reaped = true;
        let deadline = Instant::now() + Duration::from_millis(250);
        loop {
            self.drain()?;
            self.deliver_stream(deadline, &mut sink);
            if self.stdout.is_none()
                && self.stderr.is_none()
                && self
                    .stream
                    .as_ref()
                    .is_none_or(|stream| stream.chunks.is_empty())
            {
                self.output.capture_complete = self.output.discarded_bytes == 0;
                break;
            }
            if Instant::now() >= deadline {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        Ok(ProcessOutcome {
            status,
            output: std::mem::take(&mut self.output),
            cancelled,
            timed_out,
            stream: self.stream.take().map(|stream| StreamSummary {
                stdout_bytes: stream.stdout_bytes,
                stderr_bytes: stream.stderr_bytes,
                complete: !stream.delivery_failed
                    && stream.chunks.is_empty()
                    && self.stdout.is_none()
                    && self.stderr.is_none(),
            }),
        })
    }

    fn drain(&mut self) -> io::Result<()> {
        drain_pipe(
            &mut self.stdout,
            &mut self.output.stdout,
            self.max_output_bytes,
            self.output.stderr.len(),
            &mut self.output.discarded_bytes,
            &mut self.stream,
            ProcessStream::Stdout,
        )?;
        drain_pipe(
            &mut self.stderr,
            &mut self.output.stderr,
            self.max_output_bytes,
            self.output.stdout.len(),
            &mut self.output.discarded_bytes,
            &mut self.stream,
            ProcessStream::Stderr,
        )
    }
}

impl Drop for NativeRunner {
    fn drop(&mut self) {
        if !self.reaped {
            let _ = signal_group(self.child.id(), libc::SIGKILL);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// Observe exit without reaping. A zombie still reserves its PID, preventing a
/// later kill(-pgid) from accidentally addressing a recycled process group.
fn peek_exit(id: u32) -> io::Result<Option<ExitStatus>> {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let flags = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
    let result = loop {
        let result = unsafe { libc::waitid(libc::P_PID, id as libc::id_t, &mut info, flags) };
        if result == -1 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
            continue;
        }
        break result;
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    if info.si_signo == 0 {
        return Ok(None);
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    let status = unsafe { info.si_status() };
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    let status = info.si_status;
    let raw = match info.si_code {
        libc::CLD_EXITED => status << 8,
        libc::CLD_KILLED => status,
        libc::CLD_DUMPED => status | 0x80,
        _ => return Err(io::Error::other("unexpected non-exit child status")),
    };
    Ok(Some(ExitStatus::from_raw(raw)))
}

fn signal_group(id: u32, signal: i32) -> io::Result<()> {
    // Each child becomes a new process-group leader atomically at spawn. The
    // negative PID addresses only that group's members, never the caller's group.
    let result = unsafe { libc::kill(-(id as i32), signal) };
    if result == -1 {
        let error = io::Error::last_os_error();
        // Darwin reports EPERM for groups whose only members are zombies.
        // Keep the unreaped leader anchor; tolerate this only after inspecting
        // the entire group and finding no live or uninspectable members.
        #[cfg(target_os = "macos")]
        if error.raw_os_error() == Some(libc::EPERM) && group_has_no_live_members(id) {
            return Ok(());
        }
        if error.raw_os_error() != Some(libc::ESRCH) {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn group_has_no_live_members(group_id: u32) -> bool {
    // PROC_PGRP_ONLY = 2 in the macOS SDK's sys/proc_info.h. Refuse a possibly
    // truncated inventory; ambiguity must not convert a signal failure to success.
    const PROC_PGRP_ONLY: u32 = 2;
    let mut members = vec![0i32; 65_536];
    let capacity = (members.len() * std::mem::size_of::<i32>()) as i32;
    let bytes = unsafe {
        libc::proc_listpids(
            PROC_PGRP_ONLY,
            group_id,
            members.as_mut_ptr().cast(),
            capacity,
        )
    };
    if bytes <= 0 || bytes >= capacity || bytes as usize % std::mem::size_of::<i32>() != 0 {
        return false;
    }
    for pid in members
        .into_iter()
        .take(bytes as usize / std::mem::size_of::<i32>())
    {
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
            if info.pbi_status != libc::SZOMB {
                return false;
            }
        } else if count > 0 || io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH) {
            return false;
        }
    }
    true
}

fn nonblocking(pipe: &impl AsRawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_GETFL) };
    if flags == -1 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn drain_pipe<R: Read>(
    pipe: &mut Option<R>,
    captured: &mut Vec<u8>,
    maximum: usize,
    other_bytes: usize,
    discarded: &mut u64,
    streaming: &mut Option<StreamCapture>,
    kind: ProcessStream,
) -> io::Result<()> {
    let Some(reader) = pipe.as_mut() else {
        return Ok(());
    };
    let mut buffer = [0u8; 8192];
    // Bound work per poll so a noisy child cannot starve cancellation.
    for _ in 0..16 {
        let available = streaming.as_ref().map_or(buffer.len(), |stream| {
            if stream.chunks.len() >= STREAM_QUEUE_CHUNKS {
                0
            } else {
                STREAM_QUEUE_BYTES
                    .saturating_sub(stream.queued_bytes)
                    .min(buffer.len())
            }
        });
        if available == 0 {
            break;
        }
        match reader.read(&mut buffer[..available]) {
            Ok(0) => {
                *pipe = None;
                break;
            }
            Ok(count) => {
                if let Some(stream) = streaming {
                    let total = match kind {
                        ProcessStream::Stdout => &mut stream.stdout_bytes,
                        ProcessStream::Stderr => &mut stream.stderr_bytes,
                    };
                    *total = total
                        .checked_add(count as u64)
                        .ok_or(io::ErrorKind::InvalidData)?;
                    stream.queued_bytes += count;
                    stream.chunks.push_back(OutputChunk {
                        stream: kind,
                        bytes: buffer[..count].to_vec(),
                    });
                }
                let keep = count.min(maximum.saturating_sub(captured.len() + other_bytes));
                captured.extend_from_slice(&buffer[..keep]);
                *discarded = discarded.saturating_add((count - keep) as u64);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "runner_stream_tests.rs"]
mod stream_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn shell(script: &str, cwd: &std::path::Path) -> CommandSpec {
        CommandSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            cwd: cwd.into(),
            environment: BTreeMap::new(),
            max_output_bytes: 1024,
        }
    }

    #[test]
    fn anchored_spawn_uses_held_object_after_its_path_is_replaced() {
        use std::os::fd::AsFd;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("workspace");
        let moved = temp.path().join("original");
        std::fs::create_dir(&root).unwrap();
        let directory = std::fs::File::open(&root).unwrap();
        let parent_cwd = std::env::current_dir().unwrap();
        // Model a rename between the core/helper's final path verification and
        // the actual exec. The child must never select the replacement object.
        std::fs::rename(&root, &moved).unwrap();
        std::fs::create_dir(&root).unwrap();
        let outcome = NativeRunner::spawn_in_directory(
            &shell("printf anchored > result", &root),
            directory.as_fd(),
        )
        .unwrap()
        .wait(Duration::from_secs(2))
        .unwrap();
        assert!(outcome.status.success());
        assert_eq!(std::fs::read(moved.join("result")).unwrap(), b"anchored");
        assert!(!root.join("result").exists());
        assert_eq!(std::env::current_dir().unwrap(), parent_cwd);
    }

    #[test]
    fn anchored_spawn_rejects_a_nondirectory_descriptor() {
        use std::os::fd::AsFd;
        let temp = tempfile::tempdir().unwrap();
        let file = std::fs::File::create(temp.path().join("file")).unwrap();
        assert!(NativeRunner::spawn_in_directory(
            &shell("printf unexpected > result", temp.path()),
            file.as_fd(),
        )
        .is_err());
        assert!(!temp.path().join("result").exists());
    }

    #[test]
    fn captures_both_pipes_and_exit_status_without_shell_interpolation() {
        let temp = tempfile::tempdir().unwrap();
        let outcome = NativeRunner::spawn(&shell(
            "printf 'output'; printf 'error' >&2; exit 7",
            temp.path(),
        ))
        .unwrap()
        .wait(Duration::from_secs(2))
        .unwrap();
        assert_eq!(outcome.status.code(), Some(7));
        assert_eq!(outcome.output.stdout, b"output");
        assert_eq!(outcome.output.stderr, b"error");
        assert!(!outcome.cancelled);
        assert!(outcome.output.capture_complete);
    }

    #[test]
    fn polling_an_exited_leader_keeps_its_pid_reserved_until_group_cleanup() {
        let temp = tempfile::tempdir().unwrap();
        let mut runner = NativeRunner::spawn(&shell("exit 9", temp.path())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if let Some(status) = runner.poll().unwrap() {
                assert_eq!(status.code(), Some(9));
                break;
            }
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        // A reaped leader would no longer reserve this PID. Poll must use
        // WNOWAIT rather than Child::try_wait so the later group signal is safe.
        assert_eq!(unsafe { libc::kill(runner.id() as i32, 0) }, 0);
        assert_eq!(runner.poll().unwrap().unwrap().code(), Some(9));
        assert_eq!(
            runner.wait(Duration::from_secs(1)).unwrap().status.code(),
            Some(9)
        );
    }

    #[test]
    fn large_final_output_is_fully_drained_or_explicitly_counted_as_discarded() {
        for maximum in [1024, 600_000] {
            let temp = tempfile::tempdir().unwrap();
            let mut spec = shell("dd if=/dev/zero bs=1024 count=512 2>/dev/null", temp.path());
            spec.max_output_bytes = maximum;
            let outcome = NativeRunner::spawn(&spec)
                .unwrap()
                .wait(Duration::from_secs(3))
                .unwrap();
            assert!(outcome.status.success());
            assert_eq!(outcome.output.capture_complete, maximum >= 524_288);
            assert_eq!(outcome.output.stdout.len(), maximum.min(524_288));
            assert_eq!(
                outcome.output.discarded_bytes,
                524_288u64.saturating_sub(maximum as u64)
            );
        }
    }

    #[test]
    fn runaway_output_is_bounded_and_cancellable() {
        let temp = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let outcome =
            NativeRunner::spawn(&shell("while :; do printf '1234567890'; done", temp.path()))
                .unwrap()
                .wait(Duration::from_millis(120))
                .unwrap();
        assert!(outcome.timed_out && outcome.cancelled);
        assert!(outcome.output.stdout.len() + outcome.output.stderr.len() <= 1024);
        assert!(outcome.output.discarded_bytes > 0);
        assert!(start.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn stop_and_drop_clean_up_cooperating_descendants() {
        for drop_instead in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let runner = NativeRunner::spawn(&shell(
                "(sleep 0.4; printf 'escaped' > marker) & wait",
                temp.path(),
            ))
            .unwrap();
            thread::sleep(Duration::from_millis(40));
            if drop_instead {
                drop(runner);
            } else {
                assert!(runner.stop(Duration::from_millis(20)).unwrap().cancelled);
            }
            thread::sleep(Duration::from_millis(450));
            assert!(!temp.path().join("marker").exists());
        }
    }

    /// This is a negative control for settlement claims, not a containment test.
    /// Closing every pipe lets an escaped descendant survive successful cleanup.
    #[cfg(target_os = "macos")]
    #[test]
    fn complete_stream_and_group_cleanup_do_not_prove_descendant_quiescence() {
        struct FiniteEscape(Option<tempfile::TempDir>);
        impl FiniteEscape {
            fn root(&self) -> &std::path::Path {
                self.0.as_ref().unwrap().path()
            }
            fn exited(&self) -> bool {
                let Some(pid) = std::fs::read_to_string(self.root().join("escaped-pid"))
                    .ok()
                    .and_then(|value| value.parse::<i32>().ok())
                    .filter(|pid| *pid > 1)
                else {
                    return false;
                };
                // This never signals or kills a numeric PID; reuse fails closed.
                (unsafe { libc::kill(pid, 0) }) == -1
                    && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
            }
            fn release_and_wait(&self) -> bool {
                let _ = std::fs::write(self.root().join("release-effect"), b"release");
                let deadline = Instant::now() + Duration::from_secs(5);
                loop {
                    if self.exited() {
                        return true;
                    }
                    if Instant::now() >= deadline {
                        return false;
                    }
                    thread::sleep(Duration::from_millis(5));
                }
            }
        }
        impl Drop for FiniteEscape {
            fn drop(&mut self) {
                // Even assertion unwinding lets the finite child finish before
                // deleting its directory. Its independent alarm caps its life.
                if !self.release_and_wait() {
                    let retained = self.0.take().unwrap().keep();
                    eprintln!(
                        "Finite escape cleanup was not observable; retained {}",
                        retained.display()
                    );
                }
            }
        }
        let fixture = FiniteEscape(Some(tempfile::tempdir().unwrap()));
        let script = r#"
import os,pathlib,signal,time
child=os.fork()
if child:
 deadline=time.monotonic()+2
 while not pathlib.Path('escaped-pid').exists():
  if time.monotonic()>=deadline:os._exit(2)
  time.sleep(.005)
 os._exit(0)
signal.signal(signal.SIGALRM,signal.SIG_DFL)
signal.alarm(4)
os.setsid()
null=os.open('/dev/null',os.O_RDWR)
for fd in (0,1,2):os.dup2(null,fd)
if null>2:os.close(null)
pathlib.Path('escaped-pid').write_text(str(os.getpid()))
while not pathlib.Path('release-effect').exists():time.sleep(.005)
pathlib.Path('escaped-effect').write_text('write after process-group cleanup')
os._exit(0)
"#;
        let spec = CommandSpec {
            program: "/usr/bin/python3".into(),
            args: vec!["-c".into(), script.into()],
            cwd: fixture.root().into(),
            environment: BTreeMap::new(),
            max_output_bytes: 1024,
        };
        let mut runner = NativeRunner::spawn_duplex(&spec).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while runner.poll().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "Finite fixture leader did not exit"
            );
            thread::sleep(Duration::from_millis(5));
        }
        let outcome = runner
            .stop_with_stream(Duration::from_millis(20), &mut |_| Ok(()))
            .unwrap();
        assert_eq!(outcome.status.code(), Some(0));
        assert!(outcome.output.capture_complete);
        assert!(outcome.stream.unwrap().complete);
        assert!(
            !fixture.exited(),
            "Escaped child must still be alive after cleanup"
        );
        assert!(!fixture.root().join("escaped-effect").exists());
        // Only now permit the child to touch the fixture: the resulting marker
        // proves group cleanup and EOF did not revoke its original write access.
        assert!(
            fixture.release_and_wait(),
            "Finite escaped child did not exit"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.root().join("escaped-effect")).unwrap(),
            "write after process-group cleanup"
        );
    }

    #[test]
    fn leader_exit_does_not_leave_background_work_running() {
        let temp = tempfile::tempdir().unwrap();
        NativeRunner::spawn(&shell(
            "(sleep 0.3; printf 'escaped' > marker) & exit 0",
            temp.path(),
        ))
        .unwrap()
        .wait(Duration::from_secs(1))
        .unwrap();
        thread::sleep(Duration::from_millis(350));
        assert!(!temp.path().join("marker").exists());
    }

    #[test]
    fn ignored_termination_escalates_without_blocking_on_inherited_pipes() {
        let temp = tempfile::tempdir().unwrap();
        let runner = NativeRunner::spawn(&shell(
            "trap '' TERM; (trap '' TERM; sleep 0.5; printf 'escaped' > marker) & wait",
            temp.path(),
        ))
        .unwrap();
        thread::sleep(Duration::from_millis(30));
        let started = Instant::now();
        let outcome = runner.stop(Duration::from_millis(25)).unwrap();
        assert!(outcome.cancelled);
        assert!(started.elapsed() < Duration::from_secs(2));
        thread::sleep(Duration::from_millis(550));
        assert!(!temp.path().join("marker").exists());
    }

    #[test]
    fn invalid_paths_rejected_before_spawn() {
        let temp = tempfile::tempdir().unwrap();
        let mut spec = shell("exit 0", temp.path());
        spec.program = "sh".into();
        assert!(NativeRunner::spawn(&spec).is_err());
    }
}

#[path = "runner_retained_observation.rs"]
mod retained_observation;
pub use retained_observation::{RetainedExitObservation, RetainedProcessObservation};
