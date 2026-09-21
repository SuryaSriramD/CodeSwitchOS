#![cfg(unix)]
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_runner::*;
use std::{
    collections::BTreeMap,
    path::Path,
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
            scope: RunnerScope::Supervisor { generation: 1 },
            authority_digest: "c".repeat(64),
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
            io_mode: RunnerIoMode::Duplex,
        },
    }
}
fn real(launch: RunnerLaunch) -> RunnerClient {
    RunnerClient::launch(Path::new(env!("CARGO_BIN_EXE_codeswitch-runner")), launch).unwrap()
}
fn started(client: &mut RunnerClient) -> u32 {
    loop {
        match client.poll(Duration::from_millis(100)).unwrap() {
            ClientPoll::Pending => {}
            ClientPoll::Started { process_id } => return process_id,
            other => panic!("unexpected before start: {other:?}"),
        }
    }
}
#[derive(Default)]
struct Observed {
    sequence: u64,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    written: Vec<(u64, usize)>,
    closed: Option<u64>,
}
impl Observed {
    fn take(&mut self, event: ClientPoll) -> Option<TerminalObservation> {
        let sequence = match event {
            ClientPoll::Output {
                sequence,
                stream,
                bytes,
            } => {
                assert!(!bytes.is_empty() && bytes.len() <= MAX_IO_CHUNK_BYTES);
                match stream {
                    OutputStream::Stdout => self.stdout.extend(bytes),
                    OutputStream::Stderr => self.stderr.extend(bytes),
                }
                sequence
            }
            ClientPoll::InputWritten {
                sequence,
                control_sequence,
                byte_count,
            } => {
                self.written.push((control_sequence, byte_count));
                sequence
            }
            ClientPoll::InputClosed {
                sequence,
                control_sequence,
            } => {
                assert!(self.closed.replace(control_sequence).is_none());
                sequence
            }
            ClientPoll::Terminal(terminal) => {
                assert_eq!(
                    terminal.stream.as_ref().unwrap().last_sequence,
                    self.sequence
                );
                return Some(*terminal);
            }
            ClientPoll::Pending => return None,
            other => panic!("unexpected event: {other:?}"),
        };
        assert_eq!(sequence, self.sequence + 1);
        self.sequence = sequence;
        None
    }
    fn finish(&mut self, client: &mut RunnerClient) -> TerminalObservation {
        let deadline = Instant::now() + Duration::from_secs(7);
        loop {
            if let Some(terminal) = self.take(client.poll(Duration::from_millis(100)).unwrap()) {
                return terminal;
            }
            assert!(Instant::now() < deadline);
        }
    }
    fn ready(&mut self, client: &mut RunnerClient) {
        while self.stdout != b"ready\n" {
            assert!(self
                .take(client.poll(Duration::from_millis(100)).unwrap())
                .is_none());
        }
    }
}
fn assert_stopped(pid: u32) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while unsafe { libc::kill(pid as i32, 0) } == 0 {
        assert!(Instant::now() < deadline, "fixture process not stopped");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn actual_duplex_roundtrip_observes_incremental_output_writes_and_ordered_eof() {
    let directory = tempfile::tempdir().unwrap();
    let action = launch("printf 'ready\\n'; while IFS= read -r line; do printf 'reply:%s\\n' \"$line\"; printf 'error:%s\\n' \"$line\" >&2; done; printf 'eof\\n'", directory.path());
    let binding = action.binding.clone();
    let mut client = real(action);
    started(&mut client);
    let mut observed = Observed::default();
    observed.ready(&mut client);
    let first = client.write_input(b"{\"message\":\"first").unwrap();
    let second = client.write_input(b"\"}\nsecond\n").unwrap();
    // Actual output arrives while the child is still waiting for further input.
    while !observed.stdout.ends_with(b"second\n") {
        assert!(observed
            .take(client.poll(Duration::from_millis(100)).unwrap())
            .is_none());
    }
    let close = client.close_input().unwrap();
    assert_eq!(
        client.write_input(b"forbidden\n").unwrap_err(),
        ClientError::InvalidInput
    );
    let terminal = observed.finish(&mut client);
    assert_eq!(terminal.binding, Some(binding));
    assert_eq!(terminal.reason, StopReason::ProcessExited);
    assert_eq!(terminal.exit_code, Some(0));
    assert_eq!(observed.written, vec![(first, 17), (second, 10)]);
    assert_eq!(observed.closed, Some(close));
    assert_eq!(
        observed.stdout,
        b"ready\nreply:{\"message\":\"first\"}\nreply:second\neof\n"
    );
    assert_eq!(
        observed.stderr,
        b"error:{\"message\":\"first\"}\nerror:second\n"
    );
    assert_eq!(
        STANDARD.decode(&terminal.output.stdout_base64).unwrap(),
        observed.stdout
    );
    let stream = terminal.stream.unwrap();
    assert!(stream.complete && stream.input_closed);
    assert_eq!(stream.input_bytes, 27);
    assert_eq!(stream.stdout_bytes, observed.stdout.len() as u64);
    assert_eq!(stream.stderr_bytes, observed.stderr.len() as u64);
    assert_eq!(terminal.effect_outcome, EffectOutcome::Unknown);
    assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
}

#[test]
fn full_protocol_output_exceeds_terminal_capture_without_losing_stream_bytes() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = real(launch(
        "IFS= read -r input; dd if=/dev/zero bs=1024 count=512 2>/dev/null; printf 'finished' >&2",
        directory.path(),
    ));
    started(&mut client);
    client.write_input(b"go\n").unwrap();
    let mut observed = Observed::default();
    let terminal = observed.finish(&mut client);
    assert_eq!(terminal.reason, StopReason::ProcessExited);
    assert_eq!(terminal.exit_code, Some(0));
    assert_eq!(observed.stdout, vec![0; 512 * 1024]);
    assert_eq!(observed.stderr, b"finished");
    let stream = terminal.stream.unwrap();
    assert!(stream.complete);
    assert_eq!(stream.stdout_bytes, 512 * 1024);
    assert_eq!(stream.stderr_bytes, 8);
    assert!(!terminal.output.capture_complete);
    assert_eq!(
        terminal.output.discarded_bytes,
        512 * 1024 + 8 - MAX_CAPTURE_BYTES as u64
    );
}

#[test]
fn large_terminal_survives_bounded_reader_gap_after_input_eof() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = real(launch(
        "dd if=/dev/zero bs=1024 count=80 2>/dev/null; while IFS= read -r line; do :; done",
        directory.path(),
    ));
    let pid = started(&mut client);
    let mut observed = Observed::default();
    let deadline = Instant::now() + Duration::from_secs(3);
    while observed.stdout.len() < 80 * 1024 {
        assert!(observed
            .take(client.poll(Duration::from_millis(100)).unwrap())
            .is_none());
        assert!(Instant::now() < deadline);
    }
    let close = client.close_input().unwrap();
    while observed.closed.is_none() {
        assert!(observed
            .take(client.poll(Duration::from_millis(100)).unwrap())
            .is_none());
        assert!(Instant::now() < deadline);
    }
    // Simulate bounded core validation between reads. The process has received
    // EOF; its >64 KiB encoded terminal cannot fit in one result-pipe read.
    // This gap is below the configured 500 ms heartbeat, but exceeds the live
    // output backpressure limit. Final evidence needs its own delivery window.
    thread::sleep(Duration::from_millis(300));
    let terminal = observed.finish(&mut client);
    assert_eq!(terminal.reason, StopReason::ProcessExited);
    assert_eq!(terminal.exit_code, Some(0));
    assert_eq!(observed.stdout, vec![0; 80 * 1024]);
    assert!(observed.stderr.is_empty() && observed.written.is_empty());
    assert_eq!(observed.closed, Some(close));
    assert_eq!(
        STANDARD.decode(&terminal.output.stdout_base64).unwrap(),
        vec![0; MAX_CAPTURE_BYTES]
    );
    assert!(!terminal.output.capture_complete);
    assert_eq!(
        terminal.output.discarded_bytes,
        80 * 1024 - MAX_CAPTURE_BYTES as u64
    );
    let stream = terminal.stream.unwrap();
    assert!(stream.complete && stream.input_closed);
    assert_eq!(stream.stdout_bytes, 80 * 1024);
    assert_eq!(stream.input_bytes, 0);
    assert!(!terminal.descendant_quiescence_verified && !terminal.workspace_reconciled);
    assert_stopped(pid);
}

#[test]
fn blocked_child_stdin_does_not_starve_heartbeats_and_stops_at_input_deadline() {
    let directory = tempfile::tempdir().unwrap();
    let mut action = launch("trap '' TERM; exec /bin/sleep 10", directory.path());
    action.policy.heartbeat_timeout_ms = 120;
    let mut client = real(action);
    let pid = started(&mut client);
    let before = Instant::now();
    let chunk = vec![b'x'; MAX_IO_CHUNK_BYTES];
    for _ in 0..8 {
        client.write_input(&chunk).unwrap();
    }
    let mut observed = Observed::default();
    let terminal = observed.finish(&mut client);
    assert_eq!(terminal.reason, StopReason::InputBackpressure);
    assert!(before.elapsed() < Duration::from_secs(3));
    let stream = terminal.stream.unwrap();
    assert!(stream.input_bytes < 8 * MAX_IO_CHUNK_BYTES as u64);
    assert!(
        stream.input_bytes
            >= observed
                .written
                .iter()
                .map(|(_, count)| *count as u64)
                .sum()
    );
    assert!(!stream.input_closed && observed.closed.is_none());
    assert_stopped(pid);
}

#[test]
fn cancellation_and_drop_stop_duplex_children_with_blocked_input_or_live_output() {
    for cancel in [true, false] {
        let directory = tempfile::tempdir().unwrap();
        let mut client = real(launch(
            if cancel {
                "trap '' TERM; exec /bin/sleep 10"
            } else {
                "while :; do printf 'output'; done"
            },
            directory.path(),
        ));
        let pid = started(&mut client);
        if cancel {
            for _ in 0..8 {
                client.write_input(&vec![b'x'; MAX_IO_CHUNK_BYTES]).unwrap();
            }
            let before = Instant::now();
            client.cancel().unwrap();
            assert!(before.elapsed() < Duration::from_millis(250));
            let terminal = Observed::default().finish(&mut client);
            assert_eq!(terminal.reason, StopReason::StopRequested);
            assert!(!terminal.stream.unwrap().input_closed);
        }
        drop(client);
        assert_stopped(pid);
    }
}

#[test]
fn child_closing_stdin_reports_failure_without_a_false_write_observation() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = real(launch(
        "exec 0<&-; printf 'ready\\n'; exec /bin/sleep 10",
        directory.path(),
    ));
    let pid = started(&mut client);
    let mut observed = Observed::default();
    observed.ready(&mut client);
    client.write_input(b"unread request\n").unwrap();
    let terminal = observed.finish(&mut client);
    assert_eq!(terminal.reason, StopReason::InputClosed);
    assert!(observed.written.is_empty() && observed.closed.is_none());
    assert_eq!(terminal.stream.unwrap().input_bytes, 0);
    assert_stopped(pid);
}
