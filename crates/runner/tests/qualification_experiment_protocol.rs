//! Correlation and compatibility only. The process tests use the actual private
//! helper with /bin/cat in a temporary held directory; no provider, experiment
//! owner, qualification claim, model or native workspace operation is involved.
#![cfg(unix)]
use codeswitch_runner::*;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::File,
    os::fd::AsFd,
    path::Path,
    time::{Duration, Instant},
};
use uuid::Uuid;

const CORE: &str = "11111111-1111-4111-8111-111111111111";
const RUNNER: &str = "22222222-2222-4222-8222-222222222222";
const EXPERIMENT: &str = "33333333-3333-4333-8333-333333333333";
const ATTEMPT: &str = "44444444-4444-4444-8444-444444444444";
const NIL: &str = "00000000-0000-0000-0000-000000000000";
const POSITIVE_LAUNCH: &str = r#"{"protocolVersion":5,"binding":{"coreInstance":"11111111-1111-4111-8111-111111111111","coreGeneration":7,"runId":"00000000-0000-0000-0000-000000000000","actionId":"00000000-0000-0000-0000-000000000000","dispatchId":"00000000-0000-0000-0000-000000000000","runnerInstance":"22222222-2222-4222-8222-222222222222","scope":{"type":"qualificationExperiment","experimentId":"33333333-3333-4333-8333-333333333333","attemptId":"44444444-4444-4444-8444-444444444444","stage":"positiveControl"},"authorityDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"command":{"program":"/bin/cat","arguments":[],"workingDirectory":"/tmp/qualification-protocol-fixture","environment":{}},"policy":{"heartbeatTimeoutMs":1000,"maxRuntimeMs":3000,"stopGraceMs":50,"maxOutputBytes":4096,"ioMode":"duplex"}}"#;
const V4_PROBE_LAUNCH: &str = r#"{"protocolVersion":4,"binding":{"coreInstance":"11111111-1111-4111-8111-111111111111","coreGeneration":7,"runId":"00000000-0000-0000-0000-000000000000","actionId":"00000000-0000-0000-0000-000000000000","dispatchId":"00000000-0000-0000-0000-000000000000","runnerInstance":"22222222-2222-4222-8222-222222222222","scope":{"type":"runtimeProbe","probeId":"33333333-3333-4333-8333-333333333333","purpose":"codexAccountConfigurationV1"},"authorityDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"command":{"program":"/bin/cat","arguments":[],"workingDirectory":"/tmp/qualification-protocol-fixture","environment":{}},"policy":{"heartbeatTimeoutMs":1000,"maxRuntimeMs":3000,"stopGraceMs":50,"maxOutputBytes":4096,"ioMode":"duplex"}}"#;

fn id(s: &str) -> Uuid {
    Uuid::parse_str(s).unwrap()
}
fn stages() -> [QualificationExperimentStage; 2] {
    [
        QualificationExperimentStage::PositiveControl,
        QualificationExperimentStage::Restricted,
    ]
}
fn launch(stage: QualificationExperimentStage) -> RunnerLaunch {
    RunnerLaunch {
        protocol_version: QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: id(CORE),
            core_generation: 7,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: id(RUNNER),
            scope: RunnerScope::QualificationExperiment {
                experiment_id: id(EXPERIMENT),
                attempt_id: id(ATTEMPT),
                stage,
            },
            authority_digest: "a".repeat(64),
        },
        command: RunnerCommand {
            program: "/bin/cat".into(),
            arguments: vec![],
            working_directory: "/tmp/qualification-protocol-fixture".into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: 3000,
            stop_grace_ms: 50,
            max_output_bytes: 4096,
            io_mode: RunnerIoMode::Duplex,
        },
    }
}
fn invalid(wire: Value) {
    // Shape/enum rejection is before semantic validation.
    if let Ok(request) = serde_json::from_value::<RunnerLaunch>(wire) {
        assert_eq!(request.validate(), Err(ProtocolError::Invalid));
    }
}

#[test]
fn v5_fixed_stage_launch_and_anchored_frame_have_exact_wire_bytes() {
    assert_eq!(QUALIFICATION_EXPERIMENT_PROTOCOL_VERSION, 5);
    assert_eq!(PROTOCOL_VERSION, 3);
    assert_eq!(RUNTIME_PROBE_PROTOCOL_VERSION, 4);
    for stage in stages() {
        let request = launch(stage);
        request.validate().unwrap();
        let golden = if stage == QualificationExperimentStage::PositiveControl {
            POSITIVE_LAUNCH.to_owned()
        } else {
            POSITIVE_LAUNCH.replace("positiveControl", "restricted")
        };
        assert_eq!(serde_json::to_vec(&request).unwrap(), golden.as_bytes());
        let decoded: RunnerLaunch = serde_json::from_str(&golden).unwrap();
        decoded.validate().unwrap();
        assert_eq!(decoded.binding, request.binding);
        assert_eq!(
            encode_control(&ControlFrame::Start {
                launch: request.clone()
            })
            .unwrap(),
            format!("{{\"type\":\"start\",\"launch\":{golden}}}\n").as_bytes()
        );
        let frame = ControlFrame::StartAnchored {
            launch: request,
            directory: InheritedDirectory {
                descriptor: 12,
                identity: RunnerDirectoryIdentity {
                    device: 41,
                    inode: 42,
                    created_ns: 43,
                },
            },
        };
        assert_eq!(
            encode_control(&frame).unwrap(),
            format!("{{\"type\":\"startAnchored\",\"launch\":{golden},\"directory\":{{\"descriptor\":12,\"identity\":{{\"device\":41,\"inode\":42,\"createdNs\":43}}}}}}\n").as_bytes()
        );
    }
}

#[test]
fn v4_probe_full_frame_bytes_remain_exact_without_experiment_fields() {
    let mut request = launch(QualificationExperimentStage::PositiveControl);
    request.protocol_version = RUNTIME_PROBE_PROTOCOL_VERSION;
    request.binding.scope = RunnerScope::RuntimeProbe {
        probe_id: id(EXPERIMENT),
        purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
    };
    request.validate().unwrap();
    assert_eq!(
        serde_json::to_vec(&request).unwrap(),
        V4_PROBE_LAUNCH.as_bytes()
    );
    assert_eq!(
        encode_control(&ControlFrame::Start { launch: request }).unwrap(),
        format!("{{\"type\":\"start\",\"launch\":{V4_PROBE_LAUNCH}}}\n").as_bytes()
    );
}

#[test]
fn experiment_and_legacy_scopes_reject_every_other_protocol_version() {
    let mut requests = stages().map(launch).to_vec();
    requests.push(serde_json::from_str(V4_PROBE_LAUNCH).unwrap());
    for scope in [
        RunnerScope::ProjectWriter { generation: 9 },
        RunnerScope::Supervisor { generation: 9 },
    ] {
        let mut request = launch(QualificationExperimentStage::Restricted);
        request.protocol_version = PROTOCOL_VERSION;
        request.binding.scope = scope;
        request.binding.run_id = Uuid::new_v4();
        request.binding.action_id = Uuid::new_v4();
        request.binding.dispatch_id = Uuid::new_v4();
        requests.push(request);
    }
    for request in requests {
        request.validate().unwrap();
        for version in [0, 1, 2, 3, 4, 5, 6, u32::MAX] {
            let mut changed = request.clone();
            changed.protocol_version = version;
            assert_eq!(
                changed.validate(),
                if version == request.protocol_version {
                    Ok(())
                } else {
                    Err(ProtocolError::Invalid)
                }
            );
        }
    }
}

#[test]
fn experiment_requires_each_nonnil_identity_and_positive_core_generation() {
    for stage in stages() {
        let wire = serde_json::to_value(launch(stage)).unwrap();
        for path in [
            ["binding", "coreInstance"].as_slice(),
            &["binding", "runnerInstance"],
            &["binding", "scope", "experimentId"],
            &["binding", "scope", "attemptId"],
        ] {
            for bad in [json!(NIL), json!("not-a-uuid"), Value::Null] {
                let mut changed = wire.clone();
                let mut value = &mut changed;
                for key in path {
                    value = &mut value[*key];
                }
                *value = bad;
                invalid(changed);
            }
        }
        let mut changed = wire;
        changed["binding"]["coreGeneration"] = json!(0);
        invalid(changed);
    }
}

#[test]
fn experiment_rejects_fabricated_model_identities() {
    for stage in stages() {
        for field in ["runId", "actionId", "dispatchId"] {
            let mut wire = serde_json::to_value(launch(stage)).unwrap();
            wire["binding"][field] = json!(id(ATTEMPT));
            invalid(wire);
        }
    }
}

#[test]
fn experiment_scope_rejects_unknown_missing_mixed_and_malformed_fields() {
    let original =
        serde_json::to_value(launch(QualificationExperimentStage::PositiveControl)).unwrap();
    for field in ["type", "experimentId", "attemptId", "stage"] {
        let mut wire = original.clone();
        wire["binding"]["scope"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for stage in [
        json!("positive_control"),
        json!("PositiveControl"),
        json!("cleanup"),
        json!("passed"),
        json!(""),
        json!(1),
        json!({"restricted":true}),
        json!({"positiveControl":null}),
        json!({"restricted":null}),
        Value::Null,
    ] {
        let mut wire = original.clone();
        wire["binding"]["scope"]["stage"] = stage;
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for field in [
        "generation",
        "probeId",
        "purpose",
        "experiment_id",
        "attempt_id",
        "executionAvailable",
        "qualified",
    ] {
        let mut wire = original.clone();
        wire["binding"]["scope"][field] = json!("extra");
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for scope in [
        "projectWriter",
        "supervisor",
        "runtimeProbe",
        "qualification",
        "",
    ] {
        let mut wire = original.clone();
        wire["binding"]["scope"]["type"] = json!(scope);
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for field in ["binding", "command", "policy"] {
        let mut wire = original.clone();
        wire[field]["unexpected"] = json!(true);
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    let mut wire = original;
    wire["unexpected"] = json!(true);
    assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
}

#[test]
fn v5_preserves_existing_launch_policy_and_control_frame_caps() {
    let original = launch(QualificationExperimentStage::Restricted);
    for field in ["heartbeatTimeoutMs", "maxRuntimeMs", "maxOutputBytes"] {
        let mut wire = serde_json::to_value(&original).unwrap();
        wire["policy"][field] = json!(0);
        invalid(wire);
    }
    let mut request = original.clone();
    request.command.program = "relative".into();
    assert!(request.validate().is_err());
    let mut request = original.clone();
    request.command.working_directory = "relative".into();
    assert!(request.validate().is_err());
    let mut request = original;
    request
        .command
        .arguments
        .push("x".repeat(MAX_CONTROL_FRAME_BYTES));
    assert_eq!(
        encode_control(&ControlFrame::Start { launch: request }).unwrap_err(),
        ProtocolError::Oversized
    );
}

fn roundtrip(stage: QualificationExperimentStage, cancel: bool) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let held = File::open(&root).unwrap();
    let mut request = launch(stage);
    request.command.working_directory = root;
    request.binding.scope = RunnerScope::QualificationExperiment {
        experiment_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
        stage,
    };
    let expected = request.binding.clone();
    let mut client = RunnerClient::launch_anchored(
        Path::new(env!("CARGO_BIN_EXE_codeswitch-runner")),
        request,
        held.as_fd(),
    )
    .unwrap();
    assert!(client.directory_identity().is_some());
    let start_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match client.poll(Duration::from_millis(50)).unwrap() {
            ClientPoll::Started { .. } => break,
            ClientPoll::Pending => assert!(Instant::now() < start_deadline),
            other => panic!("unexpected before Started: {other:?}"),
        }
    }
    let payload = b"synthetic qualification protocol echo\n";
    let input_sequence = client.write_input(payload).unwrap();
    let mut output = Vec::new();
    let mut written = false;
    let deadline = Instant::now() + Duration::from_secs(5);
    while output.len() < payload.len() || !written {
        match client.poll(Duration::from_millis(50)).unwrap() {
            ClientPoll::Pending => {}
            ClientPoll::Output {
                stream: OutputStream::Stdout,
                bytes,
                ..
            } => output.extend(bytes),
            ClientPoll::InputWritten {
                control_sequence,
                byte_count,
                ..
            } => {
                assert_eq!(control_sequence, input_sequence);
                assert_eq!(byte_count, payload.len());
                assert!(!written);
                written = true;
            }
            other => panic!("unexpected echo event: {other:?}"),
        }
        assert!(Instant::now() < deadline);
    }
    assert_eq!(output, payload);
    let close_sequence = if cancel {
        client.cancel().unwrap();
        None
    } else {
        Some(client.close_input().unwrap())
    };
    let mut closed = false;
    let terminal = loop {
        match client.poll(Duration::from_millis(50)).unwrap() {
            ClientPoll::Pending => {}
            ClientPoll::InputClosed {
                control_sequence, ..
            } => {
                assert_eq!(Some(control_sequence), close_sequence);
                closed = true;
            }
            ClientPoll::Terminal(terminal) => break terminal,
            other => panic!("unexpected finishing event: {other:?}"),
        }
        assert!(Instant::now() < deadline);
    };
    assert_eq!(terminal.binding, Some(expected));
    assert_eq!(
        terminal.reason,
        if cancel {
            StopReason::StopRequested
        } else {
            StopReason::ProcessExited
        }
    );
    if !cancel {
        assert_eq!(terminal.exit_code, Some(0));
        assert!(closed);
    }
    assert_eq!(
        terminal.stream.as_ref().unwrap().input_bytes,
        payload.len() as u64
    );
    assert_eq!(terminal.effect_outcome, EffectOutcome::Unknown);
    assert!(!terminal.descendant_quiescence_verified);
    assert!(!terminal.workspace_reconciled);
}

#[test]
fn actual_anchored_v5_positive_and_restricted_echo_round_trip_is_correlation_only() {
    for stage in stages() {
        roundtrip(stage, false);
    }
}

#[test]
fn actual_anchored_v5_positive_and_restricted_stop_preserves_unknown_effects() {
    for stage in stages() {
        roundtrip(stage, true);
    }
}
