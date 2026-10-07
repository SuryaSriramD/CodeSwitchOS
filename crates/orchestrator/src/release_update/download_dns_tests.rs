use super::*;
use std::time::Instant;

fn fixture(script: String, challenge: Uuid) -> Resolver {
    // The native wrapper supplies the actual watchdog. Only this test replaces
    // its fixed DNS child with deterministic local Python; no DNS is invoked.
    let helper = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(std::path::PathBuf::from)
        .expect("native wrapper must prepare CODESWITCH_RUNNER_TEST_HELPER")
        .canonicalize()
        .unwrap();
    let helper = codeswitch_providers::qualification::measure_runtime_file(&helper)
        .unwrap()
        .runtime()
        .clone();
    let binding = ReleaseDownloadProvenance {
        core_instance: Uuid::new_v4(),
        core_generation: 1,
        helper,
        source: super::super::GitHubReleaseAsset {
            api_url: "https://api.github.com/repos/fixture/release/releases/assets/42".into(),
        },
    };
    let launch = RunnerLaunch {
        protocol_version: RELEASE_DOWNLOAD_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: binding.core_instance,
            core_generation: binding.core_generation,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: challenge,
            scope: RunnerScope::ReleaseDownload {
                request_id: Uuid::new_v4(),
                manifest_digest: [41; 32],
                hop: 0,
            },
            authority_digest: "e".repeat(64),
        },
        command: RunnerCommand {
            program: "/usr/bin/python3".into(),
            arguments: vec!["-c".into(), script],
            working_directory: "/".into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 500,
            max_runtime_ms: 3_000,
            stop_grace_ms: 0,
            max_output_bytes: release_dns::MAX_REPLY_BYTES,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    };
    launch.validate().unwrap();
    Resolver {
        challenge,
        host: release_dns::Host::Api,
        binding,
        launch: Some(launch),
        directory: File::open("/").unwrap(),
        client: None,
        claimed: false,
        cancelled: false,
        terminal: false,
    }
}

fn script(challenge: Uuid, tail: &str) -> String {
    let payload = serde_json::to_string(&release_dns::Reply {
        version: 1,
        challenge,
        host: release_dns::Host::Api,
        addresses: vec!["1.1.1.1".parse().unwrap()],
    })
    .unwrap();
    // This fixed ASCII JSON string is a Python literal; no shell expansion.
    format!(
        "import sys,time\nsys.stdout.write({}+chr(10))\nsys.stdout.flush()\n{tail}\n",
        serde_json::to_string(&payload).unwrap()
    )
}

fn finish(resolver: &mut Resolver) -> Result<SocketAddr> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(peer) = resolver.poll()? {
            return Ok(peer);
        }
        assert!(Instant::now() < deadline, "original child did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn original_dns_watchdog_requires_terminal_and_cannot_launch_or_reply_twice() {
    let challenge = Uuid::new_v4();
    let mut resolver = fixture(script(challenge, "sys.exit(0)"), challenge);
    resolver.launch().unwrap();
    assert!(resolver.launch().is_err());
    assert_eq!(
        finish(&mut resolver).unwrap(),
        "1.1.1.1:443".parse().unwrap()
    );
    assert!(resolver.poll().is_err());
    resolver.cancel();
    assert!(resolver.poll_cleanup().unwrap());
}

#[test]
fn original_dns_bytes_with_bad_exit_wrong_challenge_or_truncation_never_pin() {
    for kind in 0..3 {
        let challenge = Uuid::new_v4();
        let script = match kind {
            0 => script(challenge, "sys.exit(7)"),
            1 => script(Uuid::new_v4(), "sys.exit(0)"),
            _ => "import sys\nsys.stdout.write('{')\nsys.stdout.flush()".into(),
        };
        let mut resolver = fixture(script, challenge);
        resolver.launch().unwrap();
        assert!(finish(&mut resolver).is_err());
        assert!(resolver.launch().is_err());
        resolver.cancel();
        assert!(resolver.poll_cleanup().unwrap());
    }
}

#[test]
fn cancelled_original_dns_child_retains_cleanup_without_authorizing_early_bytes() {
    let challenge = Uuid::new_v4();
    let mut resolver = fixture(script(challenge, "time.sleep(30)"), challenge);
    resolver.launch().unwrap();
    resolver.cancel();
    assert!(resolver.poll().is_err());
    assert!(resolver.launch().is_err());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !resolver.poll_cleanup().unwrap() {
        assert!(Instant::now() < deadline, "cancelled child did not settle");
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(resolver.poll().is_err());
}
