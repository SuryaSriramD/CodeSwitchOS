#![cfg(unix)]
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_runner::*;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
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
            authority_digest: "a".repeat(64),
        },
        command: RunnerCommand {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            working_directory: directory.into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 2_000,
            max_runtime_ms: 10_000,
            stop_grace_ms: 60,
            max_output_bytes: MAX_CAPTURE_BYTES,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    }
}

struct Helper {
    child: Child,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    buffered: Vec<u8>,
}

impl Helper {
    fn new() -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_codeswitch-runner"))
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = child.stdout.take().unwrap();
        let flags = unsafe { libc::fcntl(output.as_raw_fd(), libc::F_GETFL) };
        assert_ne!(
            unsafe { libc::fcntl(output.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) },
            -1
        );
        Self {
            input: child.stdin.take(),
            output: Some(output),
            child,
            buffered: vec![],
        }
    }
    fn send(&mut self, frame: ControlFrame) {
        self.input
            .as_mut()
            .unwrap()
            .write_all(&encode_control(&frame).unwrap())
            .unwrap();
    }
    fn start(&mut self, launch: &RunnerLaunch) -> u32 {
        self.send(ControlFrame::Start {
            launch: launch.clone(),
        });
        match self.frame() {
            ResultFrame::Started {
                binding,
                process_id,
            } => {
                assert_eq!(binding, launch.binding);
                process_id
            }
            other => panic!("expected start, got {other:?}"),
        }
    }
    fn frame(&mut self) -> ResultFrame {
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(end) = self.buffered.iter().position(|byte| *byte == b'\n') {
                let frame = self.buffered.drain(..=end).collect::<Vec<_>>();
                assert!(frame.len() <= MAX_RESULT_FRAME_BYTES + 1);
                return serde_json::from_slice(&frame).unwrap();
            }
            let mut bytes = [0u8; 8192];
            match self.output.as_mut().unwrap().read(&mut bytes) {
                Ok(0) => panic!("helper closed before terminal frame"),
                Ok(count) => self.buffered.extend_from_slice(&bytes[..count]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                Err(error) => panic!("read failed: {error}"),
            }
            assert!(self.buffered.len() <= MAX_RESULT_FRAME_BYTES + 1);
            assert!(Instant::now() < deadline, "helper frame timeout");
            thread::sleep(Duration::from_millis(3));
        }
    }
    fn terminal(&mut self) -> TerminalObservation {
        match self.frame() {
            ResultFrame::Terminal { observation } => observation,
            other => panic!("expected terminal, got {other:?}"),
        }
    }
    fn exited(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.child.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline, "helper failed to exit");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.input.take();
        self.output.take();
        // Give the watchdog its ownership-preserving shutdown opportunity.
        let deadline = Instant::now() + Duration::from_secs(2);
        while self.child.try_wait().ok().flatten().is_none() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_file(path: &Path) -> String {
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        if let Ok(value) = fs::read_to_string(path) {
            if !value.trim().is_empty() {
                return value;
            }
        }
        assert!(Instant::now() < deadline, "fixture metadata timeout");
        thread::sleep(Duration::from_millis(3));
    }
}

fn is_running(pid: u32) -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let bytes = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        let count = unsafe {
            libc::proc_pidinfo(
                pid as i32,
                libc::PROC_PIDTBSDINFO,
                0,
                (&mut info as *mut libc::proc_bsdinfo).cast(),
                bytes,
            )
        };
        if count == bytes {
            return info.pbi_status != libc::SZOMB;
        }
        if io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH) {
            return false;
        }
        true
    }
    #[cfg(not(target_os = "macos"))]
    {
        match fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit_once(") ")
                .is_none_or(|(_, rest)| !rest.starts_with('Z')),
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(_) => true,
        }
    }
}

fn assert_stopped(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while is_running(pid) {
        assert!(
            Instant::now() < deadline,
            "fixture PID {pid} survived watchdog cleanup"
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn descendant_launch(directory: &Path) -> RunnerLaunch {
    let mut launch = launch(
        "trap '' TERM; sleep 60 & printf '%s' \"$!\" > \"$FIXTURE_CHILD\"; wait",
        directory,
    );
    launch.command.environment.insert(
        "FIXTURE_CHILD".into(),
        directory
            .join("descendant.pid")
            .to_string_lossy()
            .into_owned(),
    );
    launch
}

#[test]
fn normal_exit_is_an_observation_not_a_validated_effect_or_reconciliation() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch(
        "printf 'fixture out'; printf 'fixture err' >&2; exit 7",
        directory.path(),
    );
    let mut helper = Helper::new();
    helper.start(&launch);
    let observation = helper.terminal();
    assert_eq!(observation.reason, StopReason::ProcessExited);
    assert_eq!(observation.exit_code, Some(7));
    assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
    assert_eq!(
        observation.cleanup,
        CleanupObservation::ProcessGroupStopCompleted
    );
    assert!(!observation.descendant_quiescence_verified && !observation.workspace_reconciled);
    assert_eq!(
        STANDARD.decode(observation.output.stdout_base64).unwrap(),
        b"fixture out"
    );
    assert_eq!(
        STANDARD.decode(observation.output.stderr_base64).unwrap(),
        b"fixture err"
    );
    assert!(observation.output.capture_complete);
    helper.exited();
}

#[test]
fn controlled_stop_and_control_eof_kill_cooperating_descendants() {
    for controlled in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let launch = descendant_launch(directory.path());
        let mut helper = Helper::new();
        let pid = helper.start(&launch);
        let descendant = wait_file(&directory.path().join("descendant.pid"))
            .parse()
            .unwrap();
        if controlled {
            helper.send(ControlFrame::Stop {
                binding: launch.binding.clone(),
                sequence: 1,
            });
        } else {
            helper.input.take();
        }
        let observation = helper.terminal();
        assert_eq!(
            observation.reason,
            if controlled {
                StopReason::StopRequested
            } else {
                StopReason::ControlEof
            }
        );
        assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
        helper.exited();
        assert_stopped(pid);
        assert_stopped(descendant);
    }
}

#[test]
fn valid_heartbeats_extend_liveness_but_cannot_extend_runtime_limit() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = descendant_launch(directory.path());
    launch.policy.heartbeat_timeout_ms = 100;
    launch.policy.max_runtime_ms = 350;
    let mut helper = Helper::new();
    let pid = helper.start(&launch);
    let descendant = wait_file(&directory.path().join("descendant.pid"))
        .parse()
        .unwrap();
    for sequence in 1..=8 {
        helper.send(ControlFrame::Heartbeat {
            binding: launch.binding.clone(),
            sequence,
        });
        thread::sleep(Duration::from_millis(40));
    }
    let observation = helper.terminal();
    assert_eq!(observation.reason, StopReason::RuntimeExpired);
    helper.exited();
    assert_stopped(pid);
    assert_stopped(descendant);
}

#[test]
fn missing_heartbeat_with_open_pipes_cancels_owned_group() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = descendant_launch(directory.path());
    launch.policy.heartbeat_timeout_ms = 150;
    let mut helper = Helper::new();
    let pid = helper.start(&launch);
    let descendant = wait_file(&directory.path().join("descendant.pid"))
        .parse()
        .unwrap();
    let observation = helper.terminal();
    assert_eq!(observation.reason, StopReason::HeartbeatExpired);
    helper.exited();
    assert_stopped(pid);
    assert_stopped(descendant);
}

#[test]
fn stale_binding_duplicate_sequence_and_second_start_revoke_admission() {
    for case in 0..3 {
        let directory = tempfile::tempdir().unwrap();
        let launch = descendant_launch(directory.path());
        let mut helper = Helper::new();
        let pid = helper.start(&launch);
        let descendant = wait_file(&directory.path().join("descendant.pid"))
            .parse()
            .unwrap();
        match case {
            0 => {
                let mut binding = launch.binding.clone();
                binding.scope = RunnerScope::ProjectWriter { generation: 2 };
                helper.send(ControlFrame::Heartbeat {
                    binding,
                    sequence: 1,
                });
            }
            1 => {
                helper.send(ControlFrame::Heartbeat {
                    binding: launch.binding.clone(),
                    sequence: 1,
                });
                helper.send(ControlFrame::Heartbeat {
                    binding: launch.binding.clone(),
                    sequence: 1,
                });
            }
            _ => helper.send(ControlFrame::Start { launch }),
        }
        let observation = helper.terminal();
        assert_eq!(observation.reason, StopReason::ProtocolViolation);
        assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
        helper.exited();
        assert_stopped(pid);
        assert_stopped(descendant);
    }
}

#[test]
fn v5_control_frames_cannot_cross_experiment_attempt_stage_or_purpose() {
    for changed in 0..4 {
        let directory = tempfile::tempdir().unwrap();
        let mut request = launch("while :; do sleep 1; done", directory.path());
        request.protocol_version = QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION;
        request.binding.run_id = Uuid::nil();
        request.binding.action_id = Uuid::nil();
        request.binding.dispatch_id = Uuid::nil();
        let experiment_id = Uuid::new_v4();
        let attempt_id = Uuid::new_v4();
        request.binding.scope = RunnerScope::QualificationExperiment {
            experiment_id,
            attempt_id,
            stage: QualificationExperimentStage::PositiveControl,
        };
        let mut helper = Helper::new();
        let pid = helper.start(&request);
        let mut binding = request.binding.clone();
        binding.scope = match changed {
            0 => RunnerScope::QualificationExperiment {
                experiment_id: Uuid::new_v4(),
                attempt_id,
                stage: QualificationExperimentStage::PositiveControl,
            },
            1 => RunnerScope::QualificationExperiment {
                experiment_id,
                attempt_id: Uuid::new_v4(),
                stage: QualificationExperimentStage::PositiveControl,
            },
            2 => RunnerScope::QualificationExperiment {
                experiment_id,
                attempt_id,
                stage: QualificationExperimentStage::Restricted,
            },
            _ => RunnerScope::RuntimeProbe {
                probe_id: experiment_id,
                purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
            },
        };
        helper.send(ControlFrame::Heartbeat {
            binding,
            sequence: 1,
        });
        let observation = helper.terminal();
        assert_eq!(observation.binding, Some(request.binding));
        assert_eq!(observation.reason, StopReason::ProtocolViolation);
        assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
        assert!(!observation.descendant_quiescence_verified);
        assert!(!observation.workspace_reconciled);
        helper.exited();
        assert_stopped(pid);
    }
}

#[test]
fn malformed_or_oversized_control_and_eof_before_start_never_execute() {
    for bytes in [
        b"not-json\n".to_vec(),
        vec![b'x'; MAX_CONTROL_FRAME_BYTES + 1],
        b"{\"type\":".to_vec(),
    ] {
        let mut helper = Helper::new();
        let _ = helper.input.as_mut().unwrap().write_all(&bytes);
        helper.input.take();
        let observation = helper.terminal();
        assert_eq!(observation.reason, StopReason::ProtocolViolation);
        assert_eq!(observation.effect_outcome, EffectOutcome::NotExecuted);
        assert!(observation.process_id.is_none());
        helper.exited();
    }
    let mut helper = Helper::new();
    helper.input.take();
    assert_eq!(helper.terminal().reason, StopReason::ControlEof);
    helper.exited();
}

#[test]
fn output_is_capped_and_dead_reader_cannot_block_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let mut launch = launch(
        "dd if=/dev/zero bs=1024 count=256 2>/dev/null",
        directory.path(),
    );
    launch.policy.max_output_bytes = 1024;
    let mut helper = Helper::new();
    helper.start(&launch);
    let observation = helper.terminal();
    assert_eq!(
        STANDARD
            .decode(observation.output.stdout_base64)
            .unwrap()
            .len(),
        1024
    );
    assert!(observation.output.discarded_bytes > 0 && !observation.output.capture_complete);
    helper.exited();

    let launch = descendant_launch(directory.path());
    let mut helper = Helper::new();
    let pid = helper.start(&launch);
    let descendant = wait_file(&directory.path().join("descendant.pid"))
        .parse()
        .unwrap();
    helper.output.take(); // Keep control writer open: broken result pipe alone must stop it.
    helper.exited();
    assert_stopped(pid);
    assert_stopped(descendant);
}

#[test]
fn full_unread_result_pipe_does_not_keep_helper_alive() {
    let directory = tempfile::tempdir().unwrap();
    let launch = launch(
        "dd if=/dev/zero bs=1024 count=64 2>/dev/null",
        directory.path(),
    );
    let mut helper = Helper::new();
    helper.start(&launch);
    // Retain the read endpoint without consuming the >64KiB terminal JSON frame.
    helper.exited();
}

#[test]
fn malformed_running_stream_and_truncated_eof_cancel_without_claiming_no_effects() {
    for truncated in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let launch = descendant_launch(directory.path());
        let mut helper = Helper::new();
        let pid = helper.start(&launch);
        let descendant = wait_file(&directory.path().join("descendant.pid"))
            .parse()
            .unwrap();
        helper
            .input
            .as_mut()
            .unwrap()
            .write_all(if truncated { b"{partial" } else { b"{}\n" })
            .unwrap();
        if truncated {
            helper.input.take();
        }
        let observation = helper.terminal();
        assert_eq!(observation.reason, StopReason::ProtocolViolation);
        assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
        helper.exited();
        assert_stopped(pid);
        assert_stopped(descendant);
    }
}

#[test]
fn invalid_launch_is_rejected_and_failed_spawn_does_not_claim_known_effects() {
    let directory = tempfile::tempdir().unwrap();
    for case in 0..6 {
        let mut launch = launch("exit 0", directory.path());
        match case {
            0 => launch.binding.core_generation = 0,
            1 => launch.policy.heartbeat_timeout_ms = 99,
            2 => launch.policy.max_output_bytes = MAX_CAPTURE_BYTES + 1,
            3 => launch.command.program = "relative-command".into(),
            4 => launch.binding.dispatch_id = Uuid::nil(),
            _ => launch.command.program = directory.path().join("missing-fixture-command"),
        }
        let mut helper = Helper::new();
        helper.send(ControlFrame::Start { launch });
        let observation = helper.terminal();
        assert_eq!(
            observation.reason,
            if case == 5 {
                StopReason::SpawnFailed
            } else {
                StopReason::ProtocolViolation
            }
        );
        assert_eq!(
            observation.effect_outcome,
            if case == 5 {
                EffectOutcome::Unknown
            } else {
                EffectOutcome::NotExecuted
            }
        );
        helper.exited();
    }
}

/// Invoked only as a separate process by coordinator_sigkill_stops_owned_group.
#[test]
#[ignore]
fn coordinator_fixture_entry() {
    let Some(directory) = std::env::var_os("CODESWITCH_FIXTURE_COORDINATOR") else {
        return;
    };
    let directory = Path::new(&directory);
    let mut launch = descendant_launch(directory);
    // A 3-second stop assertion must not pass through the heartbeat fallback;
    // this fixture specifically proves channel loss after coordinator SIGKILL.
    launch.policy.heartbeat_timeout_ms = 10_000;
    let mut helper = Helper::new();
    let process_id = helper.start(&launch);
    wait_file(&directory.join("descendant.pid"));
    fs::write(
        directory.join("coordinator-ready.json"),
        serde_json::to_vec(&(helper.child.id(), process_id)).unwrap(),
    )
    .unwrap();
    // A real SIGKILL will close this process's inherited control/result pipes;
    // no destructor, parent cleanup, or cooperative message can perform the stop.
    loop {
        thread::sleep(Duration::from_secs(1));
    }
}

#[test]
fn coordinator_sigkill_stops_owned_group_without_coordinator_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let mut coordinator = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "coordinator_fixture_entry",
            "--ignored",
            "--nocapture",
        ])
        .env_clear()
        .env("CODESWITCH_FIXTURE_COORDINATOR", directory.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let metadata = wait_file(&directory.path().join("coordinator-ready.json"));
    let (helper_pid, process_id): (u32, u32) = serde_json::from_str(&metadata).unwrap();
    let descendant = wait_file(&directory.path().join("descendant.pid"))
        .parse()
        .unwrap();
    coordinator.kill().unwrap();
    let status = coordinator.wait().unwrap();
    use std::os::unix::process::ExitStatusExt;
    assert_eq!(status.signal(), Some(libc::SIGKILL));
    assert_stopped(helper_pid);
    assert_stopped(process_id);
    assert_stopped(descendant);
}

#[test]
fn unread_duplex_output_stops_before_heartbeat_expiry_without_claiming_stream_delivery() {
    let directory = tempfile::tempdir().unwrap();
    let mut action = launch(
        "dd if=/dev/zero bs=1048576 count=32 2>/dev/null; exec /bin/sleep 10",
        directory.path(),
    );
    action.policy.io_mode = RunnerIoMode::Duplex;
    action.policy.heartbeat_timeout_ms = 10_000;
    let mut helper = Helper::new();
    let pid = helper.start(&action);
    // The pipe remains open. Large live protocol output must cause a bounded
    // observer-loss stop; terminal delivery cannot be claimed on this channel.
    let before = Instant::now();
    helper.exited();
    assert!(before.elapsed() < Duration::from_secs(3));
    assert!(!helper.child.try_wait().unwrap().unwrap().success());
    assert_stopped(pid);
}

#[test]
fn duplex_invalid_input_scope_sequence_and_post_close_frames_stop_execution() {
    for case in 0..6 {
        let directory = tempfile::tempdir().unwrap();
        let mut action = launch("exec /bin/sleep 10", directory.path());
        action.policy.io_mode = RunnerIoMode::Duplex;
        let mut helper = Helper::new();
        let pid = helper.start(&action);
        let mut binding = action.binding.clone();
        let (sequence, bytes_base64) = match case {
            0 => (1, String::new()),
            1 => (1, "invalid!".into()),
            2 => (1, STANDARD.encode(vec![b'x'; MAX_IO_CHUNK_BYTES + 1])),
            3 => {
                binding.scope = RunnerScope::Supervisor { generation: 1 };
                (1, STANDARD.encode(b"x"))
            }
            4 => (2, STANDARD.encode(b"x")),
            _ => {
                helper.send(ControlFrame::CloseInput {
                    binding: binding.clone(),
                    sequence: 1,
                });
                (2, STANDARD.encode(b"x"))
            }
        };
        helper.send(ControlFrame::Input {
            binding,
            sequence,
            bytes_base64,
        });
        let observation = loop {
            match helper.frame() {
                ResultFrame::Terminal { observation } => break observation,
                ResultFrame::InputClosed { .. } if case == 5 => {}
                other => panic!("unexpected event for invalid input: {other:?}"),
            }
        };
        assert_eq!(
            observation.reason,
            StopReason::ProtocolViolation,
            "case {case}"
        );
        assert_eq!(observation.effect_outcome, EffectOutcome::Unknown);
        helper.exited();
        assert_stopped(pid);
    }
}
