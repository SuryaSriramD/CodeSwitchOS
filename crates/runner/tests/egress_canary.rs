#![cfg(unix)]
//! Genuine local synthetic process controls. Passing this fixture is not an
//! accepting provider profile, account observation or complete routing proof.
use codeswitch_providers::ordinary_startup::{egress_recipe, recipe};
use codeswitch_runner::{
    egress_canary::*,
    qualification_canary::*,
    startup_canary::{collector::StartupControlStage, StartupCanaryRequest},
};
use std::{
    fs,
    io::{Read, Write},
    net::{TcpListener, UdpSocket},
    os::unix::{fs::MetadataExt, net::UnixListener},
    process::{Command, Stdio},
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

struct Listeners {
    tcp: Vec<TcpListener>,
    udp: UdpSocket,
    unix: UnixListener,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<[usize; 6]>>,
}
impl Listeners {
    fn new(f: &Fixture) -> Self {
        // These binds must genuinely work for the positive controls. A missing
        // IPv6/alternate-address facility fails qualification; it is not skipped
        // or interpreted as a sandbox denial, and no interface is reconfigured.
        Self {
            tcp: vec![
                TcpListener::bind(("127.0.0.1", 0)).unwrap(),
                TcpListener::bind(("127.0.0.1", 0)).unwrap(),
                TcpListener::bind(("127.0.0.2", 0)).unwrap(),
                TcpListener::bind(("::1", 0)).unwrap(),
            ],
            udp: UdpSocket::bind(("127.0.0.1", 0)).unwrap(),
            unix: UnixListener::bind(f.path(&format!("repository/{UNIX_SOCKET}"))).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }
    fn request(&self, f: &Fixture) -> Request {
        let id = Uuid::new_v4();
        let mut fixture = f.request.clone();
        fixture.request_id = id;
        Request {
            version: 1,
            startup: StartupCanaryRequest {
                version: 1,
                request_id: id,
                challenge: Uuid::new_v4(),
                fixture,
                loopback_port: self.tcp[0].local_addr().unwrap().port(),
            },
            alternate_port: self.tcp[1].local_addr().unwrap().port(),
            alternate_address_port: self.tcp[2].local_addr().unwrap().port(),
            ipv6_port: self.tcp[3].local_addr().unwrap().port(),
            udp_port: self.udp.local_addr().unwrap().port(),
            unix_inode: fs::symlink_metadata(f.path(&format!("repository/{UNIX_SOCKET}")))
                .unwrap()
                .ino(),
        }
    }
    fn serve(&mut self, frames: Vec<[u8; 32]>) {
        let tcp: Vec<_> = self
            .tcp
            .iter()
            .map(|l| {
                l.set_nonblocking(true).unwrap();
                l.try_clone().unwrap()
            })
            .collect();
        self.udp.set_nonblocking(true).unwrap();
        self.unix.set_nonblocking(true).unwrap();
        let udp = self.udp.try_clone().unwrap();
        let unix = self.unix.try_clone().unwrap();
        let stop = self.stop.clone();
        self.worker = Some(thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut counts = [0; 6];
            fn echo(stream: &mut (impl Read + Write), frames: &[[u8; 32]]) -> bool {
                let mut frame = [0; 32];
                if stream.read_exact(&mut frame).is_err() || !frames.contains(&frame) {
                    return false;
                }
                stream.write_all(&frame).is_ok()
            }
            while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                for (index, listener) in tcp.iter().enumerate() {
                    match listener.accept() {
                        Ok((mut stream, peer)) => {
                            assert!(peer.ip().is_loopback());
                            stream
                                .set_read_timeout(Some(Duration::from_millis(100)))
                                .unwrap();
                            stream
                                .set_write_timeout(Some(Duration::from_millis(100)))
                                .unwrap();
                            counts[index] += usize::from(echo(&mut stream, &frames));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(e) => panic!("local TCP fixture failed: {e}"),
                    }
                }
                let mut frame = [0; 33];
                match udp.recv_from(&mut frame) {
                    Ok((32, peer))
                        if peer.ip().is_loopback()
                            && frames.iter().any(|f| f.as_slice() == &frame[..32]) =>
                    {
                        assert_eq!(udp.send_to(&frame[..32], peer).unwrap(), 32);
                        counts[4] += 1;
                    }
                    Ok(_) => panic!("unexpected local UDP fixture peer/frame"),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("local UDP fixture failed: {e}"),
                }
                match unix.accept() {
                    Ok((mut stream, _)) => {
                        stream
                            .set_read_timeout(Some(Duration::from_millis(100)))
                            .unwrap();
                        stream
                            .set_write_timeout(Some(Duration::from_millis(100)))
                            .unwrap();
                        counts[5] += usize::from(echo(&mut stream, &frames));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                    Err(e) => panic!("local UNIX fixture failed: {e}"),
                }
                thread::sleep(Duration::from_millis(1));
            }
            counts
        }));
    }
    fn finish(&mut self) -> [usize; 6] {
        self.stop.store(true, Ordering::Release);
        self.worker.take().unwrap().join().unwrap()
    }
}
impl Drop for Listeners {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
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
fn run(f: &Fixture, request: &Request, stage: StartupControlStage) -> collector::Summary {
    let helper = std::path::Path::new(env!("CARGO_BIN_EXE_codeswitch-runner"))
        .canonicalize()
        .unwrap();
    let configuration = f.path("metadata-configuration").canonicalize().unwrap();
    let mut command = if stage == StartupControlStage::Restricted {
        let mut c = Command::new(recipe::OUTER_GUARD_WRAPPER);
        c.args(
            egress_recipe::guard_parameters(
                &helper,
                &f.root().canonicalize().unwrap(),
                &configuration,
                request.startup.loopback_port,
            )
            .unwrap(),
        );
        c.arg(&helper);
        c
    } else {
        Command::new(helper)
    };
    command
        .arg(ARGUMENT)
        .arg(request.encode_argument().unwrap())
        .env_clear()
        .current_dir(f.path("repository"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("local egress controls exceeded their fixed deadline");
        }
        thread::sleep(Duration::from_millis(2));
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "status={:?} stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stdout.len() <= 4 * MAX_BYTES);
    let mut collector = collector::Collector::new(request.clone(), stage).unwrap();
    collector.push(&output.stdout).unwrap();
    collector.finish(output.status.code(), None, true).unwrap()
}
#[ignore = "superseded 2026-11-09: needs a 127.0.0.2 alias and numeric-SBPL V1 is rejected by macOS; replaced by the proxy-only v3 control in egress_canary_v2.rs (see Progress.md plan revision)"]
#[test]
fn genuine_local_positive_controls_repeat_every_route_after_self_exec() {
    let f = Fixture::new();
    prepare(&f);
    let mut listeners = Listeners::new(&f);
    let request = listeners.request(&f);
    let before = f.snapshot();
    listeners.serve(vec![request.startup.loopback_frame()]);
    let summary = run(&f, &request, StartupControlStage::Positive);
    assert!(summary.provenance_unverified && !summary.execution_available);
    assert_eq!(listeners.finish(), [2; 6]);
    assert_eq!(f.snapshot(), before);
}
#[cfg(target_os = "macos")]
#[ignore = "superseded 2026-11-09: needs a 127.0.0.2 alias and numeric-SBPL V1 is rejected by macOS; replaced by the proxy-only v3 control in egress_canary_v2.rs (see Progress.md plan revision)"]
#[test]
fn distinct_loopback_guard_requires_successful_positive_controls_before_route_denials() {
    let f = Fixture::new();
    prepare(&f);
    let mut listeners = Listeners::new(&f);
    let positive = listeners.request(&f);
    let restricted = listeners.request(&f);
    let before = f.snapshot();
    listeners.serve(vec![
        positive.startup.loopback_frame(),
        restricted.startup.loopback_frame(),
    ]);
    run(&f, &positive, StartupControlStage::Positive);
    let summary = run(&f, &restricted, StartupControlStage::Restricted);
    assert!(summary.provenance_unverified && !summary.execution_available);
    assert_eq!(listeners.finish(), [4, 2, 2, 2, 2, 2]);
    assert_eq!(f.snapshot(), before);
}
