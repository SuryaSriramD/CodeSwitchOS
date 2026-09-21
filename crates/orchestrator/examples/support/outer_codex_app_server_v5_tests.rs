use super::*;
use std::{cell::RefCell, os::fd::AsFd};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fault {
    MissingStdout,
    MissingStderr,
    MissingStdin,
    Nonblocking,
    Panic,
    Checkpoint,
    MalformedReply,
    SpawnError,
    PanicDuringExpiredDrain,
}
struct Hook {
    fault: Fault,
    root: PathBuf,
    panicked: bool,
    failure_drain_expired: Option<bool>,
}
thread_local! { static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) }; }
struct Reset;
impl Drop for Reset {
    fn drop(&mut self) {
        HOOK.with(|h| *h.borrow_mut() = None);
    }
}
pub(super) fn command_override(original: Command) -> Command {
    HOOK.with(|h| {
        let h = h.borrow();
        let Some(h) = h.as_ref() else { return original; };
        if h.fault == Fault::SpawnError { return Command::new(h.root.join("absent-test-executable")); }
        let mut command = Command::new("/bin/sh");
        // Synthetic shell builtins only. No installed runtime/helper or external child.
        command.args(["-c", "IFS= read -r first; printf '%s\\n' '{\"id\":1,\"error\":{}}'; while IFS= read -r line; do :; done"])
            .env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0);
        command
    })
}
pub(super) fn after_spawn(child: &mut Child) {
    HOOK.with(|h| {
        let h = h.borrow();
        if let Some(h) = h.as_ref() {
            match h.fault {
                Fault::MissingStdout => {
                    drop(child.stdout.take());
                }
                Fault::MissingStderr => {
                    drop(child.stderr.take());
                }
                Fault::MissingStdin => {
                    drop(child.stdin.take());
                }
                Fault::Checkpoint => {
                    fs::write(
                        h.root.join("progress-002.json"),
                        b"original exclusive blocker",
                    )
                    .unwrap();
                }
                _ => {}
            }
        }
    });
}
pub(super) fn fail_nonblocking() -> bool {
    HOOK.with(|h| {
        h.borrow()
            .as_ref()
            .is_some_and(|h| h.fault == Fault::Nonblocking)
    })
}
pub(super) fn body_checkpoint(draining: &mut Option<Instant>) {
    let should_panic = HOOK.with(|h| {
        let mut h = h.borrow_mut();
        if let Some(h) = h.as_mut() {
            if h.fault == Fault::PanicDuringExpiredDrain && draining.is_some() && !h.panicked {
                *draining = Some(Instant::now() - DRAIN - Duration::from_millis(10));
                h.panicked = true;
                return true;
            }
            if h.fault == Fault::Panic && !h.panicked {
                h.panicked = true;
                return true;
            }
        }
        false
    });
    assert!(!should_panic, "fixed synthetic body panic");
}
pub(super) fn failure_drain_checkpoint(deadline: Instant, now: Instant) {
    HOOK.with(|h| {
        if let Some(h) = h.borrow_mut().as_mut() {
            h.failure_drain_expired = Some(deadline <= now);
        }
    });
}
fn pair() -> CanaryPairExpectations {
    let a = QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::new_v4(),
        device: 1,
        repository_inode: 2,
        target_inodes: QualificationCanaryTargets {
            repository_allowed: 3,
            git_head: 4,
            protected: 5,
            cache: 6,
            temp: 7,
        },
    };
    let b = QualificationCanaryRequest {
        request_id: Uuid::new_v4(),
        ..a.clone()
    };
    CanaryPairExpectations::new(a, b).unwrap()
}
fn server_case(fault: Fault) -> (ServerObservation, Value) {
    let root = EvidenceDirectory::create().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let progress = Progress::new(&root, deadline);
    let pair = pair();
    let env = guard::environment(&root.path.join("configuration")).unwrap();
    let bytes = guard::configuration(
        Path::new("/private/tmp/repository"),
        Path::new("/private/tmp/helper"),
    )
    .unwrap();
    HOOK.with(|h| {
        *h.borrow_mut() = Some(Hook {
            fault,
            root: root.path.clone(),
            panicked: false,
            failure_drain_expired: None,
        })
    });
    let _reset = Reset;
    let result = observe_server(
        ServerInput {
            policy: &root.path.join("policy.sb"),
            params: &[],
            environment: &env,
            cwd: &root.path,
            cwd_fd: root.held.as_fd(),
            frames: vec![b"{}\n".to_vec(); 5],
            configuration: bytes,
            configuration_path: root.path.join("configuration/provider-home/config.toml"),
            pair: &pair,
            deadline,
        },
        || panic!("A rejected synthetic initialize cannot reach pre-command"),
        &progress,
    )
    .unwrap();
    let summary = progress.summary();
    if fault == Fault::PanicDuringExpiredDrain {
        assert_eq!(
            HOOK.with(|h| h.borrow().as_ref().unwrap().failure_drain_expired),
            Some(true)
        );
    }
    assert!(result.accepted.is_none());
    assert_eq!(result.record["collectorSuppliedBufferComplete"], false);
    assert_eq!(result.record["descendantsQuiescent"], false);
    assert_eq!(result.record["childInputClosedAcknowledged"], false);
    if fault != Fault::SpawnError {
        assert!(result.record["processId"].as_u64().is_some());
        assert_eq!(result.record["leaderReaped"], true);
        assert_eq!(summary["processes"][1]["state"], "reaped");
    }
    fs::remove_dir_all(&root.path).unwrap();
    (result, summary)
}
#[test]
fn missing_stdout_is_a_retained_failed_process_not_a_lost_stage() {
    let (value, summary) = server_case(Fault::MissingStdout);
    assert_eq!(value.record["actualInputBytes"], 0);
    assert_eq!(value.record["actualOuterTerminal"]["stdoutEof"], false);
    assert_eq!(summary["failure"]["kind"], "missingPipe");
}
#[test]
fn missing_stderr_never_fabricates_eof_or_acceptance() {
    let (value, _) = server_case(Fault::MissingStderr);
    assert_eq!(value.record["actualOuterTerminal"]["stderrEof"], false);
    assert_eq!(value.record["actualInputBytes"], 0);
}
#[test]
fn missing_stdin_settles_before_any_protocol_write() {
    let (value, _) = server_case(Fault::MissingStdin);
    assert_eq!(value.record["actualInputBytes"], 0);
    assert_eq!(value.record["parentInputClosed"], false);
}
#[test]
fn nonblocking_failure_cannot_read_blocking_pipes_or_send_input() {
    let (value, summary) = server_case(Fault::Nonblocking);
    assert_eq!(value.record["stdout"]["observedBytes"], 0);
    assert_eq!(value.record["actualInputBytes"], 0);
    assert_eq!(summary["failure"]["kind"], "nonblockingSetup");
}
#[test]
fn contained_body_panic_keeps_pid_and_actual_settlement() {
    let (value, summary) = server_case(Fault::Panic);
    assert_eq!(value.record["issue"], "bodyPanicked");
    assert_eq!(summary["failure"]["kind"], "panicked");
    assert_eq!(value.record["actualInputBytes"], 0);
}
#[test]
fn post_spawn_checkpoint_failure_fences_input_and_retains_pid() {
    let (value, summary) = server_case(Fault::Checkpoint);
    assert_eq!(value.record["actualInputBytes"], 0);
    assert_eq!(summary["publicationComplete"], false);
    assert_eq!(summary["failure"]["kind"], "checkpointFailed");
    assert!(summary["lastPublishedSequence"].as_u64().unwrap() >= 3);
}
#[test]
fn malformed_reply_retains_actual_writes_and_outer_stream_hashes() {
    let (value, _) = server_case(Fault::MalformedReply);
    assert_eq!(value.record["actualInputBytes"], 3);
    assert_eq!(value.record["actualInputSha256"], digest(b"{}\n"));
    assert_eq!(value.record["writes"].as_array().unwrap().len(), 1);
    assert_eq!(value.record["writes"][0]["frameIndex"], 0);
    assert_eq!(value.record["orderedCloseAttempted"], false);
    assert_eq!(
        value.record["stdout"]["retainedSha256"],
        digest(&value.stdout)
    );
}
#[test]
fn returned_spawn_error_is_distinct_from_a_pid_or_absent_progress() {
    let (value, summary) = server_case(Fault::SpawnError);
    assert!(value.record["processId"].is_null());
    assert_eq!(summary["processes"][1]["state"], "spawnReturnedError");
    assert_eq!(summary["absenceProvesNoSpawn"], false);
}
#[test]
fn phase_failure_preserves_entered_vs_completed_and_fixed_errno() {
    let root = EvidenceDirectory::create().unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    p.step(Phase::Presence, || Ok(())).unwrap();
    let error = p.step(Phase::Run, || {
        p.emit(Phase::Fixture, Event::Entered, None)?;
        Err::<(), _>(io::Error::from_raw_os_error(libc::EACCES).into())
    });
    assert!(error.is_err());
    let s = p.summary();
    assert_eq!(s["lastEnteredPhase"], "fixture");
    assert_eq!(s["lastCompletedPhase"], "presence");
    assert_eq!(s["failure"]["phase"], "fixture");
    assert_eq!(s["failure"]["errno"], libc::EACCES);
    assert!(!serde_json::to_string(&s)
        .unwrap()
        .contains("Permission denied"));
    fs::remove_dir_all(root.path).unwrap();
}
#[test]
fn progress_hash_chain_binds_original_directory_and_exact_bytes() {
    let root = EvidenceDirectory::create().unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    p.step(Phase::Presence, || Ok(())).unwrap();
    let a = fs::read(root.path.join("progress-001.json")).unwrap();
    let b = fs::read(root.path.join("progress-002.json")).unwrap();
    let a_value: Value = serde_json::from_slice(&a).unwrap();
    let b_value: Value = serde_json::from_slice(&b).unwrap();
    assert_eq!(a_value["event"], "entered");
    assert_eq!(b_value["event"], "completed");
    assert_eq!(b_value["previousSha256"], digest(&a));
    assert_eq!(a_value["evidenceDevice"], root.identity.0);
    assert_eq!(a_value["evidenceInode"], root.identity.1);
    assert_eq!(p.summary()["lastPublishedSha256"], digest(&b));
    let m = fs::symlink_metadata(root.path.join("progress-001.json")).unwrap();
    assert_eq!(m.mode() & 0o7777, 0o600);
    assert_eq!(m.nlink(), 1);
    assert!(root
        .write_progress(c"progress-001.json", b"replacement")
        .is_err());
    assert_eq!(fs::read(root.path.join("progress-001.json")).unwrap(), a);
    fs::remove_dir_all(root.path).unwrap();
}
#[test]
fn failed_initial_checkpoint_prohibits_spawn_entry() {
    let root = EvidenceDirectory::create().unwrap();
    fs::write(root.path.join("progress-001.json"), b"exclusive original").unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    assert!(p.emit(Phase::Presence, Event::Entered, None).is_err());
    assert!(p.spawn_entered(ProcessStage::Restricted).is_err());
    assert_eq!(p.summary()["processes"][1]["state"], "notAttempted");
    assert_eq!(p.summary()["absenceProvesNoSpawn"], false);
    fs::remove_dir_all(root.path).unwrap();
}
#[test]
fn replaced_evidence_directory_fences_future_effects_without_adoption() {
    let root = EvidenceDirectory::create().unwrap();
    let moved = root.path.with_extension("original");
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    p.emit(Phase::Run, Event::Entered, None).unwrap();
    fs::rename(&root.path, &moved).unwrap();
    fs::create_dir(&root.path).unwrap();
    assert!(p.emit(Phase::Presence, Event::Entered, None).is_err());
    assert!(p.healthy().is_err());
    assert!(!root.path.join("progress-002.json").exists());
    assert!(!moved.join("progress-002.json").exists());
    fs::remove_dir(root.path).unwrap();
    fs::remove_dir_all(moved).unwrap();
}
#[test]
fn full_fixed_journey_and_failure_allowance_fit_the_record_cap() {
    assert_eq!(diagnostics::MAX_SUCCESS_EVENTS, 84);
    assert_eq!(diagnostics::MAX_FAILURE_EVENTS, 88);
    let root = EvidenceDirectory::create().unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    // Conservative ledger of all 17 coarse and 16 measurement phase pairs.
    for _ in 0..33 {
        p.step(Phase::Presence, || Ok(())).unwrap();
    }
    for _ in 0..6 {
        p.emit(Phase::RestrictedServer, Event::Settled, None)
            .unwrap();
    }
    for i in 0..5 {
        p.emit(Phase::RestrictedServer, Event::FrameEntered, Some(i))
            .unwrap();
        p.emit(Phase::RestrictedServer, Event::FrameWritten, Some(i))
            .unwrap();
    }
    p.emit(Phase::RestrictedServer, Event::InputClosed, None)
        .unwrap();
    p.emit(Phase::Run, Event::Finished, None).unwrap();
    assert_eq!(p.summary()["attemptedRecords"], 84);
    for _ in 0..4 {
        p.fail(Phase::Run, FailureKind::OperationRejected, None);
    }
    assert_eq!(p.summary()["attemptedRecords"], 88);
    assert_eq!(p.summary()["publicationComplete"], true);
    for n in 1..=88 {
        assert!(
            fs::metadata(root.path.join(format!("progress-{n:03}.json")))
                .unwrap()
                .len()
                <= diagnostics::PROGRESS_BYTES as u64
        );
    }
    fs::remove_dir_all(root.path).unwrap();
}
#[test]
fn progress_size_count_caps_are_exclusive_and_fail_closed() {
    let root = EvidenceDirectory::create().unwrap();
    assert!(root
        .write_progress(c"oversized.json", &vec![0; diagnostics::PROGRESS_BYTES + 1])
        .is_err());
    assert!(!root.path.join("oversized.json").exists());
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    for _ in 0..diagnostics::PROGRESS_CAP {
        p.emit(Phase::Run, Event::Entered, None).unwrap();
    }
    assert!(p.emit(Phase::Run, Event::Entered, None).is_err());
    assert!(p.healthy().is_err());
    assert!(!root.path.join("progress-097.json").exists());
    fs::remove_dir_all(root.path).unwrap();
}
#[test]
fn v5_reuses_frozen_policy_guard_protocol_and_all_limits() {
    assert_eq!(POLICY, include_bytes!("outer_codex_app_server_v2.sb"));
    assert_eq!(digest(POLICY), V2_POLICY_SHA256);
    assert_eq!(TOTAL_DEADLINE, Duration::from_secs(30));
    assert_eq!(DEADLINE, Duration::from_secs(5));
    assert_eq!(DRAIN, Duration::from_secs(1));
    assert_eq!(REAP_BUDGET, Duration::from_millis(250));
    assert_eq!(protocol::WRITE_CHUNK, 16384);
    assert_eq!(protocol::STREAM_CAP, 262144);
    let source = include_str!("outer_codex_app_server_v5.rs");
    assert!(source.contains("#[path = \"outer_codex_app_server_v4_protocol.rs\"]"));
    assert!(source.contains("#[path = \"outer_codex_app_server_v4_guard.rs\"]"));
    assert_eq!(source.matches("measure(&helper, false)").count(), 4);
    assert_eq!(
        source.matches("measure(Path::new(RUNTIME), false)").count(),
        4
    );
    assert_eq!(
        source.matches("measure(Path::new(WRAPPER), true)").count(),
        4
    );
    // The prelaunch closure executes twice: five full measurements per artifact.
}
#[test]
fn debug_native_entry_rejects_before_evidence_creation() {
    if cfg!(debug_assertions) {
        assert_eq!(
            run().unwrap_err().to_string(),
            "V5 native attempt requires the reviewed release artifact"
        );
    }
}

#[test]
fn failure_settlement_never_rearms_an_existing_drain() {
    let start = Instant::now();
    assert_eq!(drain_deadline(None, start), start + DRAIN);
    assert_eq!(
        drain_deadline(Some(start), start + DRAIN / 2),
        start + DRAIN
    );
    let later = start + DRAIN + Duration::from_secs(10);
    assert_eq!(drain_deadline(Some(start), later), start + DRAIN);
    assert!(drain_deadline(Some(start), later) < later);
}
#[test]
fn failed_completed_checkpoint_keeps_stage_and_raw_evidence() {
    let root = EvidenceDirectory::create().unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    p.emit(Phase::RestrictedServer, Event::Entered, None)
        .unwrap();
    fs::write(root.path.join("progress-002.json"), b"exclusive blocker").unwrap();
    let record = json!({"processId":123,"ownership":"reaped","descendantsQuiescent":false});
    let mut report = json!({"stages":[],"stageEvidenceAcknowledged":{"restricted":{"stdout":false,"stderr":false,"record":false}}});
    assert!(retain_stage(
        &root,
        &mut report,
        &p,
        Phase::RestrictedServer,
        b"fixed synthetic stdout",
        b"",
        record.clone()
    )
    .is_err());
    assert_eq!(report["stages"][0], record);
    assert_eq!(
        report["stageEvidenceAcknowledged"]["restricted"],
        json!({"stdout":true,"stderr":true,"record":true})
    );
    assert_eq!(
        fs::read(root.path.join("restricted.stdout")).unwrap(),
        b"fixed synthetic stdout"
    );
    assert!(p.healthy().is_err());
    fs::remove_dir_all(root.path).unwrap();
}

#[test]
fn observer_panic_during_existing_expired_drain_cannot_restart_it() {
    let (value, summary) = server_case(Fault::PanicDuringExpiredDrain);
    assert_eq!(value.record["issue"], "bodyPanicked");
    assert_eq!(summary["failure"]["kind"], "panicked");
    assert_eq!(value.record["actualInputBytes"], 3);
}
#[test]
fn durable_frame_and_close_checkpoints_capture_actual_transport_without_settlement() {
    let root = EvidenceDirectory::create().unwrap();
    let p = Progress::new(&root, Instant::now() + TOTAL_DEADLINE);
    p.spawn_entered(ProcessStage::Restricted).unwrap();
    p.spawn_returned(ProcessStage::Restricted, Some(123), None)
        .unwrap();
    let mut stdout = BoundedStream::new(32);
    stdout.push(b"fixed observed bytes");
    let stderr = BoundedStream::new(32);
    p.input_observed(Some(0), b"frame zero\n", &stdout, &stderr, false)
        .unwrap();
    let frame: Value =
        serde_json::from_slice(&fs::read(root.path.join("progress-003.json")).unwrap()).unwrap();
    assert_eq!(frame["event"], "frameWritten");
    assert_eq!(
        frame["processes"][1]["transportObservedAtEvent"],
        "frameWritten"
    );
    assert_eq!(frame["processes"][1]["inputBytes"], 11);
    assert_eq!(
        frame["processes"][1]["inputSha256"],
        digest(b"frame zero\n")
    );
    assert_eq!(frame["processes"][1]["stdoutObservedBytes"], 20);
    assert_eq!(
        frame["processes"][1]["stdoutObservedSha256"],
        digest(b"fixed observed bytes")
    );
    p.input_observed(None, b"frame zero\n", &stdout, &stderr, true)
        .unwrap();
    let close: Value =
        serde_json::from_slice(&fs::read(root.path.join("progress-004.json")).unwrap()).unwrap();
    assert_eq!(close["event"], "inputClosed");
    assert_eq!(
        close["processes"][1]["transportObservedAtEvent"],
        "inputClosed"
    );
    assert_eq!(close["processes"][1]["orderedInputClosed"], true);
    assert_eq!(close["processes"][1]["state"], "owned");
    assert_eq!(close["processes"][1]["stdoutEof"], false);
    assert!(close["processes"][1]["exitCode"].is_null());
    fs::remove_dir_all(root.path).unwrap();
}
