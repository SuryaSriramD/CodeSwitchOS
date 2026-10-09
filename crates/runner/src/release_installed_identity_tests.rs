use super::*;
fn launch() -> RunnerLaunch {
    RunnerLaunch {
        protocol_version: RELEASE_INSTALLED_IDENTITY_PROTOCOL_VERSION,
        binding: RunnerBinding {
            core_instance: Uuid::new_v4(),
            core_generation: 1,
            run_id: Uuid::nil(),
            action_id: Uuid::nil(),
            dispatch_id: Uuid::nil(),
            runner_instance: Uuid::new_v4(),
            scope: RunnerScope::ReleaseInstalledIdentity {
                request_id: Uuid::new_v4(),
                source_digest: [1; 32],
                identity_digest: [2; 32],
                step: 2,
            },
            authority_digest: "a".repeat(64),
        },
        command: RunnerCommand {
            program: "/usr/bin/plutil".into(),
            arguments: vec![],
            working_directory: "/".into(),
            environment: BTreeMap::new(),
        },
        policy: RunnerPolicy {
            heartbeat_timeout_ms: 500,
            max_runtime_ms: 30_000,
            stop_grace_ms: 0,
            max_output_bytes: 4096,
            io_mode: RunnerIoMode::TerminalCapture,
        },
    }
}
#[test]
fn installed_v9_scope_is_disjoint_from_older_purposes_and_requires_original_bindings() {
    let original = launch();
    original.validate().unwrap();
    for version in 3..=8 {
        let mut changed = launch();
        changed.protocol_version = version;
        assert!(changed.validate().is_err());
    }
    for scope in [
        RunnerScope::ReleaseInstalledIdentity {
            request_id: Uuid::nil(),
            source_digest: [1; 32],
            identity_digest: [2; 32],
            step: 2,
        },
        RunnerScope::ReleaseInstalledIdentity {
            request_id: Uuid::new_v4(),
            source_digest: [0; 32],
            identity_digest: [2; 32],
            step: 2,
        },
        RunnerScope::ReleaseInstalledIdentity {
            request_id: Uuid::new_v4(),
            source_digest: [1; 32],
            identity_digest: [0; 32],
            step: 2,
        },
        RunnerScope::ReleaseInstalledIdentity {
            request_id: Uuid::new_v4(),
            source_digest: [1; 32],
            identity_digest: [2; 32],
            step: 6,
        },
        RunnerScope::ReleasePreservation {
            request_id: Uuid::new_v4(),
            manifest_digest: [1; 32],
            source_digest: [2; 32],
            step: 2,
        },
    ] {
        let mut changed = launch();
        changed.binding.scope = scope;
        assert!(changed.validate().is_err());
    }
    for field in 0..3 {
        let mut changed = launch();
        match field {
            0 => changed.binding.run_id = Uuid::new_v4(),
            1 => changed.binding.action_id = Uuid::new_v4(),
            _ => changed.binding.dispatch_id = Uuid::new_v4(),
        };
        assert!(changed.validate().is_err());
    }
}
