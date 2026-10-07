use super::*;
use std::time::Instant;

fn fixture(script: &str) -> Check {
    // This deterministic child tests original watchdog/result semantics only.
    // It does not qualify codesign or claim any real bundle signature.
    let helper = std::env::var_os("CODESWITCH_RUNNER_TEST_HELPER")
        .map(PathBuf::from)
        .expect("native wrapper must prepare CODESWITCH_RUNNER_TEST_HELPER")
        .canonicalize()
        .unwrap();
    let measure = |path: &Path| {
        codeswitch_providers::qualification::measure_runtime_file(path)
            .unwrap()
            .runtime()
            .clone()
    };
    let helper = measure(&helper);
    let tool = measure(Path::new("/usr/bin/python3"));
    let launch = RunnerLaunch {
        protocol_version: RELEASE_PREPARATION_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::ReleasePreparation {
                request_id: Uuid::new_v4(),
                manifest_digest: [51; 32],
                step: 2,
            },
            authority_digest: "d".repeat(64),
        },
        command: RunnerCommand {
            program: tool.path.clone(),
            arguments: vec!["-c".into(), script.into()],
            working_directory: "/".into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 500,
            max_runtime_ms: 3_000,
            stop_grace_ms: 0,
            max_output_bytes: 4096,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    };
    launch.validate().unwrap();
    Check {
        helper,
        tool,
        launch: Some(launch),
        directory: File::open("/").unwrap(),
        client: None,
        claimed: false,
        cancelled: false,
        terminal: false,
        expected: b"dev.codeswitchos.desktop\n".to_vec(),
    }
}
fn finish(check: &mut Check) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check.poll()? {
        assert!(
            Instant::now() < deadline,
            "original verification child did not settle"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    Ok(())
}
#[test]
fn original_check_requires_exact_terminal_and_cannot_launch_or_complete_twice() {
    let mut check = fixture("print('dev.codeswitchos.desktop')");
    check.launch().unwrap();
    assert!(check.launch().is_err());
    finish(&mut check).unwrap();
    assert!(check.poll().is_err());
    check.cancel();
    assert!(check.poll_cleanup().unwrap());
}
#[test]
fn exact_early_bytes_with_failed_exit_wrong_value_or_excess_output_never_verify() {
    for script in [
        "import sys\nprint('dev.codeswitchos.desktop')\nsys.exit(7)",
        "print('dev.foreign.desktop')",
        "print('dev.codeswitchos.desktop')\nprint('x'*5000)",
    ] {
        let mut check = fixture(script);
        check.launch().unwrap();
        assert!(finish(&mut check).is_err());
        assert!(check.launch().is_err());
        check.cancel();
        assert!(check.poll_cleanup().unwrap());
    }
}
#[test]
fn original_stop_retains_child_cleanup_without_accepting_early_success_bytes() {
    let mut check = fixture(
        "import sys,time\nprint('dev.codeswitchos.desktop')\nsys.stdout.flush()\ntime.sleep(30)",
    );
    check.launch().unwrap();
    check.cancel();
    assert!(check.poll().is_err());
    assert!(check.launch().is_err());
    let deadline = Instant::now() + Duration::from_secs(5);
    while !check.poll_cleanup().unwrap() {
        assert!(
            Instant::now() < deadline,
            "cancelled verification child did not settle"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(check.poll().is_err());
}
