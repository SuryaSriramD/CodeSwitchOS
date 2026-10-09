//! Actual disposable children exercise negative cleanup only. The fixture uses
//! a local Python recipe, never codesign, an installed app or publisher trust.
use super::*;
use std::{os::unix::process::ExitStatusExt, path::Path, process::ExitStatus};

struct Fixture {
    directory: tempfile::TempDir,
    check: SystemSignatureCheck,
}
impl Fixture {
    fn new(script: &str) -> Self {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().canonicalize().unwrap();
        let tool = codeswitch_providers::qualification::measure_runtime_file(Path::new(
            "/usr/bin/python3",
        ))
        .unwrap()
        .runtime()
        .clone();
        let script = format!(
            "import os,sys,time,pathlib,signal\npathlib.Path(sys.argv[1]).write_text(str(os.getpid()))\n{script}"
        );
        let spec = CommandSpec {
            program: tool.path.clone(),
            args: vec![
                "-c".into(),
                script.into(),
                root.join("pid").into_os_string(),
                root.join("release").into_os_string(),
                root.join("ready").into_os_string(),
            ],
            cwd: root.clone(),
            environment: BTreeMap::new(),
            max_output_bytes: 4096,
        };
        let mut check = SystemSignatureCheck {
            spec,
            tool,
            directory: File::open(root).unwrap(),
            original: None,
            attempted: false,
            cancelled: false,
            succeeded: false,
            started: None,
        };
        check.launch().unwrap();
        Self { directory, check }
    }
    fn original(&self) -> *const RetainedProcessObservation {
        self.check.original.as_deref().unwrap() as *const _
    }
    fn wait_file(&self, name: &str) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.directory.path().join(name).is_file() {
            assert!(
                Instant::now() < deadline,
                "original child did not reach fixture boundary"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn exit(&mut self) -> ExitStatus {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(exit) = self.check.original.as_mut().unwrap().observe().unwrap() {
                return exit.status();
            }
            assert!(Instant::now() < deadline, "original child did not exit");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    fn cleanup(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if self.check.cleanup().unwrap() {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "original cleanup was not observed"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // Release the bounded escaped pipe holder even if a fixture assertion
        // fails. This is never a production descendant-settlement operation.
        let _ = std::fs::write(self.directory.path().join("release"), b"release");
        if self.directory.path().join("ready").is_file() {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !self.directory.path().join("done").is_file() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.check.cancel();
    }
}

#[test]
fn repeated_cleanup_keeps_exact_child_and_never_reopens_signature_or_launch() {
    let mut f = Fixture::new("sys.exit(0)");
    assert!(f.exit().success());
    let original = f.original();
    assert!(f.check.cleanup().is_err()); // An observation cannot request Stop.
    f.check.cancel();
    f.cleanup();
    for _ in 0..3 {
        assert!(f.check.cleanup().unwrap());
        assert_eq!(f.original(), original);
        assert!(!f.check.succeeded);
        assert!(f.check.poll().is_err());
        assert!(f.check.launch().is_err());
    }
}

#[test]
fn negative_exit_and_signal_remain_negative_after_actual_cleanup() {
    for (script, code, signal) in [
        ("sys.exit(7)", Some(7), None),
        (
            "os.kill(os.getpid(), signal.SIGTERM)",
            None,
            Some(libc::SIGTERM),
        ),
    ] {
        let mut f = Fixture::new(script);
        let exit = f.exit();
        assert_eq!(exit.code(), code);
        assert_eq!(exit.signal(), signal);
        assert!(!exit.success());
        assert!(f.check.poll().is_err());
        let original = f.original();
        f.check.cancel();
        f.cleanup();
        assert!(f.check.cleanup().unwrap());
        assert_eq!(f.original(), original);
        assert!(!f.check.succeeded);
        assert!(f.check.poll().is_err());
    }
}

#[test]
fn missing_original_cannot_be_filled_by_attempted_or_cancelled_metadata() {
    let mut f = Fixture::new("sys.exit(3)");
    assert_eq!(f.exit().code(), Some(3));
    // The fixture retains the actual lost handle independently so teardown is
    // safe. It never inserts it again or reconstructs the native check owner.
    let mut actual = f.check.original.take().unwrap();
    f.check.cancel();
    assert!(!f.check.cleanup().unwrap());
    assert!(!f.check.cleanup().unwrap());
    assert!(f.check.poll().is_err());
    assert!(f.check.launch().is_err());
    assert!(!f.check.succeeded);
    let _ = actual.request_stop();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !actual.cleanup_exited().unwrap() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(f.check.original.is_none());
    assert!(!f.check.cleanup().unwrap());
}

#[test]
fn inherited_pipe_remains_incomplete_until_eof_without_descendant_settlement() {
    let mut f = Fixture::new(
        "child=os.fork()\nif child == 0:\n os.setsid()\n pathlib.Path(sys.argv[3]).write_text('ready')\n end=time.monotonic()+10\n while not pathlib.Path(sys.argv[2]).exists() and time.monotonic()<end:\n  time.sleep(0.001)\n pathlib.Path(sys.argv[3]).with_name('done').write_text('done')\n os._exit(0)\ntime.sleep(30)",
    );
    f.wait_file("ready");
    let original = f.original();
    assert!(!f.check.poll().unwrap()); // No leader exit was observed.
    f.check.cancel();
    // The different-session child still owns original pipe writers. Killing
    // the retained leader/group does not make output complete or settle it.
    assert!(!f.check.cleanup().unwrap());
    assert_eq!(f.original(), original);
    std::fs::write(f.directory.path().join("release"), b"release").unwrap();
    f.cleanup();
    assert_eq!(f.original(), original);
    assert!(!f.check.succeeded);
    assert!(f.check.poll().is_err());
    assert!(f.check.launch().is_err());
}

#[test]
fn later_external_reap_is_not_hidden_by_a_prior_cleanup_observation() {
    let mut f = Fixture::new("sys.exit(0)");
    assert!(f.exit().success());
    let original = f.original();
    f.check.cancel();
    f.cleanup();
    // WNOWAIT cleanup intentionally retains the original PID anchor. Reap only
    // this exact disposable original, whose PID was written by that child.
    let pid: libc::pid_t = std::fs::read_to_string(f.directory.path().join("pid"))
        .unwrap()
        .parse()
        .unwrap();
    let mut status = 0;
    let reaped = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
    assert_eq!(reaped, pid);
    assert!(f.check.cleanup().is_err());
    assert!(f.check.cleanup().is_err());
    assert_eq!(f.original(), original);
    assert!(!f.check.succeeded);
    assert!(f.check.poll().is_err());
    assert!(f.check.launch().is_err());
}
