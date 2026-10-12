//! Bounded nonblocking helper supervision. No helper stream or wait can indefinitely block a caller.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Read, Write},
    os::unix::{
        io::AsRawFd,
        process::{CommandExt, ExitStatusExt},
    },
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HelperInterruption {
    TimedOut,
    Cancelled,
    OutputLimit,
}

#[derive(Debug, Clone, Default)]
pub struct VolumeCancellation(Arc<AtomicBool>);
impl VolumeCancellation {
    /// Share a native owner's negative Stop signal with bounded read-only work.
    /// This creates no execution authority or positive permission.
    pub fn from_shared_flag(flag: Arc<AtomicBool>) -> Self {
        Self(flag)
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

/// A single total budget shared by all helpers in one lifecycle operation.
#[derive(Debug, Clone)]
pub struct VolumeOperationOptions {
    pub timeout: Duration,
    /// Combined stdout and stderr bound for each helper. Stderr is discarded, never surfaced.
    pub max_output_bytes: usize,
    pub cancellation: VolumeCancellation,
}
impl Default for VolumeOperationOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(60),
            max_output_bytes: 4 * 1024 * 1024,
            cancellation: VolumeCancellation::default(),
        }
    }
}

pub(crate) struct Context {
    deadline: Instant,
    options: VolumeOperationOptions,
}
impl Context {
    pub fn new(options: &VolumeOperationOptions) -> Result<Self> {
        if options.timeout.is_zero()
            || options.timeout > Duration::from_secs(300)
            || !(1..=16 * 1024 * 1024).contains(&options.max_output_bytes)
        {
            return Err(Error::Unsupported(
                "helper budget must be >0..300 seconds and 1..16 MiB".into(),
            ));
        }
        let context = Self {
            deadline: Instant::now() + options.timeout,
            options: options.clone(),
        };
        context.check()?;
        Ok(context)
    }
    pub fn check(&self) -> Result<()> {
        if self.options.cancellation.is_cancelled() {
            return Err(Error::HelperInterrupted(HelperInterruption::Cancelled));
        }
        if Instant::now() >= self.deadline {
            return Err(Error::HelperInterrupted(HelperInterruption::TimedOut));
        }
        Ok(())
    }
}

/// Kill only the dedicated process group created for this exact spawned helper.
/// If reaping is delayed by the OS, the caller returns and a background reaper owns the child.
struct RunningChild {
    child: Option<Child>,
    group: i32,
    reaped: bool,
}
impl Drop for RunningChild {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            // Successful helpers can deliberately hand work to an OS service (DiskImages).
            // A reaped PID must never be used to signal a potentially reused process-group ID.
            if self.reaped {
                return;
            }
            unsafe {
                libc::kill(-self.group, libc::SIGKILL);
            }
            let _ = child.kill();
            // try_wait is nonblocking, unlike wait_with_output or joining pipe-drain threads.
            if !matches!(child.try_wait(), Ok(Some(_))) {
                let _ = thread::Builder::new()
                    .name("workspace-helper-reaper".into())
                    .spawn(move || {
                        let _ = child.wait();
                    });
            }
        }
    }
}

pub(crate) fn run(
    program: &str,
    args: &[OsString],
    key: Option<&[u8; 32]>,
    context: &Context,
) -> Result<Vec<u8>> {
    context.check()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("LC_ALL", "C")
        .stdin(if key.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    unsafe {
        command.pre_exec(|| {
            if libc::setpgid(0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = command.spawn()?;
    let mut running = RunningChild {
        group: child.id() as i32,
        child: Some(child),
        reaped: false,
    };
    let child = running.child.as_mut().ok_or(Error::Integrity)?;
    let mut stdout = child.stdout.take().ok_or(Error::Integrity)?;
    let mut stderr = child.stderr.take().ok_or(Error::Integrity)?;
    nonblocking(stdout.as_raw_fd())?;
    nonblocking(stderr.as_raw_fd())?;
    if let Some(key) = key {
        let mut passphrase = Zeroizing::new([0u8; 65]);
        hex::encode_to_slice(key, &mut passphrase[..64]).map_err(|_| Error::Integrity)?;
        let mut input = child.stdin.take().ok_or(Error::Integrity)?;
        nonblocking(input.as_raw_fd())?;
        // 65 bytes fit in an empty pipe; nonblocking mode also bounds exceptional pipe behavior.
        input.write_all(passphrase.as_ref())?;
    }
    let mut bytes = Vec::new();
    let mut total = 0usize;
    loop {
        context.check()?;
        // A bounded read quantum prevents an endless output stream from starving the deadline.
        drain(
            &mut stdout,
            Some(&mut bytes),
            &mut total,
            context.options.max_output_bytes,
        )?;
        drain(
            &mut stderr,
            None,
            &mut total,
            context.options.max_output_bytes,
        )?;
        if let Some(status) = child.try_wait()? {
            running.reaped = true;
            // Drain bytes already available after exit. Do not wait for inherited pipe handles to close.
            loop {
                context.check()?;
                let stdout_empty = drain(
                    &mut stdout,
                    Some(&mut bytes),
                    &mut total,
                    context.options.max_output_bytes,
                )?;
                let stderr_empty = drain(
                    &mut stderr,
                    None,
                    &mut total,
                    context.options.max_output_bytes,
                )?;
                if stdout_empty && stderr_empty {
                    break;
                }
            }
            if !status.success() {
                let verb = args
                    .first()
                    .map(OsString::as_os_str)
                    .unwrap_or(OsStr::new("unknown"))
                    .to_string_lossy();
                return Err(Error::VolumeCommand(format!(
                    "{verb}: exit {}; signal {}",
                    status.code().unwrap_or(-1),
                    status
                        .signal()
                        .map_or_else(|| "none".to_owned(), |signal| signal.to_string())
                )));
            }
            return Ok(bytes);
        }
        thread::sleep(
            Duration::from_millis(5)
                .min(context.deadline.saturating_duration_since(Instant::now())),
        );
    }
}

fn nonblocking(fd: i32) -> Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn drain(
    stream: &mut impl Read,
    mut output: Option<&mut Vec<u8>>,
    total: &mut usize,
    limit: usize,
) -> Result<bool> {
    let mut buffer = [0u8; 8192];
    for _ in 0..8 {
        match stream.read(&mut buffer) {
            Ok(0) => return Ok(true),
            Ok(length) => {
                if length > limit.saturating_sub(*total) {
                    return Err(Error::HelperInterrupted(HelperInterruption::OutputLimit));
                }
                *total += length;
                if let Some(output) = output.as_mut() {
                    output.extend_from_slice(&buffer[..length]);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.into()),
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options() -> VolumeOperationOptions {
        VolumeOperationOptions {
            timeout: Duration::from_millis(150),
            ..Default::default()
        }
    }
    fn shell(script: &str, options: &VolumeOperationOptions) -> Result<Vec<u8>> {
        run(
            "/bin/sh",
            &["-c".into(), script.into()],
            None,
            &Context::new(options)?,
        )
    }

    #[test]
    fn sleeping_helper_and_inherited_pipes_cannot_hold_the_caller() {
        let start = Instant::now();
        assert!(matches!(
            shell("sleep 30", &options()),
            Err(Error::HelperInterrupted(HelperInterruption::TimedOut))
        ));
        assert!(start.elapsed() < Duration::from_secs(2));
        let start = Instant::now();
        assert_eq!(
            shell("sleep 1 & printf complete; exit 0", &options()).unwrap(),
            b"complete"
        );
        assert!(start.elapsed() < Duration::from_millis(500));
    }

    #[test]
    fn cancellation_and_combined_output_bounds_are_enforced() {
        let mut options = options();
        options.timeout = Duration::from_secs(5);
        let cancellation = options.cancellation.clone();
        let cancel = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            cancellation.cancel();
        });
        let start = Instant::now();
        assert!(matches!(
            shell("sleep 30", &options),
            Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
        ));
        cancel.join().unwrap();
        assert!(start.elapsed() < Duration::from_secs(2));
        for script in [
            "while :; do printf 12345678; done",
            "while :; do printf 12345678 >&2; done",
        ] {
            let options = VolumeOperationOptions {
                max_output_bytes: 1024,
                ..Default::default()
            };
            assert!(matches!(
                shell(script, &options),
                Err(Error::HelperInterrupted(HelperInterruption::OutputLimit))
            ));
        }
    }

    #[test]
    fn cancellation_before_spawn_and_reused_total_deadline_fail_without_execution() {
        let cancelled = options();
        cancelled.cancellation.cancel();
        assert!(matches!(
            shell("exit 97", &cancelled),
            Err(Error::HelperInterrupted(HelperInterruption::Cancelled))
        ));
        let context = Context::new(&options()).unwrap();
        thread::sleep(Duration::from_millis(160));
        assert!(matches!(
            run("/bin/sh", &["-c".into(), "exit 97".into()], None, &context),
            Err(Error::HelperInterrupted(HelperInterruption::TimedOut))
        ));
    }

    #[test]
    fn stdin_key_uses_nul_termination_and_errors_do_not_include_stderr() {
        let context = Context::new(&VolumeOperationOptions::default()).unwrap();
        let output = run("/usr/bin/wc", &["-c".into()], Some(&[0x43; 32]), &context).unwrap();
        assert_eq!(std::str::from_utf8(&output).unwrap().trim(), "65");
        let error = shell("printf secret-fixture >&2; exit 17", &options()).unwrap_err();
        assert!(!error.to_string().contains("secret-fixture"));
    }

    #[test]
    fn timed_out_helpers_stop_their_spawned_process_group() {
        let temporary = tempfile::tempdir().unwrap();
        let marker = temporary.path().join("late-effect");
        let context = Context::new(&options()).unwrap();
        let result = run(
            "/bin/sh",
            &[
                "-c".into(),
                "(sleep 0.4; printf leaked > \"$1\") & wait".into(),
                "fixture".into(),
                marker.clone().into_os_string(),
            ],
            None,
            &context,
        );
        assert!(matches!(
            result,
            Err(Error::HelperInterrupted(HelperInterruption::TimedOut))
        ));
        thread::sleep(Duration::from_millis(450));
        assert!(!marker.exists());
    }
}
