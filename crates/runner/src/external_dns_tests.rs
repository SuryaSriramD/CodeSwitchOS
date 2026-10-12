use super::*;
use crate::*;
use std::{collections::BTreeMap, ffi::OsStr};
fn launch(endpoint: ExternalDnsEndpoint) -> RunnerLaunch {
    let challenge = Uuid::new_v4();
    RunnerLaunch {
        protocol_version: EXTERNAL_CONNECTION_DNS_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: challenge,
            scope: RunnerScope::ExternalConnectionDns {
                project_id: Uuid::new_v4(),
                session_id: Uuid::new_v4(),
                setup_id: Uuid::new_v4(),
                approval_id: Uuid::new_v4(),
                configuration_digest: [71; 32],
                endpoint,
            },
            authority_digest: "b".repeat(64),
        },
        command: RunnerCommand {
            program: "/fixture/measured-runner".into(),
            arguments: vec![
                ARGUMENT.into(),
                endpoint.argument().into(),
                challenge.to_string(),
            ],
            working_directory: "/".into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 500,
            max_runtime_ms: 3000,
            stop_grace_ms: 0,
            max_output_bytes: MAX_REPLY_BYTES,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    }
}
#[test]
fn external_dns_refuses_unsupported_labels_and_invalid_challenges_without_lookup() {
    let valid = Uuid::new_v4().to_string();
    for label in [
        "api.github.com",
        "api.githubcopilot.com",
        "localhost",
        "MCP",
        "mcp:443",
        "github-api/",
        "--mcp",
    ] {
        assert!(ExternalDnsEndpoint::parse(OsStr::new(label)).is_none());
        assert_eq!(serve(OsStr::new(label), OsStr::new(&valid)), 2);
    }
    for target in [ExternalDnsEndpoint::Mcp, ExternalDnsEndpoint::GitHubApi] {
        assert_eq!(
            ExternalDnsEndpoint::parse(OsStr::new(target.argument())),
            Some(target)
        );
        for challenge in ["invalid", "", "00000000-0000-0000-0000-000000000000"] {
            assert_eq!(
                serve(OsStr::new(target.argument()), OsStr::new(challenge)),
                2
            );
        }
    }
}
#[test]
fn fixed_external_dns_scope_keeps_legacy_versions_and_original_binding_separate() {
    for endpoint in [ExternalDnsEndpoint::Mcp, ExternalDnsEndpoint::GitHubApi] {
        let selected = launch(endpoint);
        selected.validate().unwrap();
        let bytes = serde_json::to_vec(&selected).unwrap();
        let decoded: RunnerLaunch = serde_json::from_slice(&bytes).unwrap();
        decoded.validate().unwrap();
        assert_eq!(decoded.binding, selected.binding);
        for version in 3..=10 {
            let mut changed = launch(endpoint);
            changed.protocol_version = version;
            assert!(changed.validate().is_err());
        }
        let mut wrong = launch(endpoint);
        wrong.binding.scope = RunnerScope::ReleaseDownload {
            request_id: Uuid::new_v4(),
            manifest_digest: [1; 32],
            hop: 0,
        };
        assert!(wrong.validate().is_err());
        assert_ne!(endpoint.host(), "localhost");
    }
}
#[test]
fn fixed_external_dns_launch_refuses_drift_before_any_native_effect() {
    for kind in 0..16 {
        let mut selected = launch(ExternalDnsEndpoint::Mcp);
        match kind {
            0 => selected.command.arguments.push("extra".into()),
            1 => selected.command.arguments[0] = "--release-dns-v1".into(),
            2 => selected.command.arguments[1] = "github-api".into(),
            3 => selected.command.arguments[2] = Uuid::new_v4().to_string(),
            4 => {
                selected
                    .command
                    .environment
                    .insert("HTTP_PROXY".into(), "http://localhost".into());
            }
            5 => selected.command.working_directory = "/tmp".into(),
            6 => selected.policy.max_runtime_ms = 3001,
            7 => selected.policy.heartbeat_timeout_ms = 501,
            8 => selected.policy.stop_grace_ms = 1,
            9 => selected.policy.max_output_bytes = MAX_REPLY_BYTES + 1,
            10 => selected.policy.io_mode = RunnerIoMode::Duplex,
            11 => selected.binding.run_id = Uuid::new_v4(),
            12 => selected.binding.action_id = Uuid::new_v4(),
            13 => selected.binding.dispatch_id = Uuid::new_v4(),
            14 => selected.binding.runner_instance = Uuid::nil(),
            _ => {
                if let RunnerScope::ExternalConnectionDns {
                    configuration_digest,
                    ..
                } = &mut selected.binding.scope
                {
                    *configuration_digest = [0; 32]
                }
            }
        }
        assert!(selected.validate().is_err(), "kind {kind}");
    }
    for field in ["projectId", "sessionId", "setupId", "approvalId"] {
        let mut value = serde_json::to_value(launch(ExternalDnsEndpoint::Mcp)).unwrap();
        value["binding"]["scope"][field] = serde_json::json!(Uuid::nil());
        assert!(serde_json::from_value::<RunnerLaunch>(value)
            .unwrap()
            .validate()
            .is_err());
    }
}
