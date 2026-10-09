//! Actual ordinary transport owner cleanup, no profile/admission/real provider.
use super::*;
use crate::runner::SignalAttempts;
use std::{collections::BTreeMap, thread};
fn exited_owner() -> OrdinaryRuntimeOwner {
    OrdinaryRuntimeOwner::spawn_legacy(&CommandSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "printf retained-original; exit 0".into()],
        cwd: "/".into(),
        environment: BTreeMap::new(),
        max_output_bytes: 4096,
    })
    .unwrap()
}
fn external_reap(owner: &OrdinaryRuntimeOwner) {
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let mut status = 0;
        let result = unsafe { libc::waitpid(owner.runner.id() as i32, &mut status, libc::WNOHANG) };
        if result == owner.runner.id() as i32 {
            return;
        }
        assert_eq!(result, 0);
        assert!(Instant::now() < end);
        thread::yield_now();
    }
}
#[test]
fn ordinary_stop_after_original_poll_echild_never_signals_or_reports_clean_completion() {
    let mut original = exited_owner();
    external_reap(&original);
    assert_eq!(
        original.poll().unwrap_err().raw_os_error(),
        Some(libc::ECHILD)
    );
    original.close_stdin();
    assert!(original.try_write_legacy(b"new positive input\n").is_err());
    let observer = SignalAttempts::begin();
    let mut callbacks = 0;
    let result = original.stop_with_stream(Duration::from_millis(10), &mut |_| {
        callbacks += 1;
        Ok(())
    });
    assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::ECHILD));
    assert_eq!(observer.count(), 0);
    assert_eq!(callbacks, 0);
}
#[test]
fn ordinary_stop_detects_unreported_external_reaping_before_any_cleanup_signal() {
    let original = exited_owner();
    external_reap(&original);
    let observer = SignalAttempts::begin();
    assert_eq!(
        original
            .stop_with_stream(Duration::from_millis(10), &mut |_| panic!(
                "uncertain original cannot deliver a cleanup result"
            ))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    assert_eq!(observer.count(), 0);
}
