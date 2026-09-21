//! Pure wire/validation compatibility tests. No helper, provider, process or
//! filesystem action is started. The golden bytes preserve digest inputs;
//! calculation of the admission digest remains an orchestrator responsibility.
use codeswitch_runner::{
    encode_control, ControlFrame, InheritedDirectory, ProtocolError, RunnerBinding, RunnerCommand,
    RunnerDirectoryIdentity, RunnerIoMode, RunnerLaunch, RunnerPolicy, RunnerScope,
    RuntimeProbePurpose, PROTOCOL_VERSION, RUNTIME_PROBE_PROTOCOL_VERSION,
};
use std::collections::BTreeMap;
use uuid::Uuid;

const CORE: &str = "11111111-1111-4111-8111-111111111111";
const RUN: &str = "22222222-2222-4222-8222-222222222222";
const ACTION: &str = "33333333-3333-4333-8333-333333333333";
const DISPATCH: &str = "44444444-4444-4444-8444-444444444444";
const RUNNER: &str = "55555555-5555-4555-8555-555555555555";
const PROBE: &str = "66666666-6666-4666-8666-666666666666";

const V3_WRITER_LAUNCH: &str = r#"{"protocolVersion":3,"binding":{"coreInstance":"11111111-1111-4111-8111-111111111111","coreGeneration":7,"runId":"22222222-2222-4222-8222-222222222222","actionId":"33333333-3333-4333-8333-333333333333","dispatchId":"44444444-4444-4444-8444-444444444444","runnerInstance":"55555555-5555-4555-8555-555555555555","scope":{"type":"projectWriter","generation":9},"authorityDigest":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"},"command":{"program":"/usr/bin/fixture-runtime","arguments":["app-server","--stdio"],"workingDirectory":"/tmp/fixture-workspace","environment":{"LANG":"C.UTF-8","PATH":"/usr/bin:/bin"}},"policy":{"heartbeatTimeoutMs":1000,"maxRuntimeMs":2000,"stopGraceMs":50,"maxOutputBytes":4096,"ioMode":"duplex"}}"#;

const LAUNCH_DIGEST_INPUT: &str = r#"["nativeLaunchCommandV1",{"program":"/usr/bin/fixture-runtime","arguments":["app-server","--stdio"],"workingDirectory":"/tmp/fixture-workspace","environment":{"LANG":"C.UTF-8","PATH":"/usr/bin:/bin"}},{"heartbeatTimeoutMs":1000,"maxRuntimeMs":2000,"stopGraceMs":50,"maxOutputBytes":4096,"ioMode":"duplex"}]"#;

fn id(value: &str) -> Uuid {
    Uuid::parse_str(value).unwrap()
}

fn launch(scope: RunnerScope) -> RunnerLaunch {
    let probe = matches!(scope, RunnerScope::RuntimeProbe { .. });
    RunnerLaunch {
        protocol_version: if probe {
            RUNTIME_PROBE_PROTOCOL_VERSION
        } else {
            PROTOCOL_VERSION
        },
        binding: RunnerBinding {
            core_instance: id(CORE),
            core_generation: 7,
            run_id: if probe { Uuid::nil() } else { id(RUN) },
            action_id: if probe { Uuid::nil() } else { id(ACTION) },
            dispatch_id: if probe { Uuid::nil() } else { id(DISPATCH) },
            runner_instance: id(RUNNER),
            scope,
            authority_digest: "a".repeat(64),
        },
        command: RunnerCommand {
            program: "/usr/bin/fixture-runtime".into(),
            arguments: vec!["app-server".into(), "--stdio".into()],
            working_directory: "/tmp/fixture-workspace".into(),
            // Insert in reverse order: canonical BTreeMap wire ordering is part
            // of the pre-existing launch-digest input.
            environment: BTreeMap::from([
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("LANG".into(), "C.UTF-8".into()),
            ]),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 1000,
            max_runtime_ms: 2000,
            stop_grace_ms: 50,
            max_output_bytes: 4096,
            io_mode: RunnerIoMode::Duplex,
        },
    }
}

fn probe() -> RunnerLaunch {
    launch(RunnerScope::RuntimeProbe {
        probe_id: id(PROBE),
        purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
    })
}

fn model_scopes() -> [RunnerScope; 2] {
    [
        RunnerScope::ProjectWriter { generation: 9 },
        RunnerScope::Supervisor { generation: 9 },
    ]
}

#[test]
fn v3_model_launch_and_private_start_frames_keep_exact_legacy_bytes() {
    assert_eq!(PROTOCOL_VERSION, 3);
    for scope in model_scopes() {
        let supervisor = matches!(scope, RunnerScope::Supervisor { .. });
        let request = launch(scope);
        request.validate().unwrap();
        let golden = if supervisor {
            V3_WRITER_LAUNCH.replace(r#""type":"projectWriter""#, r#""type":"supervisor""#)
        } else {
            V3_WRITER_LAUNCH.into()
        };
        assert_eq!(serde_json::to_vec(&request).unwrap(), golden.as_bytes());
        let decoded: RunnerLaunch = serde_json::from_str(&golden).unwrap();
        decoded.validate().unwrap();
        assert_eq!(serde_json::to_vec(&decoded).unwrap(), golden.as_bytes());

        assert_eq!(
            encode_control(&ControlFrame::Start {
                launch: request.clone(),
            })
            .unwrap(),
            (format!(r#"{{"type":"start","launch":{golden}}}"#) + "\n").as_bytes()
        );
        let expected = format!(
            r#"{{"type":"startAnchored","launch":{golden},"directory":{{"descriptor":12,"identity":{{"device":41,"inode":42,"createdNs":43}}}}}}"#
        ) + "\n";
        let anchored = encode_control(&ControlFrame::StartAnchored {
            launch: request,
            directory: InheritedDirectory {
                descriptor: 12,
                identity: RunnerDirectoryIdentity {
                    device: 41,
                    inode: 42,
                    created_ns: 43,
                },
            },
        })
        .unwrap();
        assert_eq!(anchored, expected.as_bytes());
        let frame: ControlFrame = serde_json::from_slice(&anchored).unwrap();
        let ControlFrame::StartAnchored { launch, .. } = frame else {
            panic!("anchored frame changed kind");
        };
        launch.validate().unwrap();
    }
}

#[test]
fn model_launch_digest_preimages_and_supplied_authority_digest_stay_exact() {
    for scope in model_scopes() {
        let request = launch(scope);
        assert_eq!(
            serde_json::to_vec(&("nativeLaunchCommandV1", &request.command, &request.policy))
                .unwrap(),
            LAUNCH_DIGEST_INPUT.as_bytes()
        );
        let binding = serde_json::to_value(&request.binding).unwrap();
        assert_eq!(binding["authorityDigest"], "a".repeat(64));
        assert!(binding.get("purpose").is_none());
        assert!(binding["scope"].get("probeId").is_none());
    }
}

#[test]
fn v4_probe_wire_is_explicit_purpose_scoped_and_round_trips() {
    assert_eq!(RUNTIME_PROBE_PROTOCOL_VERSION, 4);
    let request = probe();
    request.validate().unwrap();
    assert_eq!(
        serde_json::to_string(&request.binding.scope).unwrap(),
        r#"{"type":"runtimeProbe","probeId":"66666666-6666-4666-8666-666666666666","purpose":"codexAccountConfigurationV1"}"#
    );
    let encoded = encode_control(&ControlFrame::Start { launch: request }).unwrap();
    let ControlFrame::Start { launch: decoded } = serde_json::from_slice(&encoded).unwrap() else {
        panic!("probe start frame changed kind");
    };
    decoded.validate().unwrap();
    assert_eq!(decoded.protocol_version, 4);
    assert!(decoded.binding.run_id.is_nil());
    assert!(decoded.binding.action_id.is_nil());
    assert!(decoded.binding.dispatch_id.is_nil());
}

#[test]
fn every_launch_kind_rejects_the_other_version_and_unknown_versions() {
    let mut requests = model_scopes().map(launch).to_vec();
    requests.push(probe());
    for request in requests {
        request.validate().unwrap();
        for version in [0, 1, 2, 3, 4, 5, u32::MAX] {
            let mut changed = request.clone();
            changed.protocol_version = version;
            let wire = serde_json::to_vec(&changed).unwrap();
            let received: RunnerLaunch = serde_json::from_slice(&wire).unwrap();
            assert_eq!(
                received.validate(),
                if version == request.protocol_version {
                    Ok(())
                } else {
                    Err(ProtocolError::Invalid)
                },
                "scope {:?} with version {version}",
                request.binding.scope
            );
        }
    }
}

#[test]
fn probe_rejects_each_fabricated_model_identity_and_missing_probe_identity() {
    for field in ["runId", "actionId", "dispatchId"] {
        let mut wire = serde_json::to_value(probe()).unwrap();
        wire["binding"][field] = serde_json::json!(RUN);
        let received: RunnerLaunch = serde_json::from_value(wire).unwrap();
        assert_eq!(received.validate(), Err(ProtocolError::Invalid), "{field}");
    }
    let mut missing = probe();
    missing.binding.scope = RunnerScope::RuntimeProbe {
        probe_id: Uuid::nil(),
        purpose: RuntimeProbePurpose::CodexAccountConfigurationV1,
    };
    assert_eq!(missing.validate(), Err(ProtocolError::Invalid));
}

#[test]
fn model_scopes_reject_each_nil_model_identity_and_zero_writer_generation() {
    for scope in model_scopes() {
        for field in ["runId", "actionId", "dispatchId"] {
            let mut wire = serde_json::to_value(launch(scope.clone())).unwrap();
            wire["binding"][field] = serde_json::json!(Uuid::nil());
            let received: RunnerLaunch = serde_json::from_value(wire).unwrap();
            assert_eq!(received.validate(), Err(ProtocolError::Invalid), "{field}");
        }
        let mut wire = serde_json::to_value(launch(scope)).unwrap();
        wire["binding"]["scope"]["generation"] = serde_json::json!(0);
        let received: RunnerLaunch = serde_json::from_value(wire).unwrap();
        assert_eq!(received.validate(), Err(ProtocolError::Invalid));
    }
}

#[test]
fn probe_and_model_scopes_still_require_the_current_core_and_private_runner_identity() {
    let mut requests = model_scopes().map(launch).to_vec();
    requests.push(probe());
    for request in requests {
        for field in ["coreInstance", "runnerInstance"] {
            let mut wire = serde_json::to_value(&request).unwrap();
            wire["binding"][field] = serde_json::json!(Uuid::nil());
            let received: RunnerLaunch = serde_json::from_value(wire).unwrap();
            assert_eq!(received.validate(), Err(ProtocolError::Invalid), "{field}");
        }
        let mut missing_generation = request;
        missing_generation.binding.core_generation = 0;
        assert_eq!(missing_generation.validate(), Err(ProtocolError::Invalid));
    }
}

#[test]
fn probe_schema_rejects_missing_unknown_or_mixed_scope_purpose_fields() {
    let original = serde_json::to_value(probe()).unwrap();
    for purpose in ["modelTurn", "supervisor", "codexAccountConfigurationV2", ""] {
        let mut wire = original.clone();
        wire["binding"]["scope"]["purpose"] = serde_json::json!(purpose);
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for field in ["purpose", "probeId"] {
        let mut wire = original.clone();
        wire["binding"]["scope"]
            .as_object_mut()
            .unwrap()
            .remove(field);
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for (field, value) in [
        ("probe_id", serde_json::json!(PROBE)),
        ("generation", serde_json::json!(1)),
        ("executionAvailable", serde_json::json!(true)),
    ] {
        let mut wire = original.clone();
        wire["binding"]["scope"][field] = value;
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
    for scope in model_scopes() {
        let mut wire = serde_json::to_value(launch(scope)).unwrap();
        wire["binding"]["scope"]["purpose"] = serde_json::json!("codexAccountConfigurationV1");
        assert!(serde_json::from_value::<RunnerLaunch>(wire).is_err());
    }
}
