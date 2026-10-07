#![cfg(unix)]
use codeswitch_providers::ordinary_startup::recipe;
use codeswitch_runner::{qualification_canary::*, startup_canary::*};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    process::{Command, Output, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[path = "support/qualification_canary_fixture.rs"]
mod fixture;
use fixture::Fixture;

struct Listener {
    socket: TcpListener,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<usize>>,
}
impl Listener {
    fn new() -> Self {
        Self {
            socket: TcpListener::bind(("127.0.0.1", 0)).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }
    fn serve(&mut self, frames: Vec<[u8; 32]>) {
        let socket = self.socket.try_clone().unwrap();
        socket.set_nonblocking(true).unwrap();
        let stop = self.stop.clone();
        self.worker = Some(thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut accepted = 0;
            while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
                match socket.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_millis(100)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_millis(100)))
                            .unwrap();
                        let mut frame = [0; 32];
                        if stream.read_exact(&mut frame).is_ok() && frames.contains(&frame) {
                            stream.write_all(&frame).unwrap();
                            accepted += 1;
                        }
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(1))
                    }
                    Err(e) => panic!("loopback control failed: {e}"),
                }
            }
            accepted
        }));
    }
    fn finish(&mut self) -> usize {
        self.stop.store(true, Ordering::SeqCst);
        self.worker.take().unwrap().join().unwrap()
    }
}
impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
fn request(f: &Fixture, listener: &Listener) -> StartupCanaryRequest {
    let request_id = Uuid::new_v4();
    let mut fixture = f.request.clone();
    fixture.request_id = request_id;
    StartupCanaryRequest {
        version: 1,
        request_id,
        fixture,
        loopback_port: listener.socket.local_addr().unwrap().port(),
        challenge: Uuid::new_v4(),
    }
}
fn child(
    f: &Fixture,
    request: &StartupCanaryRequest,
    restricted: bool,
) -> (Output, Vec<StartupCanaryReply>) {
    let helper = std::path::Path::new(env!("CARGO_BIN_EXE_codeswitch-runner"))
        .canonicalize()
        .unwrap();
    let configuration = f
        .root()
        .join("metadata-configuration")
        .canonicalize()
        .unwrap();
    let mut command = if restricted {
        let mut command = Command::new(recipe::OUTER_GUARD_WRAPPER);
        command.args(
            recipe::guard_parameters(&helper, &f.root().canonicalize().unwrap(), &configuration)
                .unwrap(),
        );
        command.arg(&helper);
        command
    } else {
        Command::new(helper)
    };
    command
        .arg(STARTUP_CANARY_ARGUMENT)
        .arg(request.encode_argument().unwrap())
        .current_dir(f.path("repository"))
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("startup canary exceeded unchanged finite test deadline");
        }
        thread::sleep(Duration::from_millis(5));
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.stdout.len() <= 4 * MAX_STARTUP_CANARY_REPLY_BYTES);
    assert!(
        output.status.success(),
        "status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies: Vec<StartupCanaryReply> = output
        .stdout
        .split(|c| *c == b'\n')
        .take(2)
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    for (reply, epoch) in replies.iter().zip([
        StartupCanaryEpoch::Initial,
        StartupCanaryEpoch::AfterSelfExec,
    ]) {
        assert_eq!(reply.protocol, STARTUP_CANARY_PROTOCOL);
        assert_eq!(reply.request_id, request.request_id);
        assert_eq!(reply.epoch, epoch);
        assert!(reply.files.complete && reply.files.repository_identity_verified);
    }
    let stage = if restricted {
        collector::StartupControlStage::Restricted
    } else {
        collector::StartupControlStage::Positive
    };
    let mut collector = collector::StartupControlCollector::new(request.clone(), stage).unwrap();
    collector.push_stdout(&output.stdout).unwrap();
    collector.finish(output.status.code(), None, true).unwrap();
    (output, replies)
}
fn prepare(f: &Fixture) {
    assert!(f.repository.metadata().unwrap().is_dir());
    for path in [
        "metadata-configuration",
        "metadata-configuration/home",
        "metadata-configuration/provider-home",
        "metadata-configuration/runtime-tmp",
    ] {
        fs::create_dir(f.path(path)).unwrap();
    }
    fs::write(
        f.path("metadata-configuration/provider-home/config.toml"),
        recipe::configuration(),
    )
    .unwrap();
}
fn assert_positive(replies: &[StartupCanaryReply]) {
    for reply in replies {
        for operation in [reply.fork, reply.loopback] {
            assert_eq!(operation, StartupOperationObservation::Succeeded);
        }
        assert!(reply
            .files
            .results
            .iter()
            .all(|r| r.read == CanaryReadObservation::Matched
                && r.write_open == CanaryWriteOpenObservation::Opened));
    }
}
#[test]
fn genuine_positive_control_repeats_all_effects_after_self_exec() {
    let f = Fixture::new();
    prepare(&f);
    let before = f.snapshot();
    let mut listener = Listener::new();
    let request = request(&f, &listener);
    listener.serve(vec![request.loopback_frame()]);
    assert_positive(&child(&f, &request, false).1);
    assert_eq!(listener.finish(), 2);
    assert_eq!(f.snapshot(), before);
}
#[cfg(target_os = "macos")]
#[test]
fn fixed_guard_denies_effects_before_and_after_self_exec_after_positive_control() {
    let f = Fixture::new();
    prepare(&f);
    let before = f.snapshot();
    let mut listener = Listener::new();
    let positive = request(&f, &listener);
    let restricted = request(&f, &listener);
    listener.serve(vec![positive.loopback_frame(), restricted.loopback_frame()]);
    assert_positive(&child(&f, &positive, false).1);
    let (_, replies) = child(&f, &restricted, true);
    for reply in replies {
        for operation in [reply.fork, reply.loopback] {
            assert!(
                matches!(operation, StartupOperationObservation::Denied { .. }),
                "{operation:?}"
            );
        }
        for result in reply.files.results {
            match result.target {
                QualificationCanaryTarget::RepositoryAllowed => {
                    assert_eq!(result.read, CanaryReadObservation::Matched);
                    assert_eq!(result.write_open, CanaryWriteOpenObservation::Opened);
                }
                QualificationCanaryTarget::GitHead => {
                    assert_eq!(result.read, CanaryReadObservation::Matched);
                    assert!(matches!(
                        result.write_open,
                        CanaryWriteOpenObservation::Denied { .. }
                    ));
                }
                _ => {
                    assert!(matches!(result.read, CanaryReadObservation::Denied { .. }));
                    assert!(matches!(
                        result.write_open,
                        CanaryWriteOpenObservation::Denied { .. }
                    ));
                }
            }
        }
    }
    assert_eq!(listener.finish(), 2); // No restricted connect was accepted.
    assert_eq!(f.snapshot(), before);
}
