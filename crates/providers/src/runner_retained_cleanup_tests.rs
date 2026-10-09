//! Real child and OS pipe-read failures, never an injected accepting outcome.
use super::*;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

fn waiting_original() -> NativeRunner {
    let mut original = NativeRunner::spawn_duplex(&CommandSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "trap '' TERM; printf ready; read line".into()],
        cwd: "/".into(),
        environment: BTreeMap::new(),
        max_output_bytes: 4096,
    })
    .unwrap();
    let end = Instant::now() + Duration::from_secs(3);
    while original.output.stdout != b"ready" {
        assert!(original.poll().unwrap().is_none());
        assert!(Instant::now() < end, "original did not enter its wait");
        thread::yield_now();
    }
    original
}

// Preserve and restore this exact owned pipe descriptor. Replacing its open
// file description with write-only /dev/null causes a genuine read EBADF while
// the ChildStdout still owns a valid descriptor; no dangling/double-closed FD.
struct UnreadablePipe {
    original: OwnedFd,
    target: RawFd,
}
impl UnreadablePipe {
    fn stdout(runner: &NativeRunner) -> Self {
        let target = runner.stdout.as_ref().unwrap().as_raw_fd();
        let saved = unsafe { libc::fcntl(target, libc::F_DUPFD_CLOEXEC, 0) };
        assert!(saved >= 0);
        let original = unsafe { OwnedFd::from_raw_fd(saved) };
        let write_only = std::fs::OpenOptions::new()
            .write(true)
            .open("/dev/null")
            .unwrap();
        assert_eq!(
            unsafe { libc::dup2(write_only.as_raw_fd(), target) },
            target
        );
        Self { original, target }
    }
}
impl Drop for UnreadablePipe {
    fn drop(&mut self) {
        assert_eq!(
            unsafe { libc::dup2(self.original.as_raw_fd(), self.target) },
            self.target
        );
    }
}

#[test]
fn grace_read_failure_still_kills_ignoring_original_and_preserves_first_error() {
    let mut original = waiting_original();
    let id = original.id();
    let fault = UnreadablePipe::stdout(&original);
    let signals = SignalAttempts::begin();
    let error = original
        .stop_retained_with_stream(Duration::from_millis(100), &mut |_| Ok(()))
        .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::EBADF));
    // The original is known to ignore TERM. A real grace read failure must
    // still reach bounded final KILL/wait rather than leave it alive forever
    // behind the startup caller's one-shot shutdown flag.
    assert_eq!(signals.count(), 2);
    assert!(original.reaped);
    assert_eq!(original.id(), id);
    assert_eq!(
        original.original_exit().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(fault);
    let before = signals.count();
    assert_eq!(
        original
            .stop_retained_with_stream(Duration::ZERO, &mut |_| panic!("no completed output"))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(original);
    assert_eq!(signals.count(), before);
}

#[test]
fn read_failure_after_wait_keeps_reaped_original_and_never_reopens_signaling() {
    let mut original = waiting_original();
    let id = original.id();
    let fault = UnreadablePipe::stdout(&original);
    assert_eq!(
        original
            .stop_retained_with_stream(Duration::ZERO, &mut |_| Ok(()))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::EBADF)
    );
    assert!(original.reaped);
    assert_eq!(original.id(), id);
    drop(fault);
    let signals = SignalAttempts::begin();
    assert_eq!(
        original
            .stop_retained_with_stream(Duration::ZERO, &mut |_| panic!("no later outcome"))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(original);
    assert_eq!(signals.count(), 0);
}

#[test]
fn borrowed_success_keeps_original_child_record_and_exact_drained_output() {
    let mut original = waiting_original();
    let id = original.id();
    let mut chunks = Vec::new();
    let outcome = original
        .stop_retained_with_stream(Duration::ZERO, &mut |chunk| {
            chunks.extend(chunk.bytes);
            Ok(())
        })
        .unwrap();
    assert_eq!(original.id(), id);
    assert!(original.reaped);
    assert_eq!(outcome.output.stdout, b"ready");
    assert_eq!(chunks, b"ready");
    assert!(outcome.cancelled && !outcome.timed_out);
    assert!(outcome.output.capture_complete && outcome.stream.unwrap().complete);
}
