//! Retained owner/input fence around genuine local child cleanup only.
use super::*;
use crate::runner::SignalAttempts;
use std::{collections::BTreeMap, thread};

fn original(script: &str) -> OrdinaryRuntimeOwner {
    OrdinaryRuntimeOwner::spawn_legacy(&CommandSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: "/".into(),
        environment: BTreeMap::new(),
        max_output_bytes: 4096,
    })
    .unwrap()
}

#[test]
fn borrowed_owner_success_retains_exact_identity_and_permanent_input_fence() {
    let mut owner = original("printf original; read line");
    let identity = owner.identity();
    let end = Instant::now() + Duration::from_secs(3);
    let mut before = Vec::new();
    while before != b"original" {
        owner.poll().unwrap();
        for chunk in owner.take_stream_chunks() {
            before.extend(chunk.bytes);
        }
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    let outcome = owner
        .stop_retained_with_stream(Duration::from_millis(10), &mut |_| Ok(()))
        .unwrap();
    assert!(identity.same_original(&owner.identity()));
    assert!(outcome.cancelled && !outcome.timed_out);
    assert!(owner.try_write_legacy(b"new input\n").is_err());
    let signals = SignalAttempts::begin();
    assert_eq!(
        owner
            .stop_retained_with_stream(Duration::ZERO, &mut |_| panic!("no new output"))
            .unwrap_err()
            .raw_os_error(),
        Some(libc::ECHILD)
    );
    drop(owner);
    assert_eq!(signals.count(), 0);
}

#[test]
fn borrowed_owner_echild_error_retains_original_and_no_positive_or_signal_route() {
    let mut owner = original("exit 0");
    let identity = owner.identity();
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let mut status = 0;
        let result =
            unsafe { libc::waitpid(owner.process_id() as i32, &mut status, libc::WNOHANG) };
        if result == owner.process_id() as i32 {
            break;
        }
        if result == -1 {
            assert_eq!(
                std::io::Error::last_os_error().kind(),
                std::io::ErrorKind::Interrupted
            );
        } else {
            assert_eq!(result, 0);
        }
        assert!(Instant::now() < end);
        thread::yield_now();
    }
    let signals = SignalAttempts::begin();
    for _ in 0..2 {
        assert_eq!(
            owner
                .stop_retained_with_stream(Duration::from_millis(10), &mut |_| panic!("no outcome"))
                .unwrap_err()
                .raw_os_error(),
            Some(libc::ECHILD)
        );
        assert!(identity.same_original(&owner.identity()));
        assert!(owner.try_write_legacy(b"new input\n").is_err());
    }
    drop(owner);
    assert_eq!(signals.count(), 0);
}
