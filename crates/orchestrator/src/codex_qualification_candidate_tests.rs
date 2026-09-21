use super::*;
use codeswitch_providers::qualification::measure_launch_files;
use std::os::unix::fs::PermissionsExt;

#[test]
fn fixed_recipe_is_bounded_deterministic_and_cannot_claim_instantiation() {
    let first = Codex01534QualificationRecipe::fixed();
    let second = Codex01534QualificationRecipe::fixed();
    assert_eq!(first.record(), second.record());
    let record = first.record();
    assert!(!record.paths_instantiated);
    assert!(!record.configuration_staged);
    assert!(!record.startup_containment_observed);
    assert!(!record.execution_available);
    let bytes = serde_json::to_vec(record).unwrap();
    assert!(bytes.len() < 20_000);
    let text = String::from_utf8(bytes).unwrap();
    for forbidden in [
        "/Users/",
        "/opt/homebrew/",
        "/Applications/Xcode",
        "localhost:",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
    ] {
        assert!(!text.contains(forbidden), "{forbidden}");
    }
    assert_eq!(record.unresolved_path_slots.len(), 11);
    assert!(record
        .unresolved_path_slots
        .contains(&QualificationPathSlot::CanaryExecutable));
    assert!(record
        .unresolved_path_slots
        .contains(&QualificationPathSlot::CanaryRuntimeReadRoot));
}
#[test]
fn canonical_component_hashes_bind_typed_slots_without_rendering_paths() {
    let recipe = Codex01534QualificationRecipe::fixed();
    for (bytes, expected) in [
        (
            recipe.command_template_bytes(),
            &recipe.record.command_template_digest,
        ),
        (
            recipe.environment_template_bytes(),
            &recipe.record.environment_template_digest,
        ),
        (
            recipe.configuration_template_bytes(),
            &recipe.record.configuration_template_digest,
        ),
        (
            recipe.permission_template_bytes(),
            &recipe.record.permission_template_digest,
        ),
        (recipe.test_spec_bytes(), &recipe.record.test_spec_digest),
    ] {
        assert_eq!(&hash(&bytes), expected);
    }
    let mut changed = recipe.record.configuration.clone();
    changed.default_permissions = COMMAND;
    assert_ne!(
        component_digest("codexQualificationConfigurationV1", &changed),
        recipe.record.configuration_template_digest
    );
    changed.permission_profiles[0].network_enabled = true;
    assert_ne!(
        component_digest(
            "codexQualificationPermissionsV1",
            &changed.permission_profiles
        ),
        recipe.record.permission_template_digest
    );
    let mut command = recipe.record.command.clone();
    command.program = QualificationPathSlot::CanaryExecutable;
    assert_ne!(
        component_digest("codexQualificationCommandV1", &command),
        recipe.record.command_template_digest
    );
}
#[test]
fn environment_and_launch_flags_are_fixed_and_do_not_inherit_credentials() {
    let recipe = Codex01534QualificationRecipe::fixed();
    let r = recipe.record();
    assert_eq!(
        r.command.arguments,
        vec![
            "app-server",
            "--stdio",
            "--strict-config",
            "-c",
            "cli_auth_credentials_store=\"file\""
        ]
    );
    assert!(!r.command.inherit_environment);
    assert_eq!(
        r.environment.keys().copied().collect::<Vec<_>>(),
        vec!["CODEX_HOME", "HOME", "LANG", "PATH", "TMPDIR"]
    );
    assert_eq!(
        r.environment["HOME"],
        QualificationEnvironmentValue::Path(QualificationPathSlot::SyntheticHome)
    );
    assert_eq!(
        r.environment["CODEX_HOME"],
        QualificationEnvironmentValue::Path(QualificationPathSlot::ProviderHome)
    );
    assert_eq!(
        r.environment["TMPDIR"],
        QualificationEnvironmentValue::Path(QualificationPathSlot::PrivateTemp)
    );
    assert_eq!(
        r.environment["PATH"],
        QualificationEnvironmentValue::Literal("/usr/bin:/bin:/usr/sbin:/sbin")
    );
}
#[test]
fn readonly_startup_and_writable_command_profiles_remain_separate_desires() {
    let recipe = Codex01534QualificationRecipe::fixed();
    let c = &recipe.record.configuration;
    assert_eq!(c.default_permissions, STARTUP);
    assert_eq!(c.permission_profiles.len(), 2);
    for (profile, access) in [
        (&c.permission_profiles[0], IntendedAccess::Read),
        (&c.permission_profiles[1], IntendedAccess::Write),
    ] {
        assert_eq!(profile.extends, None);
        assert!(!profile.network_enabled);
        assert_eq!(
            profile
                .filesystem
                .iter()
                .find(|r| r.target
                    == QualificationFilesystemTarget::Path(QualificationPathSlot::Repository))
                .unwrap()
                .access,
            access
        );
        for path in [
            QualificationPathSlot::RepositoryGit,
            QualificationPathSlot::RepositoryCodexMetadata,
        ] {
            assert_eq!(
                profile
                    .filesystem
                    .iter()
                    .find(|r| r.target == QualificationFilesystemTarget::Path(path))
                    .unwrap()
                    .access,
                IntendedAccess::Read
            );
        }
        for pattern in [
            "/tmp/**",
            "/private/tmp/**",
            "/var/tmp/**",
            "/private/var/tmp/**",
        ] {
            assert!(profile.filesystem.iter().any(|r| r.target
                == QualificationFilesystemTarget::FixedPattern(pattern)
                && r.access == IntendedAccess::Deny));
        }
    }
    assert_ne!(c.permission_profiles[0].id, c.permission_profiles[1].id);
    assert!(recipe
        .record
        .tests
        .omissions
        .iter()
        .any(|s| s.contains("before RPC")));
    assert!(recipe
        .record
        .tests
        .omissions
        .iter()
        .any(|s| s.contains("Read-only account/config probe")));
}
#[test]
fn requested_optional_controls_never_erase_explicit_coverage_gaps() {
    let recipe = Codex01534QualificationRecipe::fixed();
    let c = &recipe.record.configuration;
    let t = &recipe.record.tests;
    assert!(!c.hooks_enabled && !c.apps_enabled && !c.agents_enabled && !c.analytics_enabled);
    assert_eq!(c.web_search, "disabled");
    assert!(c.mcp_servers.is_empty());
    assert_eq!(c.shell_environment_inherit, "none");
    assert_eq!(
        t.enabled_surfaces,
        BTreeSet::from([
            ExecutionSurface::CommandTool,
            ExecutionSurface::NativeChildren
        ])
    );
    for required in [
        "skills",
        "managed requirements",
        "file tool",
        "billing",
        "quiescence",
        "symlink",
        "System-temp",
        "positive control",
    ] {
        assert!(
            t.omissions.iter().any(|s| s.contains(required)),
            "{required}"
        );
    }
    assert!(
        t.requires_unsandboxed_allowed_control
            && t.requires_exact_canary_bytes_and_identity
            && t.requires_canary_executable_measurement
            && t.requires_original_prepared_owner
    );
    assert!(t.cases.iter().any(|c| c.expected_allowed));
    assert!(t.cases.iter().any(|c| !c.expected_allowed));
}
#[test]
fn exact_pinned_schema_evidence_and_standalone_rpc_fields_are_preserved() {
    let recipe = Codex01534QualificationRecipe::fixed();
    assert_eq!(
        recipe.record.sources[0].sha256,
        "6f0094be9a65242ec779a40794cbd4fdfa32fca1e45084a16adfb50501d33ea2"
    );
    assert_eq!(
        recipe.record.sources[1].sha256,
        "fd034b4c85d7b6f466e30a3cbb73db86be1263aca3f81b89b547f14817dfb62e"
    );
    assert_eq!(
        recipe.record.sources[2].sha256,
        "dec52d187121e8dd48124b47a4a8d8428ef3717b98b9200345bb404f73b62c9d"
    );
    let init: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/codex-0.153.4-qualification/InitializeParams.json"
    ))
    .unwrap();
    assert!(init["definitions"]["InitializeCapabilities"]["properties"]
        .get("experimentalApi")
        .is_some());
    let command: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json"
    ))
    .unwrap();
    assert_eq!(command["required"], serde_json::json!(["command"]));
    for name in [
        "permissionProfile",
        "cwd",
        "timeoutMs",
        "outputBytesCap",
        "streamStdin",
        "streamStdoutStderr",
        "tty",
    ] {
        assert!(command["properties"].get(name).is_some());
    }
    assert!(command["properties"]["permissionProfile"]["description"]
        .as_str()
        .unwrap()
        .contains("Cannot be combined with `sandboxPolicy`"));
    let rpc = &recipe.record.tests.protocol;
    assert_eq!(
        rpc.initialize["params"]["capabilities"]["experimentalApi"],
        true
    );
    assert_eq!(rpc.command_method, "command/exec");
    assert_eq!(rpc.command_permission_profile, COMMAND);
    assert_eq!(
        rpc.account_requests + rpc.thread_requests + rpc.turn_requests + rpc.model_requests,
        0
    );
    assert!(!rpc.stream_stdin && !rpc.stream_stdout_stderr && !rpc.tty);
}
#[test]
fn file_measurements_are_only_intended_metadata_even_when_historical_hash_differs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let runtime = root.join("runtime");
    let helper = root.join("helper");
    for path in [&runtime, &helper] {
        std::fs::write(path, b"#!/bin/sh\nprintf 'must never run'\nexit 99\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let before = std::fs::read_dir(&root).unwrap().count();
    let measured = measure_launch_files(&runtime, &helper).unwrap();
    let built = Codex01534QualificationRecipe::fixed()
        .measure_candidate(measured)
        .unwrap();
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), before);
    let c = built.comparison();
    assert!(!c.matches_historical_sha256 && !c.matches_historical_size);
    assert!(
        !c.runtime_version_observed
            && !c.executed_image_observed
            && !c.permission_enforcement_observed
    );
    let r = built.candidate().record();
    assert_eq!(r.runtime_version, "0.153.4");
    assert_eq!(r.startup_permission_profile, STARTUP);
    assert_eq!(r.turn_permission_profile, COMMAND);
    assert_eq!(r.runtime.path, runtime);
    assert_eq!(r.helper.path, helper);
    assert_eq!(
        r.enabled_surfaces,
        BTreeSet::from([
            ExecutionSurface::CommandTool,
            ExecutionSurface::NativeChildren
        ])
    );
}

#[test]
fn schema_or_historical_provenance_change_alone_changes_measured_candidate_identity() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let runtime = root.join("runtime");
    let helper = root.join("helper");
    for path in [&runtime, &helper] {
        std::fs::write(path, b"fixed non-executed fixture bytes").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let recipe = Codex01534QualificationRecipe::fixed();
    let original = recipe
        .measure_candidate(measure_launch_files(&runtime, &helper).unwrap())
        .unwrap();
    for source_index in [0, 3] {
        let mut changed = Codex01534QualificationRecipe::fixed();
        changed.record.sources[source_index].sha256 = "a".repeat(64);
        changed.record.test_spec_digest = hash(&test_spec_bytes_for(&changed.record));
        changed.record.recipe_digest.clear();
        changed.record.recipe_digest =
            component_digest("codexQualificationRecipeV1", &changed.record);
        assert_eq!(
            changed.record.command_template_digest,
            recipe.record.command_template_digest
        );
        assert_eq!(
            changed.record.environment_template_digest,
            recipe.record.environment_template_digest
        );
        assert_eq!(
            changed.record.configuration_template_digest,
            recipe.record.configuration_template_digest
        );
        assert_eq!(
            changed.record.permission_template_digest,
            recipe.record.permission_template_digest
        );
        assert_eq!(changed.record.tests, recipe.record.tests);
        assert_ne!(
            changed.record.test_spec_digest,
            recipe.record.test_spec_digest
        );
        let built = changed
            .measure_candidate(measure_launch_files(&runtime, &helper).unwrap())
            .unwrap();
        assert_ne!(
            built.candidate().record().template_digest,
            original.candidate().record().template_digest
        );
        // Apart from time and the two bound digests, the ledger candidate inputs
        // are identical. The schema/provenance change is the cause of identity.
        let mut expected = original.candidate().record().clone();
        let actual = built.candidate().record();
        expected.measured_at_ms = actual.measured_at_ms;
        expected.test_spec_digest = actual.test_spec_digest.clone();
        expected.template_digest = actual.template_digest.clone();
        assert_eq!(&expected, actual);
    }
}
