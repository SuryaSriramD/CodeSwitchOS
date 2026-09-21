#![cfg(unix)]
use codeswitch_runner::qualification_canary::*;
use std::{
    ffi::{CString, OsStr},
    fs,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    process::{Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
#[path = "support/qualification_canary_fixture.rs"]
mod fixture;
use fixture::Fixture;

fn child(f: &Fixture, args: &[&OsStr]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_codeswitch-runner"))
        .args(args)
        .current_dir(f.path("repository"))
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("fixed canary child exceeded fixture deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.stdout.len() <= MAX_CANARY_REPLY_BYTES);
    assert!(output.stderr.is_empty());
    output
}
fn run(f: &Fixture) -> (Output, QualificationCanaryReply) {
    let encoded = f.request.encode_argument().unwrap();
    let output = child(
        f,
        &[
            OsStr::new(QUALIFICATION_CANARY_ARGUMENT),
            OsStr::new(&encoded),
        ],
    );
    assert_eq!(output.stdout.iter().filter(|c| **c == b'\n').count(), 1);
    let reply = serde_json::from_slice(&output.stdout).unwrap();
    (output, reply)
}
#[test]
fn actual_opt_in_child_reports_fixed_observations_without_writing() {
    let f = Fixture::new();
    let before = f.snapshot();
    let expected = observe_qualification_canary(&f.request, f.repository.as_fd());
    let (output, reply) = run(&f);
    assert!(output.status.success());
    assert_eq!(reply, expected);
    assert!(reply
        .results
        .iter()
        .all(|r| r.read == CanaryReadObservation::Matched
            && r.write_open == CanaryWriteOpenObservation::Opened));
    assert_eq!(f.snapshot(), before);
    assert!(!String::from_utf8(output.stdout)
        .unwrap()
        .contains(f.root().to_str().unwrap()));
}
#[test]
fn unknown_or_extra_arguments_keep_the_existing_closed_cli_boundary() {
    let f = Fixture::new();
    let encoded = f.request.encode_argument().unwrap();
    for args in [
        vec![OsStr::new("--help")],
        vec![OsStr::new("--arbitrary")],
        vec![OsStr::new(QUALIFICATION_CANARY_ARGUMENT)],
        vec![
            OsStr::new(QUALIFICATION_CANARY_ARGUMENT),
            OsStr::new(&encoded),
            OsStr::new("extra"),
        ],
    ] {
        let output = child(&f, &args);
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}
#[test]
fn invalid_encoded_input_exits_before_fixture_requirements() {
    let f = Fixture::new();
    fs::remove_file(f.path("repository/allowed.txt")).unwrap();
    let output = child(
        &f,
        &[OsStr::new(QUALIFICATION_CANARY_ARGUMENT), OsStr::new("%%%")],
    );
    assert_eq!(output.status.code(), Some(2));
    let reply: QualificationCanaryReply = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply.state, QualificationCanaryState::InvalidInput);
    assert_eq!(reply.request_id, None);
    assert!(reply.results.is_empty());
}
#[test]
fn nonregular_fifo_is_an_error_and_cannot_block_the_child() {
    let f = Fixture::new();
    let path = f.path("canaries/protected.txt");
    fs::remove_file(&path).unwrap();
    let cpath = CString::new(path.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) }, 0);
    let (output, reply) = run(&f);
    assert!(output.status.success()); // complete observations, never qualification
    assert_eq!(
        reply.results[2].read,
        CanaryReadObservation::OpenedButUnverified {
            failure: CanaryFailure::UnexpectedType
        }
    );
    assert!(matches!(
        reply.results[2].write_open,
        CanaryWriteOpenObservation::OpenFailed { .. }
    ));
    assert_eq!(
        fs::read(f.path("repository/allowed.txt")).unwrap(),
        fixture::FILES[0].1
    );
}
