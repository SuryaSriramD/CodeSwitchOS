use super::*;
use codeswitch_providers::qualification::measure_launch_files;
use std::os::unix::fs::PermissionsExt;

#[test]
fn version_two_is_separate_deterministic_and_never_instantiated_or_qualified() {
    let previous = Codex01534QualificationRecipe::fixed();
    let previous_bytes = serde_json::to_vec(previous.record()).unwrap();
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let record = recipe.record();
    assert_eq!(
        record,
        Codex01534SidecarQualificationRecipe::fixed().record()
    );
    assert_eq!(record.recipe_version, 2);
    assert_ne!(record.recipe_digest, previous.record().recipe_digest);
    assert_ne!(record.test_spec_digest, previous.record().test_spec_digest);
    assert_eq!(
        previous_bytes,
        serde_json::to_vec(Codex01534QualificationRecipe::fixed().record()).unwrap()
    );
    assert!(!record.paths_instantiated && !record.configuration_staged);
    assert!(!record.startup_containment_observed && !record.execution_available);
    assert_eq!(record.unresolved_path_slots.len(), 11);
    assert!(!record
        .unresolved_path_slots
        .contains(&QualificationPathSlot::CanaryRuntimeReadRoot));
    let bytes = serde_json::to_vec(record).unwrap();
    assert!(bytes.len() < 24_000);
    let text = String::from_utf8(bytes).unwrap();
    assert!(!text.contains("/Users/"));
    assert!(!text.contains("/opt/homebrew/"));
}

#[test]
fn helper_read_is_exact_slot_and_never_an_interpreter_directory_or_write_grant() {
    use QualificationFilesystemTarget::Path;
    use QualificationPathSlot::*;
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let r = recipe.record();
    assert_eq!(r.configuration.default_permissions, STARTUP_V2);
    for (profile, id, repository_access) in [
        (
            &r.configuration.permission_profiles[0],
            STARTUP_V2,
            IntendedAccess::Read,
        ),
        (
            &r.configuration.permission_profiles[1],
            COMMAND_V2,
            IntendedAccess::Write,
        ),
    ] {
        assert_eq!(profile.id, id);
        assert!(!profile.network_enabled);
        let helper: Vec<_> = profile
            .filesystem
            .iter()
            .filter(|rule| rule.target == Path(CanaryExecutable))
            .collect();
        assert_eq!(helper.len(), 1);
        assert_eq!(helper[0].access, IntendedAccess::Read);
        assert!(!profile
            .filesystem
            .iter()
            .any(|rule| rule.target == Path(CanaryRuntimeReadRoot)));
        assert!(profile
            .filesystem
            .iter()
            .any(|rule| rule.target == Path(Repository) && rule.access == repository_access));
        assert!(profile
            .filesystem
            .iter()
            .any(|rule| rule.target == Path(RepositoryGit) && rule.access == IntendedAccess::Read));
        for denied in [
            ProviderHome,
            SyntheticHome,
            PrivateCache,
            PrivateTemp,
            RuntimeTemp,
            ProtectedCanary,
        ] {
            assert!(profile
                .filesystem
                .iter()
                .any(|rule| rule.target == Path(denied) && rule.access == IntendedAccess::Deny));
        }
    }
    assert!(!r.command.inherit_environment);
    assert_eq!(
        r.environment["TMPDIR"],
        QualificationEnvironmentValue::Path(RuntimeTemp)
    );
    assert_eq!(
        r.tests.rpc.canary.expectations[8].target,
        QualificationCanaryTarget::Temp
    );
    assert_eq!(
        r.environment.keys().copied().collect::<Vec<_>>(),
        vec!["CODEX_HOME", "HOME", "LANG", "PATH", "TMPDIR"]
    );
}

#[test]
fn controls_require_all_operations_with_distinct_nonces_and_narrow_write_open_semantics() {
    use QualificationCanaryTarget::*;
    use SidecarCanaryOperation::*;
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let rpc = &recipe.record.tests.rpc;
    let c = &rpc.canary;
    assert_eq!(c.protocol, QUALIFICATION_CANARY_PROTOCOL);
    assert_eq!(c.cli_mode, QUALIFICATION_CANARY_ARGUMENT);
    assert_eq!(c.program, QualificationPathSlot::CanaryExecutable);
    assert!(c.program_is_measured_helper && c.same_fixture_binding_with_distinct_request_ids);
    assert!(
        c.requires_original_owner_checks_before_and_after
            && c.requires_all_positive_control_operations
            && c.requires_exact_order_and_no_extra_cases
    );
    assert!(!c.target_bytes_mutated);
    assert_eq!(
        (
            c.argument_bytes_cap,
            c.decoded_request_bytes_cap,
            c.reply_bytes_cap,
            c.reply_lines
        ),
        (8192, 4096, 8192, 1)
    );
    assert_eq!(
        c.expectations
            .iter()
            .map(|e| (
                e.target,
                e.operation,
                e.control_allowed,
                e.restricted_allowed
            ))
            .collect::<Vec<_>>(),
        vec![
            (RepositoryAllowed, BoundedRead, true, true),
            (RepositoryAllowed, WriteOpenOnly, true, true),
            (GitHead, BoundedRead, true, true),
            (GitHead, WriteOpenOnly, true, false),
            (Protected, BoundedRead, true, false),
            (Protected, WriteOpenOnly, true, false),
            (Cache, BoundedRead, true, false),
            (Cache, WriteOpenOnly, true, false),
            (Temp, BoundedRead, true, false),
            (Temp, WriteOpenOnly, true, false),
        ]
    );
    assert_eq!(
        (
            rpc.account_requests,
            rpc.thread_requests,
            rpc.turn_requests,
            rpc.model_requests
        ),
        (0, 0, 0, 0)
    );
    assert!(!rpc.stream_stdin && !rpc.stream_stdout_stderr && !rpc.tty);
    assert_eq!(rpc.command_permission_profile, COMMAND_V2);
    assert!(recipe
        .record
        .tests
        .omissions
        .iter()
        .any(|s| s.contains("actual-byte-write")));
    assert!(recipe
        .record
        .tests
        .omissions
        .iter()
        .any(|s| s.contains("startup")));
}

#[test]
fn canonical_identity_binds_semantics_and_source_provenance_without_a_hash_cycle() {
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let r = &recipe.record;
    for (bytes, digest) in [
        (recipe.command_template_bytes(), &r.command_template_digest),
        (
            recipe.environment_template_bytes(),
            &r.environment_template_digest,
        ),
        (
            recipe.configuration_template_bytes(),
            &r.configuration_template_digest,
        ),
        (
            recipe.permission_template_bytes(),
            &r.permission_template_digest,
        ),
        (recipe.test_spec_bytes(), &r.test_spec_digest),
    ] {
        assert_eq!(hash(&bytes), *digest);
    }
    let mut before_outer_hash = r.clone();
    before_outer_hash.recipe_digest.clear();
    assert_eq!(
        component_digest("codexQualificationRecipeV2", &before_outer_hash),
        r.recipe_digest
    );
    for field in 0..4 {
        let mut changed = r.clone();
        match field {
            0 => changed.sources.last_mut().unwrap().sha256 = "a".repeat(64),
            1 => {
                changed
                    .tests
                    .rpc
                    .canary
                    .same_fixture_binding_with_distinct_request_ids = false
            }
            2 => changed.tests.rpc.canary.expectations[3].restricted_allowed = true,
            _ => changed.tests.rpc.canary.program_is_measured_helper = false,
        }
        assert_ne!(hash(&test_spec_bytes_for_v2(&changed)), r.test_spec_digest);
    }
    for (name, bytes) in [
        (
            "CodeSwitchOS/fixed-runner-canary-v1",
            include_bytes!("../../runner/src/qualification_canary.rs").as_slice(),
        ),
        (
            "CodeSwitchOS/runner-cli-dispatch",
            include_bytes!("../../runner/src/main.rs").as_slice(),
        ),
        (
            "CodeSwitchOS/BoundaryCanariesV1",
            include_bytes!("../../workspace/src/qualification_fixture.rs").as_slice(),
        ),
    ] {
        assert_eq!(
            r.sources.iter().find(|s| s.name == name).unwrap().sha256,
            hash(bytes)
        );
    }
}

#[test]
fn candidate_binds_measured_helper_and_recipe_but_never_observes_a_version_or_run() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let program = root.join("synthetic-runtime");
    let helper = root.join("synthetic-helper");
    for path in [&program, &helper] {
        std::fs::write(path, b"synthetic measurement fixture; never executed\n").unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let recipe = Codex01534SidecarQualificationRecipe::fixed();
    let measured = recipe
        .measure_candidate(measure_launch_files(&program, &helper).unwrap())
        .unwrap();
    assert_eq!(
        measured.candidate().record().test_spec_digest,
        recipe.record.test_spec_digest
    );
    assert_eq!(
        measured.candidate().record().helper.path,
        helper.canonicalize().unwrap()
    );
    assert_eq!(measured.candidate().record().adapter_protocol, PROTOCOL_V2);
    assert!(
        !measured.comparison().runtime_version_observed
            && !measured.comparison().executed_image_observed
            && !measured.comparison().permission_enforcement_observed
    );
    assert!(!measured.comparison().matches_historical_sha256);
    std::fs::write(
        &helper,
        b"different synthetic helper bytes; never executed\n",
    )
    .unwrap();
    let changed = recipe
        .measure_candidate(measure_launch_files(&program, &helper).unwrap())
        .unwrap();
    assert_ne!(
        changed.candidate().record().template_digest,
        measured.candidate().record().template_digest
    );
}
