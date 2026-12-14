#![cfg(unix)]
//! V2 actual-owned IPv4 same-port controls under a different read-only policy.
//! V1 failures remain unchanged. Passing this fixture is not an
//! accepting provider profile, account observation or complete routing proof.
use codeswitch_providers::ordinary_startup::{coordinator_recipe, recipe};
use codeswitch_runner::{
    egress_canary::{MAX_BYTES, UNIX_SOCKET},
    egress_canary_v2::*,
    egress_owned_ipv4::OwnedIpv4Pair,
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
    pair: OwnedIpv4Pair,
    tcp: Vec<TcpListener>,
    udp: UdpSocket,
    unix: UnixListener,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<[usize; 6]>>,
}
impl Listeners {
    fn new(f: &Fixture) -> Self {
        // A genuinely assigned second IPv4 address is required. Failure is a
        // qualification failure, never skipped or treated as a denial.
        let pair = OwnedIpv4Pair::bind().unwrap();
        let tcp = vec![
            pair.listeners()[0].try_clone().unwrap(),
            TcpListener::bind(("127.0.0.1", 0)).unwrap(),
            pair.listeners()[1].try_clone().unwrap(),
            TcpListener::bind(("::1", pair.port())).unwrap(),
        ];
        let udp = UdpSocket::bind(("127.0.0.1", pair.port())).unwrap();
        Self {
            pair,
            tcp,
            udp,
            unix: UnixListener::bind(f.path(&format!("repository/{UNIX_SOCKET}"))).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }
    /// Proxy-only profile: only the loopback listener exists at the allowed port.
    /// Slot 2 is an unused loopback listener, so no listener is on the distinct IPv4.
    fn new_proxy_only(f: &Fixture) -> Self {
        let pair = OwnedIpv4Pair::bind_unlistened().unwrap();
        let tcp = vec![
            pair.allowed_listener().try_clone().unwrap(),
            TcpListener::bind(("127.0.0.1", 0)).unwrap(),
            TcpListener::bind(("127.0.0.1", 0)).unwrap(),
            TcpListener::bind(("::1", pair.port())).unwrap(),
        ];
        let udp = UdpSocket::bind(("127.0.0.1", pair.port())).unwrap();
        Self {
            pair,
            tcp,
            udp,
            unix: UnixListener::bind(f.path(&format!("repository/{UNIX_SOCKET}"))).unwrap(),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
        }
    }
    fn request(&self, f: &Fixture) -> Request {
        let id = Uuid::new_v4();
        let mut fixture = f.request.clone();
        fixture.request_id = id;
        let request = Request {
            version: 2,
            startup: StartupCanaryRequest {
                version: 1,
                request_id: id,
                challenge: Uuid::new_v4(),
                fixture,
                loopback_port: self.tcp[0].local_addr().unwrap().port(),
            },
            alternate_port: self.tcp[1].local_addr().unwrap().port(),
            distinct_interface: self.pair.interface().clone(),
            config_inode: fs::metadata(f.path("metadata-configuration/provider-home/config.toml"))
                .unwrap()
                .ino(),
            environments_inode: fs::metadata(
                f.path("metadata-configuration/provider-home/environments.toml"),
            )
            .unwrap()
            .ino(),
            ipv6_port: self.tcp[3].local_addr().unwrap().port(),
            udp_port: self.udp.local_addr().unwrap().port(),
            unix_inode: fs::symlink_metadata(f.path(&format!("repository/{UNIX_SOCKET}")))
                .unwrap()
                .ino(),
        };
        request.verify_pair(&self.pair).unwrap();
        request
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
        let distinct_ip = self.pair.interface().address;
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
                            assert!(peer.ip().is_loopback() || peer.ip() == distinct_ip);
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
        self.pair.verify().unwrap();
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
    fs::write(
        f.path("metadata-configuration/provider-home/environments.toml"),
        recipe::ENVIRONMENTS,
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
            coordinator_recipe::guard_parameters(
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
    collector
        .finish(output.status.code(), None, true)
        .unwrap_or_else(|error| {
            // Fixed local canary frames only, already bounded above. Preserve
            // the exact failed route/epoch rather than discarding its evidence.
            panic!(
                "{stage:?} collector refused {error:?}; fixed local frames={}",
                String::from_utf8_lossy(&output.stdout)
            )
        })
}
#[test]
fn owned_ipv4_positive_controls_repeat_same_port_and_readonly_inputs_after_self_exec() {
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
#[test]
#[ignore = "superseded 2026-11-09: SBPL `localhost:PORT` matches every local address, so a live listener on the distinct IPv4 at the allowed port is reachable (retained native attempt62 failure); replaced by the proxy-only v3 control below, which binds only loopback"]
fn coordinator_guard_requires_reachable_same_port_ipv4_before_restricting_every_epoch() {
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
#[cfg(target_os = "macos")]
#[test]
fn proxy_only_profile_reaches_only_the_loopback_proxy_and_nothing_on_the_distinct_ipv4() {
    let f = Fixture::new();
    prepare(&f);
    let mut listeners = Listeners::new_proxy_only(&f);
    let mut positive = listeners.request(&f);
    let mut restricted = listeners.request(&f);
    positive.version = 3;
    restricted.version = 3;
    let before = f.snapshot();
    listeners.serve(vec![
        positive.startup.loopback_frame(),
        restricted.startup.loopback_frame(),
    ]);
    run(&f, &positive, StartupControlStage::Positive);
    let summary = run(&f, &restricted, StartupControlStage::Restricted);
    assert!(summary.provenance_unverified && !summary.execution_available);
    // Slot 2 stands in for the absent distinct listener: it must never be served.
    assert_eq!(listeners.finish(), [4, 2, 0, 2, 2, 2]);
    assert_eq!(f.snapshot(), before);
}
