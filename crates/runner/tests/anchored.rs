#![cfg(unix)]
//! Actual private helper/child processes with synthetic commands. No providers.
use base64::{engine::general_purpose::STANDARD, Engine};
use codeswitch_runner::*;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            fs::{symlink, MetadataExt},
            process::CommandExt,
        },
    },
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant, UNIX_EPOCH},
};
use uuid::Uuid;

fn launch(root: &Path, script: &str, io_mode: RunnerIoMode) -> RunnerLaunch {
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
            authority_digest: "c".repeat(64),
        },
        command: RunnerCommand {
            program: "/bin/sh".into(),
            arguments: vec!["-c".into(), script.into()],
            working_directory: root.into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: 3000,
            stop_grace_ms: 50,
            max_output_bytes: MAX_CAPTURE_BYTES,
            io_mode,
        },
    }
}
fn helper() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_codeswitch-runner"))
}

fn terminal(client: &mut RunnerClient) -> TerminalObservation {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let ClientPoll::Terminal(result) = client.poll(Duration::from_millis(50)).unwrap() {
            return *result;
        }
        assert!(Instant::now() < deadline);
    }
}

#[test]
fn anchored_helper_uses_exact_directory_and_keeps_requested_launch_metadata() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = File::open(temporary.path()).unwrap();
    let request = launch(
        temporary.path(),
        "printf held > result; printf observed",
        RunnerIoMode::TerminalCapture,
    );
    let mut client =
        RunnerClient::launch_anchored(helper(), request.clone(), directory.as_fd()).unwrap();
    assert_eq!(
        serde_json::to_value(client.launch_spec()).unwrap(),
        serde_json::to_value(request).unwrap()
    );
    let identity = client.directory_identity().unwrap();
    assert_eq!(identity.device, directory.metadata().unwrap().dev());
    assert_eq!(identity.inode, directory.metadata().unwrap().ino());
    let result = terminal(&mut client);
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(
        STANDARD.decode(result.output.stdout_base64).unwrap(),
        b"observed"
    );
    assert_eq!(fs::read(temporary.path().join("result")).unwrap(), b"held");
    assert!(!result.descendant_quiescence_verified && !result.workspace_reconciled);
    assert_eq!(result.effect_outcome, EffectOutcome::Unknown);
}

#[test]
fn anchored_duplex_keeps_child_input_receipts() {
    let temporary = tempfile::tempdir().unwrap();
    let directory = File::open(temporary.path()).unwrap();
    let mut client = RunnerClient::launch_anchored(
        helper(),
        launch(temporary.path(), "cat", RunnerIoMode::Duplex),
        directory.as_fd(),
    )
    .unwrap();
    while !matches!(
        client.poll(Duration::from_millis(20)).unwrap(),
        ClientPoll::Started { .. }
    ) {}
    let sequence = client.write_input(b"actual child bytes\n").unwrap();
    client.close_input().unwrap();
    let mut observed = Vec::new();
    let mut received = false;
    let result = loop {
        match client.poll(Duration::from_millis(50)).unwrap() {
            ClientPoll::InputWritten {
                control_sequence,
                byte_count,
                ..
            } => {
                assert_eq!(control_sequence, sequence);
                assert_eq!(byte_count, 19);
                received = true;
            }
            ClientPoll::Output {
                stream: OutputStream::Stdout,
                bytes,
                ..
            } => observed.extend(bytes),
            ClientPoll::Terminal(result) => break result,
            _ => {}
        }
    };
    assert!(received);
    assert_eq!(observed, b"actual child bytes\n");
    assert!(result.stream.unwrap().complete);
}

#[test]
fn wrong_object_leaf_symlink_and_replaced_path_are_rejected_before_launch() {
    let temporary = tempfile::tempdir().unwrap();
    let root = temporary.path().join("workspace");
    let sibling = temporary.path().join("sibling");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&sibling).unwrap();
    let directory = File::open(&root).unwrap();
    let request = launch(
        &root,
        "printf unexpected > result",
        RunnerIoMode::TerminalCapture,
    );
    assert!(matches!(
        RunnerClient::launch_anchored(
            helper(),
            request.clone(),
            File::open(&sibling).unwrap().as_fd()
        ),
        Err(ClientError::InvalidLaunch)
    ));
    let moved = temporary.path().join("moved");
    fs::rename(&root, &moved).unwrap();
    symlink(&moved, &root).unwrap();
    assert!(matches!(
        RunnerClient::launch_anchored(helper(), request.clone(), directory.as_fd()),
        Err(ClientError::InvalidLaunch)
    ));
    fs::remove_file(&root).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(matches!(
        RunnerClient::launch_anchored(helper(), request, directory.as_fd()),
        Err(ClientError::InvalidLaunch)
    ));
    assert!(!root.join("result").exists() && !moved.join("result").exists());
}

// Send a private anchored frame ourselves to exercise the helper's independent
// descriptor validation. The supplied FD is an actual inherited directory.
fn raw_helper(
    root: &Path,
    wrong_identity: bool,
    replace_after_spawn: bool,
    script: &str,
) -> Vec<ResultFrame> {
    let directory = File::open(root).unwrap();
    let metadata = directory.metadata().unwrap();
    let fd = directory.as_raw_fd();
    let identity = RunnerDirectoryIdentity {
        device: metadata.dev(),
        inode: metadata.ino() + u64::from(wrong_identity),
        created_ns: metadata
            .created()
            .unwrap()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            .try_into()
            .unwrap(),
    };
    let mut command = Command::new(helper());
    command
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        command.pre_exec(move || {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = command.spawn().unwrap();
    if replace_after_spawn {
        fs::rename(root, root.with_extension("original")).unwrap();
        fs::create_dir(root).unwrap();
    }
    let frame = ControlFrame::StartAnchored {
        launch: launch(
            root,
            &script.replace("ANCHOR_FD", &fd.to_string()),
            RunnerIoMode::TerminalCapture,
        ),
        directory: InheritedDirectory {
            descriptor: fd,
            identity,
        },
    };
    let mut input = child.stdin.take().unwrap();
    input.write_all(&encode_control(&frame).unwrap()).unwrap();
    let frames: Vec<ResultFrame> = BufReader::new(child.stdout.take().unwrap())
        .lines()
        .map(|line| serde_json::from_str(&line.unwrap()).unwrap())
        .collect();
    drop(input);
    assert!(child.wait().unwrap().success());
    frames
}

#[test]
fn helper_rejects_changed_path_and_forged_descriptor_identity_without_spawn() {
    for replace in [false, true] {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("workspace");
        fs::create_dir(&root).unwrap();
        let frames = raw_helper(&root, !replace, replace, "printf unexpected > result");
        assert!(!frames
            .iter()
            .any(|frame| matches!(frame, ResultFrame::Started { .. })));
        assert!(frames.iter().any(|frame| matches!(frame, ResultFrame::Terminal { observation } if observation.reason == StopReason::ProtocolViolation && observation.effect_outcome == EffectOutcome::NotExecuted)));
        assert!(!root.join("result").exists());
    }
}

#[test]
fn helper_closes_inherited_directory_descriptor_before_provider_exec() {
    let temporary = tempfile::tempdir().unwrap();
    let frames = raw_helper(
        temporary.path(),
        false,
        false,
        "test ! -e /dev/fd/ANCHOR_FD && printf closed",
    );
    let result = frames
        .into_iter()
        .find_map(|frame| match frame {
            ResultFrame::Terminal { observation } => Some(observation),
            _ => None,
        })
        .unwrap();
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(
        STANDARD.decode(result.output.stdout_base64).unwrap(),
        b"closed"
    );
}
