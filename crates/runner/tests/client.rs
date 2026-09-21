#![cfg(unix)]
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_runner::*;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn launch(script: &str, directory: &Path) -> RunnerLaunch {
    RunnerLaunch {
        protocol_version: PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: Uuid::new_v4(),
            action_id: Uuid::new_v4(),
            dispatch_id: Uuid::new_v4(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::ProjectWriter { generation: 1 },
            authority_digest: "b".repeat(64),
        },
        command: RunnerCommand {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            working_directory: directory.into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 500,
            max_runtime_ms: 5_000,
            stop_grace_ms: 50,
            max_output_bytes: MAX_CAPTURE_BYTES,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    }
}

fn real(launch: RunnerLaunch) -> RunnerClient {
    RunnerClient::launch(Path::new(env!("CARGO_BIN_EXE_codeswitch-runner")), launch).unwrap()
}

fn terminal(client: &mut RunnerClient) -> TerminalObservation {
    let deadline = Instant::now() + Duration::from_secs(7);
    loop {
        match client.poll(Duration::from_millis(100)).unwrap() {
            ClientPoll::Terminal(result) => return *result,
            ClientPoll::Pending | ClientPoll::Started { .. } => {}
            _ => panic!("unexpected duplex observation"),
        }
        assert!(Instant::now() < deadline, "fixture deadline");
    }
}

fn started(client: &mut RunnerClient) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match client.poll(Duration::from_millis(100)).unwrap() {
            ClientPoll::Started { process_id } => return process_id,
            ClientPoll::Pending => {}
            ClientPoll::Terminal(_) => panic!("unexpected pre-spawn terminal"),
            _ => panic!("unexpected duplex observation"),
        }
        assert!(Instant::now() < deadline, "fixture deadline");
    }
}

fn wait_pid(path: &Path) -> u32 {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(value) = fs::read_to_string(path) {
            if let Ok(pid) = value.trim().parse() {
                return pid;
            }
        }
        assert!(Instant::now() < deadline, "missing fixture pid");
        thread::sleep(Duration::from_millis(2));
    }
}

fn assert_stopped(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if unsafe { libc::kill(pid as i32, 0) } != 0 {
            return;
        }
        assert!(Instant::now() < deadline, "fixture process still running");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn client_observes_exact_binding_capture_exit_and_single_terminal() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch(
        "printf 'fixture out'; printf 'fixture err' >&2; exit 7",
        directory.path(),
    );
    let mut client = real(launch.clone());
    assert_eq!(client.binding(), &launch.binding);
    let pid = started(&mut client);
    let result = terminal(&mut client);
    assert_eq!(result.binding.as_ref(), Some(&launch.binding));
    assert_eq!(result.process_id, Some(pid));
    assert_eq!(result.exit_code, Some(7));
    assert_eq!(result.reason, StopReason::ProcessExited);
    assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
    assert!(!result.descendant_quiescence_verified && !result.workspace_reconciled);
    assert_eq!(
        STANDARD.decode(result.output.stdout_base64).unwrap(),
        b"fixture out"
    );
    assert_eq!(
        STANDARD.decode(result.output.stderr_base64).unwrap(),
        b"fixture err"
    );
    assert_eq!(
        client.poll(Duration::ZERO).unwrap_err(),
        ClientError::Closed
    );
}

#[test]
fn client_drains_full_bounded_result_and_preserves_truncation() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = real(launch(
        "dd if=/dev/zero bs=1024 count=96 2>/dev/null",
        directory.path(),
    ));
    let result = terminal(&mut client);
    assert_eq!(
        STANDARD.decode(result.output.stdout_base64).unwrap().len(),
        MAX_CAPTURE_BYTES
    );
    assert!(result.output.discarded_bytes > 0 && !result.output.capture_complete);
}

#[test]
fn client_accepts_bound_spawn_failure_without_fabricating_started() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = launch("exit 0", directory.path());
    launch.command.program = directory.path().join("nonexistent-fixture");
    let mut client = real(launch);
    loop {
        match client.poll(MAX_CLIENT_POLL).unwrap() {
            ClientPoll::Pending => {}
            ClientPoll::Started { .. } => panic!("spawn failed"),
            ClientPoll::Terminal(result) => {
                assert_eq!(result.reason, StopReason::SpawnFailed);
                assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
                assert!(result.process_id.is_none());
                break;
            }
            _ => panic!("unexpected duplex observation"),
        }
    }
}

#[test]
fn one_long_poll_services_heartbeats_without_extending_runtime() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = launch("sleep 5", directory.path());
    launch.policy.heartbeat_timeout_ms = 120;
    launch.policy.max_runtime_ms = 500;
    let mut client = real(launch);
    started(&mut client);
    let result = match client.poll(MAX_CLIENT_POLL).unwrap() {
        ClientPoll::Terminal(result) => result,
        other => panic!("expected runtime terminal: {other:?}"),
    };
    assert_eq!(result.reason, StopReason::RuntimeExpired);
    assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
}

#[test]
fn caller_poll_gap_does_not_refresh_expired_authority() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = launch("sleep 5", directory.path());
    launch.policy.heartbeat_timeout_ms = 100;
    let mut client = real(launch);
    let pid = started(&mut client);
    thread::sleep(Duration::from_millis(180));
    let result = terminal(&mut client);
    assert!(matches!(
        result.reason,
        StopReason::HeartbeatExpired | StopReason::ControlEof
    ));
    assert_stopped(pid);
}

#[test]
fn explicit_cancel_and_drop_clean_up_real_cooperating_descendants() {
    for cancel in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let mut client = real(launch(
            "trap '' TERM; /bin/sh -c 'trap \"\" TERM; sleep 10' & echo $! > descendant.pid; wait",
            directory.path(),
        ));
        let pid = started(&mut client);
        let descendant = wait_pid(&directory.path().join("descendant.pid"));
        if cancel {
            client.cancel().unwrap();
            client.cancel().unwrap();
            let result = terminal(&mut client);
            assert_eq!(result.reason, StopReason::StopRequested);
            assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
        }
        let before = Instant::now();
        drop(client);
        assert!(before.elapsed() < Duration::from_secs(2));
        assert_stopped(pid);
        assert_stopped(descendant);
    }
}

fn observed_start(launch: &RunnerLaunch) -> ResultFrame {
    ResultFrame::Started {
        binding: launch.binding.clone(),
        process_id: 42,
    }
}

fn observed_terminal(launch: &RunnerLaunch) -> TerminalObservation {
    TerminalObservation {
        binding: Some(launch.binding.clone()),
        reason: StopReason::ProcessExited,
        process_id: Some(42),
        exit_code: Some(0),
        signal: None,
        effect_outcome: EffectOutcome::Unknown,
        cleanup: CleanupObservation::ProcessGroupStopCompleted,
        descendant_quiescence_verified: false,
        workspace_reconciled: false,
        stream: None,
        output: CapturedBytes {
            capture_complete: true,
            ..Default::default()
        },
    }
}

fn shell_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
fn print_frame(frame: ResultFrame) -> String {
    format!(
        "printf '%s\\n' {}\n",
        shell_quote(&serde_json::to_string(&frame).unwrap())
    )
}

fn helper(directory: &Path, body: &str) -> PathBuf {
    let path = directory.join(format!("fixture-{}.sh", Uuid::new_v4()));
    fs::write(&path, format!("#!/bin/sh\nIFS= read -r control\n{body}")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    path
}

#[test]
fn cancel_after_control_closes_still_authenticates_the_remaining_result_stream() {
    for (helper_success, duplex) in [(true, false), (false, false), (true, true), (false, true)] {
        let directory = tempfile::tempdir().unwrap();
        let mut launch = launch("exit 0", directory.path());
        if duplex {
            launch.policy.io_mode = RunnerIoMode::Duplex;
        }
        let mut observation = observed_terminal(&launch);
        if duplex {
            observation.stream = Some(StreamObservation {
                complete: true,
                ..Default::default()
            });
        }
        let release = directory.path().join("release-terminal");
        let body = format!(
            "exec 0<&-\n{}while [ ! -f {} ]; do sleep 0.002; done\n{}exit {}\n",
            print_frame(observed_start(&launch)),
            shell_quote(release.to_str().unwrap()),
            print_frame(ResultFrame::Terminal { observation }),
            if helper_success { 0 } else { 7 },
        );
        let mut client = RunnerClient::launch(&helper(directory.path(), &body), launch).unwrap();
        // The helper closes its control reader before Started. It withholds the
        // terminal until after cancel, making the broken control write exact.
        assert_eq!(started(&mut client), 42);
        client
            .cancel()
            .expect("closed control must not discard the result channel");
        assert!(client.write_input(b"must remain fenced").is_err());
        fs::write(&release, b"emit terminal").unwrap();
        if helper_success {
            let result = terminal(&mut client);
            assert_eq!(result.reason, StopReason::ProcessExited);
            assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
            assert!(!result.descendant_quiescence_verified && !result.workspace_reconciled);
        } else {
            assert_eq!(protocol_failure_client(client), ClientError::HelperFailed);
        }
    }
}

#[test]
fn input_and_input_close_fail_closed_when_helper_control_has_closed() {
    for close_input in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let mut launch = launch("exit 0", directory.path());
        launch.policy.io_mode = RunnerIoMode::Duplex;
        // Keep the first heartbeat outside this fixture's three-second startup
        // bound so the Input/CloseInput write is the operation under test.
        launch.policy.heartbeat_timeout_ms = 10_000;
        let mut observation = observed_terminal(&launch);
        observation.stream = Some(StreamObservation {
            complete: true,
            ..Default::default()
        });
        let release = directory.path().join("release-terminal");
        let body = format!(
            "exec 0<&-\n{}while [ ! -f {} ]; do sleep 0.002; done\n{}exit 0\n",
            print_frame(observed_start(&launch)),
            shell_quote(release.to_str().unwrap()),
            print_frame(ResultFrame::Terminal { observation }),
        );
        let mut client = RunnerClient::launch(&helper(directory.path(), &body), launch).unwrap();
        assert_eq!(started(&mut client), 42);
        let error = if close_input {
            client.close_input().unwrap_err()
        } else {
            client.write_input(b"native input").unwrap_err()
        };
        assert_eq!(error, ClientError::ChannelFailed);
        fs::write(&release, b"late terminal cannot repair failed input").unwrap();
        assert_eq!(
            client.poll(Duration::ZERO).unwrap_err(),
            ClientError::Closed
        );
        assert_eq!(
            client.write_input(b"no retry").unwrap_err(),
            ClientError::Closed
        );
        assert_eq!(client.close_input().unwrap_err(), ClientError::Closed);
    }
}

fn protocol_failure(path: &Path, launch: RunnerLaunch) -> ClientError {
    protocol_failure_client(RunnerClient::launch(path, launch).unwrap())
}

fn protocol_failure_client(mut client: RunnerClient) -> ClientError {
    let deadline = Instant::now() + Duration::from_secs(7);
    loop {
        match client.poll(MAX_CLIENT_POLL) {
            Err(error) => {
                assert_eq!(
                    client.poll(Duration::ZERO).unwrap_err(),
                    ClientError::Closed
                );
                return error;
            }
            Ok(ClientPoll::Terminal(_)) => panic!("invalid helper accepted as terminal"),
            Ok(_) => {}
        }
        assert!(Instant::now() < deadline, "fixture deadline");
    }
}

#[test]
fn rejects_duplicate_mismatched_unordered_truncated_and_late_result_frames() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch("exit 0", directory.path());
    let start = print_frame(observed_start(&launch));
    let end = print_frame(ResultFrame::Terminal {
        observation: observed_terminal(&launch),
    });
    let mut wrong = launch.clone();
    wrong.binding.scope = RunnerScope::ProjectWriter { generation: 2 };
    let cases = [
        format!("{start}{start}{end}"),
        format!("{start}{end}{end}"),
        format!("{end}{start}"),
        format!("{}{}", print_frame(observed_start(&wrong)), end),
        format!(
            "{start}{}",
            print_frame(ResultFrame::Terminal {
                observation: observed_terminal(&wrong)
            })
        ),
        format!("{start}printf '{{partial'\n"),
        format!("{start}{end}sleep 0.05\nprintf 'x'\n"),
        "printf '{}\\n'\n".into(),
        "printf '{\"type\":\"started\",\"extra\":true}\\n'\n".into(),
        "exit 0\n".into(),
        format!("{start}exit 0\n"),
        // Keep the oversized unterminated frame independent of launching dd.
        // printf is a shell builtin, and no newline terminates this payload.
        format!(
            "printf '%s' {}\n",
            shell_quote(&"x".repeat(MAX_RESULT_FRAME_BYTES + 1))
        ),
    ];
    for (index, body) in cases.iter().enumerate() {
        assert_eq!(
            protocol_failure(&helper(directory.path(), body), launch.clone()),
            ClientError::ProtocolViolation,
            "case {index}"
        );
    }
}

#[test]
fn rejects_fabricated_effect_proof_bad_capture_and_process_identity() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch("exit 0", directory.path());
    for case in 0..13 {
        let mut result = observed_terminal(&launch);
        match case {
            0 => result.effect_outcome = EffectOutcome::NotExecuted,
            1 => result.descendant_quiescence_verified = true,
            2 => result.workspace_reconciled = true,
            3 => result.process_id = Some(43),
            4 => result.output.stdout_base64 = "secret-invalid-base64".into(),
            5 => result.output.discarded_bytes = 1,
            6 => result.output.stdout_base64 = STANDARD.encode(vec![0; MAX_CAPTURE_BYTES + 1]),
            7 => result.signal = Some(9),
            8 => result.cleanup = CleanupObservation::NotNeeded,
            9 => result.binding = None,
            10 => result.exit_code = None,
            11 => result.cleanup = CleanupObservation::Unknown,
            _ => result.reason = StopReason::SpawnFailed,
        }
        let body = format!(
            "{}{}",
            print_frame(observed_start(&launch)),
            print_frame(ResultFrame::Terminal {
                observation: result
            })
        );
        assert_eq!(
            protocol_failure(&helper(directory.path(), &body), launch.clone()),
            ClientError::ProtocolViolation,
            "case {case}"
        );
    }
}

#[test]
fn terminal_requires_eof_and_successful_helper_exit() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch("exit 0", directory.path());
    let frames = format!(
        "{}{}",
        print_frame(observed_start(&launch)),
        print_frame(ResultFrame::Terminal {
            observation: observed_terminal(&launch)
        })
    );
    let error = protocol_failure(
        &helper(
            directory.path(),
            &format!("{frames}printf 'secret diagnostic' >&2\nexit 7\n"),
        ),
        launch.clone(),
    );
    assert_eq!(error, ClientError::HelperFailed);
    assert!(!format!("{error} {error:?}").contains("secret"));

    // The helper keeps both pipes open, emits a valid result, but fails to exit.
    let path = helper(directory.path(), &format!("{frames}exec /bin/sleep 10\n"));
    let mut client = RunnerClient::launch(&path, launch).unwrap();
    started(&mut client);
    // Measure the terminal/EOF boundary, excluding process startup latency.
    // The existing startup helper checks that phase independently. Keep the
    // timeout plus bounded Drop cleanup comfortably shorter than the sleep.
    let before = Instant::now();
    assert_eq!(protocol_failure_client(client), ClientError::FinishTimeout);
    let elapsed = before.elapsed();
    assert!(
        elapsed < Duration::from_secs(5),
        "EOF timeout and cleanup took {elapsed:?}"
    );
}

#[test]
fn initial_control_write_and_invalid_poll_are_bounded_and_stop_client() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("unread-helper.sh");
    fs::write(&path, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let mut launch = launch("exit 0", directory.path());
    launch.command.arguments = vec!["x".repeat(60 * 1024)];
    let before = Instant::now();
    let result = RunnerClient::launch(&path, launch);
    match result {
        Err(ClientError::WriteTimeout) => {}
        // Some kernels grow a pipe beyond 60 KiB; startup remains bounded there.
        Ok(mut client) => {
            assert_eq!(
                client.poll(Duration::from_secs(2)).unwrap_err(),
                ClientError::InvalidPollTimeout
            );
        }
        Err(error) => panic!("unexpected error: {error}"),
    }
    assert!(before.elapsed() < Duration::from_secs(3));
}

#[test]
fn invalid_launch_never_spawns_helper_or_exposes_configuration() {
    let directory = tempfile::tempdir().unwrap();
    let marker = directory.path().join("spawned");
    let path = helper(
        directory.path(),
        &format!("touch {}\n", shell_quote(marker.to_str().unwrap())),
    );
    let mut launch = launch("secret-command", directory.path());
    launch.binding.core_generation = 0;
    let error = match RunnerClient::launch(&path, launch) {
        Err(error) => error,
        Ok(_) => panic!("invalid launch accepted"),
    };
    assert_eq!(error, ClientError::InvalidLaunch);
    assert!(!format!("{error} {error:?}").contains("secret-command"));
    assert!(!marker.exists());
}

#[test]
fn caller_deadline_stops_a_helper_that_keeps_accepting_heartbeats_forever() {
    let directory = tempfile::tempdir().unwrap();
    let mut action = launch("exit 0", directory.path());
    action.policy.max_runtime_ms = 50;
    let body = format!(
        "{}while IFS= read -r control; do :; done\n",
        print_frame(observed_start(&action))
    );
    let before = Instant::now();
    assert_eq!(
        protocol_failure(&helper(directory.path(), &body), action),
        ClientError::FinishTimeout
    );
    assert!(before.elapsed() < Duration::from_secs(4));

    // Keeping the control reader alive cannot extend the initial result bound.
    let launch = launch("exit 0", directory.path());
    let path = helper(directory.path(), "while IFS= read -r control; do :; done\n");
    let before = Instant::now();
    assert_eq!(protocol_failure(&path, launch), ClientError::StartupTimeout);
    assert!(before.elapsed() < Duration::from_secs(7));
}

#[test]
fn duplex_rejects_stream_gaps_replays_unrequested_inputs_and_dishonest_terminal_capture() {
    let directory = tempfile::tempdir().unwrap();
    let mut action = launch("exit 0", directory.path());
    action.policy.io_mode = RunnerIoMode::Duplex;
    let output = ResultFrame::Output {
        binding: action.binding.clone(),
        sequence: 1,
        stream: OutputStream::Stdout,
        bytes_base64: STANDARD.encode(b"abc"),
    };
    let mut terminal = observed_terminal(&action);
    terminal.output.stdout_base64 = STANDARD.encode(b"abc");
    terminal.stream = Some(StreamObservation {
        last_sequence: 1,
        stdout_bytes: 3,
        complete: true,
        ..Default::default()
    });
    for case in 0..13 {
        let mut frame = output.clone();
        let mut end = terminal.clone();
        let mut extra = String::new();
        match case {
            0 => {
                if let ResultFrame::Output { sequence, .. } = &mut frame {
                    *sequence = 2;
                }
            }
            1 => {
                if let ResultFrame::Output { binding, .. } = &mut frame {
                    binding.scope = RunnerScope::Supervisor { generation: 1 };
                }
            }
            2 => {
                if let ResultFrame::Output { bytes_base64, .. } = &mut frame {
                    *bytes_base64 = "invalid!".into();
                }
            }
            3 => {
                if let ResultFrame::Output { bytes_base64, .. } = &mut frame {
                    *bytes_base64 = STANDARD.encode(vec![0; MAX_IO_CHUNK_BYTES + 1]);
                }
            }
            4 => extra = print_frame(frame.clone()),
            5 => end.stream.as_mut().unwrap().last_sequence = 2,
            6 => end.stream.as_mut().unwrap().stdout_bytes = 4,
            7 => end.output.stdout_base64 = STANDARD.encode(b"xyz"),
            8 => end.output.capture_complete = false,
            9 => end.stream = None,
            10 => {
                frame = ResultFrame::InputWritten {
                    binding: action.binding.clone(),
                    sequence: 1,
                    control_sequence: 1,
                    byte_count: 3,
                }
            }
            11 => {
                frame = ResultFrame::InputClosed {
                    binding: action.binding.clone(),
                    sequence: 1,
                    control_sequence: 1,
                }
            }
            _ => end.stream.as_mut().unwrap().input_bytes = 1,
        }
        let body = format!(
            "{}{}{extra}{}",
            print_frame(observed_start(&action)),
            print_frame(frame),
            print_frame(ResultFrame::Terminal { observation: end })
        );
        assert_eq!(
            protocol_failure(&helper(directory.path(), &body), action.clone()),
            ClientError::ProtocolViolation,
            "case {case}"
        );
    }
}
