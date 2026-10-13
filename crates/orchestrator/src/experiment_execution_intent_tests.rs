use super::super::super::tests::Fixture;
use super::super::tests::{native_counts, prepared_for_configuration, FakePlatform};
use super::*;
use std::{
    cell::{Cell, RefCell},
    fs,
};
type Owner<'a> = ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>>;
thread_local! {static ROLLBACK:Cell<u64>=const{Cell::new(0)};static EXPIRED:Cell<bool>=const{Cell::new(false)};static AFTER_READS:RefCell<Option<Box<dyn FnOnce()>>>=const{RefCell::new(None)};}
pub(super) fn budget_override() -> Option<Duration> {
    EXPIRED.get().then_some(Duration::ZERO)
}
pub(super) fn after_reads() {
    if let Some(callback) = AFTER_READS.with(|s| s.borrow_mut().take()) {
        callback();
    }
}
pub(super) fn projection_read(
    store: &Store,
    id: Uuid,
    projection: Option<codeswitch_storage::Projection>,
) -> Result<Option<codeswitch_storage::Projection>> {
    match ROLLBACK.get() {
        0 => Ok(projection),
        u64::MAX => Ok(None),
        revision => {
            let saved = store
                .load_command_evidence(&key(id), &command(id, revision))
                .map_err(storage)?
                .ok_or_else(invalid_intent)?;
            Ok(Some(codeswitch_storage::Projection {
                revision,
                value: saved.projection,
            }))
        }
    }
}
fn staged(f: &Fixture) -> (Owner<'_>, configuration::ConfigurationState) {
    let mut owner = prepared_for_configuration(f, true);
    let mut config = configuration::ConfigurationState::new(&owner).unwrap();
    for _ in 0..3 {
        config.advance(&mut owner).unwrap();
    }
    (owner, config)
}
fn request(config: &configuration::ConfigurationState) -> ExperimentExecutionIntentRequest {
    let record = &config.record().unwrap().record;
    ExperimentExecutionIntentRequest {
        command_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
        expected_configuration_revision: record.revision,
        expected_binding_digest: record.binding.binding_digest.clone(),
    }
}
fn snapshot(f: &Fixture) -> Result<Option<ExperimentExecutionIntentHistory>> {
    ExperimentWorkspaceService::new(&f.service.store)
        .execution_intent_snapshot(&f.session, f.command.experiment_id)
}
fn prepare<'a>(
    f: &'a Fixture,
) -> (
    Owner<'a>,
    configuration::ConfigurationState,
    ExecutionIntentState,
) {
    let (mut owner, config) = staged(f);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    state.advance(&mut owner, &config, &r).unwrap();
    (owner, config, state)
}
#[test]
fn exact_original_owner_intent_keeps_prior_receipts_capacity_and_effect_counters_unchanged() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let counts = native_counts(&owner.backend.platform);
    let prior_workspace = serde_json::to_vec(owner.record().unwrap()).unwrap();
    let prior_config = serde_json::to_vec(config.record().unwrap()).unwrap();
    let prior_execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let prior_reservation = read_reservation(&f.service.store).unwrap();
    let mut state = ExecutionIntentState::new(&r).unwrap();
    let saved = state.advance(&mut owner, &config, &r).unwrap().clone();
    assert_eq!(saved.record.revision, 1);
    assert!(!saved.record.execution_available);
    assert!(!saved.record.native_effects_started);
    assert!(!saved.record.user_approval_verified);
    assert!(saved.record.binding.requested_data_only);
    assert!(!saved.record.binding.native_effects_authorized);
    assert_eq!(counts(), (1, 1, 1, 0));
    assert_eq!(
        serde_json::to_vec(owner.record().unwrap()).unwrap(),
        prior_workspace
    );
    assert_eq!(
        serde_json::to_vec(config.record().unwrap()).unwrap(),
        prior_config
    );
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
        prior_execution
    );
    assert_eq!(
        read_reservation(&f.service.store).unwrap(),
        prior_reservation
    );
    assert!(state.anchor.is_some());
    assert_eq!(state.prepared.as_ref(), Some(&saved.record.binding));
    assert_eq!(snapshot(&f).unwrap(), Some(saved.clone()));
    assert_eq!(state.advance(&mut owner, &config, &r).unwrap(), &saved);
    assert!(!f.dir.path().join("execution-marker").exists());
}
#[test]
fn fixed_three_frame_bytes_and_distinct_stage_identities_match_pinned_schema() {
    use base64::Engine;
    let f = Fixture::new();
    let (_owner, _config, state) = prepare(&f);
    let b = &state.record().unwrap().record.binding;
    let expected_init=format!("{{\"id\":1,\"method\":\"initialize\",\"params\":{{\"capabilities\":{{\"experimentalApi\":true}},\"clientInfo\":{{\"name\":\"codeswitchos-qualification\",\"version\":\"{}\"}}}}}}\n",env!("CARGO_PKG_VERSION"));
    assert_eq!(b.frames[0].bytes, expected_init);
    assert_eq!(
        b.frames[1].bytes,
        "{\"method\":\"initialized\",\"params\":{}}\n"
    );
    let command: serde_json::Value = serde_json::from_str(&b.frames[2].bytes).unwrap();
    assert_eq!(command["id"], 2);
    assert_eq!(command["method"], "command/exec");
    let params = command["params"].as_object().unwrap();
    assert_eq!(
        params.keys().map(String::as_str).collect::<Vec<_>>(),
        vec![
            "command",
            "cwd",
            "env",
            "outputBytesCap",
            "permissionProfile",
            "streamStdin",
            "streamStdoutStderr",
            "timeoutMs",
            "tty"
        ]
    );
    let schema: serde_json::Value = serde_json::from_slice(include_bytes!(
        "../tests/fixtures/codex-0.153.4-qualification/CommandExecParams.json"
    ))
    .unwrap();
    for name in params.keys() {
        assert!(schema["properties"].get(name).is_some());
    }
    assert_eq!(
        params["permissionProfile"],
        "codeswitch_qualification_command_rw_v2"
    );
    assert_eq!(
        params["cwd"],
        serde_json::to_value(&b.configuration.command.working_directory).unwrap()
    );
    assert_eq!(
        params["env"],
        serde_json::to_value(&b.configuration.environment).unwrap()
    );
    assert_eq!(params["timeoutMs"], 10_000);
    assert_eq!(params["outputBytesCap"], 65_536);
    for name in ["streamStdin", "streamStdoutStderr", "tty"] {
        assert_eq!(params[name], false);
    }
    let argv = params["command"].as_array().unwrap();
    assert_eq!(argv.len(), 3);
    assert_eq!(argv[0], b.measurement.helper.path.to_str().unwrap());
    assert_eq!(argv[1], "--qualification-canary-v1");
    let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(argv[2].as_str().unwrap())
        .unwrap();
    let restricted: codeswitch_runner::qualification_canary::QualificationCanaryRequest =
        serde_json::from_slice(&decoded).unwrap();
    assert_eq!(restricted, b.restricted_request);
    assert_ne!(
        b.positive_request.request_id,
        b.restricted_request.request_id
    );
    assert_eq!(
        b.positive_request.target_inodes,
        b.restricted_request.target_inodes
    );
    assert_eq!(b.positive_request.device, b.restricted_request.device);
    assert_ne!(
        b.positive_launch.binding.runner_instance,
        b.restricted_launch.binding.runner_instance
    );
    for launch in [&b.positive_launch, &b.restricted_launch] {
        assert_eq!(launch.protocol_version, 5);
        assert!(
            launch.binding.run_id.is_nil()
                && launch.binding.action_id.is_nil()
                && launch.binding.dispatch_id.is_nil()
        );
        assert_eq!(launch.binding.authority_digest, b.authority_digest);
    }
    assert_eq!(b.limits.terminal_mirror_bytes, 65_536);
    assert_eq!(b.limits.duplex_aggregate_bytes, 262_144);
    assert_eq!(b.limits.app_server_line_bytes, 65_536);
    assert_eq!(b.limits.app_server_transcript_bytes, 131_072);
    assert!(!b.effective_environment_observed);
}
#[test]
fn every_fixed_source_and_frame_participates_in_immutable_binding() {
    let f = Fixture::new();
    let (_owner, _config, state) = prepare(&f);
    let b = &state.record().unwrap().record.binding;
    assert_eq!(b.sources.len(), 12);
    assert!(b
        .sources
        .iter()
        .any(|s| s.name == "fixed-transcript-parser"));
    assert!(b.sources.iter().any(|s| s.name == "file-measurement"));
    for change in 0..5 {
        let mut bad = b.clone();
        match change {
            0 => bad.sources[0].sha256 = "a".repeat(64),
            1 => bad.frames[0].bytes.push(' '),
            2 => bad.limits.terminal_mirror_bytes += 1,
            3 => bad.measurement.runtime.sha256 = "b".repeat(64),
            _ => bad.positive_request.request_id = bad.restricted_request.request_id,
        };
        assert!(recipe::validate(&bad).is_err());
    }
    let original = b.authority_digest.clone();
    let mut changed = b.clone();
    changed.sources[0].sha256 = "c".repeat(64);
    changed.binding_digest.clear();
    changed.authority_digest.clear();
    changed.positive_launch.binding.authority_digest.clear();
    changed.restricted_launch.binding.authority_digest.clear();
    changed.positive_launch_bytes.clear();
    changed.positive_launch_sha256.clear();
    changed.restricted_launch_bytes.clear();
    changed.restricted_launch_sha256.clear();
    assert_ne!(
        hash(&("experimentExecutionInputsV1", &changed)).unwrap(),
        original
    );
}
#[test]
fn no_implicit_intent_from_reservation_preparation_or_staging_and_request_fields_are_narrow() {
    let f = Fixture::new();
    let (owner, config) = staged(&f);
    assert!(snapshot(&f).unwrap().is_none());
    assert!(!owner.stop.is_cancelled());
    let good = request(&config);
    for field in [
        "actor",
        "program",
        "arguments",
        "environment",
        "frames",
        "path",
        "userApproved",
    ] {
        let mut value = serde_json::to_value(&good).unwrap();
        value[field] = serde_json::json!(true);
        assert!(serde_json::from_value::<ExperimentExecutionIntentRequest>(value).is_err());
    }
    for bad in [
        ExperimentExecutionIntentRequest {
            command_id: Uuid::nil(),
            ..good.clone()
        },
        ExperimentExecutionIntentRequest {
            attempt_id: good.command_id,
            ..good.clone()
        },
        ExperimentExecutionIntentRequest {
            expected_configuration_revision: 4,
            ..good.clone()
        },
    ] {
        assert!(ExecutionIntentState::new(&bad).is_err());
    }
}
#[test]
fn stopped_owner_wrong_binding_and_reused_original_request_do_not_prepare() {
    for case in 0..4 {
        let f = Fixture::new();
        let (mut owner, config) = staged(&f);
        let mut r = request(&config);
        match case {
            0 => owner.request_stop(),
            1 => r.expected_binding_digest = "a".repeat(64),
            2 => r.command_id = f.command.command_id,
            _ => r.attempt_id = f.command.experiment_id,
        };
        let mut state = ExecutionIntentState::new(&r).unwrap();
        assert!(state.advance(&mut owner, &config, &r).is_err());
        assert!(state.anchor.is_none());
        assert!(snapshot(&f).unwrap().is_none());
    }
}
#[test]
fn changed_helper_config_or_fixture_denies_intent_without_new_effects() {
    for case in 0..3 {
        let f = Fixture::new();
        let (mut owner, config) = staged(&f);
        let r = request(&config);
        match case {
            0 => fs::write(f.dir.path().join("helper"), b"changed").unwrap(),
            1 => fs::write(
                config
                    .record()
                    .unwrap()
                    .record
                    .binding
                    .paths
                    .configuration_root
                    .join("provider-home/config.toml"),
                b"changed",
            )
            .unwrap(),
            _ => fs::write(
                owner
                    .backend
                    .fixture
                    .as_ref()
                    .unwrap()
                    .root()
                    .join("repository/allowed.txt"),
                b"changed",
            )
            .unwrap(),
        };
        let mut state = ExecutionIntentState::new(&r).unwrap();
        assert!(state.advance(&mut owner, &config, &r).is_err());
        assert!(snapshot(&f).unwrap().is_none());
        assert!(owner.stop.is_cancelled());
    }
}
#[test]
fn failed_commit_retains_exact_measurement_requests_and_anchor_for_ack_retry() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.advance(&mut owner, &config, &r),
        Err(Error::Persistence(_))
    ));
    assert!(snapshot(&f).unwrap().is_none());
    let pending = state.pending.clone().unwrap();
    let ids = state.anchor.as_ref().unwrap().identities().clone();
    assert!(!owner.stop.is_cancelled());
    let saved = state.advance(&mut owner, &config, &r).unwrap().clone();
    assert_eq!(saved.record, pending);
    assert_eq!(state.anchor.as_ref().unwrap().identities(), &ids);
    assert!(state.pending.is_none());
}
#[test]
fn lost_ack_then_stop_recovers_original_intent_before_single_stopped_receipt() {
    let f = Fixture::new();
    let (mut owner, mut config) = staged(&f);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    FAULT.set(2);
    assert!(matches!(
        state.advance(&mut owner, &config, &r),
        Err(Error::Persistence(_))
    ));
    let saved = snapshot(&f).unwrap().unwrap();
    assert_eq!(state.pending.as_ref(), Some(&saved.record));
    assert!(state.record().is_none());
    owner.request_stop();
    config.advance(&mut owner).unwrap();
    owner.advance().unwrap();
    assert_eq!(state.advance(&mut owner, &config, &r).unwrap(), &saved);
    let end = state.advance(&mut owner, &config, &r).unwrap().clone();
    assert_eq!(end.record.revision, 2);
    assert_eq!(
        end.record.phase,
        ExperimentExecutionIntentPhase::StoppedBeforeLaunch
    );
    assert_eq!(end.record.binding, saved.record.binding);
    assert_eq!(state.advance(&mut owner, &config, &r).unwrap(), &end);
    assert!(state.anchor.is_some());
}
#[test]
fn other_request_ids_cannot_reprepare_or_replace_original_intent() {
    let f = Fixture::new();
    let (mut owner, config, mut state) = prepare(&f);
    let saved = state.record().unwrap().clone();
    let other = request(&config);
    assert!(state.advance(&mut owner, &config, &other).is_err());
    assert_eq!(snapshot(&f).unwrap(), Some(saved.clone()));
    assert!(!owner.stop.is_cancelled());
    let mut competing = ExecutionIntentState::new(&other).unwrap();
    assert!(competing.advance(&mut owner, &config, &other).is_err());
    assert!(competing.anchor.is_none());
    assert_eq!(snapshot(&f).unwrap(), Some(saved));
}
#[test]
fn fresh_core_fences_pending_owner_while_original_history_remains_readable() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    FAULT.set(2);
    assert!(state.advance(&mut owner, &config, &r).is_err());
    let saved = snapshot(&f).unwrap().unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(state.advance(&mut owner, &config, &r).is_err());
    assert!(state.pending.is_some());
    assert!(owner.stop.is_cancelled());
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .execution_intent_snapshot(&next, f.command.experiment_id)
            .unwrap(),
        Some(saved)
    );
}
#[test]
fn recheck_after_reads_rejects_core_change_without_publishing_intent() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let store = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    AFTER_READS.with(|s| {
        *s.borrow_mut() = Some(Box::new(move || {
            crate::service::CoordinatorService::new(store)
                .begin_execution_lifecycle()
                .unwrap();
        }))
    });
    let mut state = ExecutionIntentState::new(&r).unwrap();
    assert!(state.advance(&mut owner, &config, &r).is_err());
    assert!(state.anchor.is_some());
    assert!(state.pending.is_none());
    assert!(f
        .service
        .store
        .load_projection(&key(f.command.experiment_id))
        .unwrap()
        .is_none());
}
#[test]
fn independent_deadline_and_caught_read_panic_cancel_same_original_token() {
    for panic in [false, true] {
        let f = Fixture::new();
        let (mut owner, config) = staged(&f);
        let r = request(&config);
        let stop = owner.stop_token();
        if panic {
            AFTER_READS
                .with(|s| *s.borrow_mut() = Some(Box::new(|| panic!("synthetic after reads"))))
        } else {
            EXPIRED.set(true)
        };
        let mut state = ExecutionIntentState::new(&r).unwrap();
        assert!(state.advance(&mut owner, &config, &r).is_err());
        EXPIRED.set(false);
        assert!(stop.is_cancelled());
        assert!(snapshot(&f).unwrap().is_none());
        assert!(state.advance(&mut owner, &config, &r).is_err());
        assert_eq!(state.anchor.is_some(), panic);
    }
}
#[test]
fn restart_returns_only_history_and_preserves_original_physical_effects() {
    let f = Fixture::new();
    let (owner, config, state) = prepare(&f);
    let saved = state.record().unwrap().clone();
    let root = saved
        .record
        .binding
        .configuration
        .paths
        .configuration_root
        .clone();
    drop(state);
    drop(config);
    drop(owner);
    let store = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    let service = crate::service::CoordinatorService::new(store);
    let core = service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        ExperimentWorkspaceService::new(&service.store)
            .execution_intent_snapshot(&core, f.command.experiment_id)
            .unwrap(),
        Some(saved)
    );
    assert!(root.join("provider-home/config.toml").is_file());
}
#[test]
fn missing_head_rollback_orphan_events_and_unknown_receipts_fail_closed() {
    for mode in 0..4 {
        let f = Fixture::new();
        let (mut owner, config, mut state) = prepare(&f);
        let r = state.request.clone();
        match mode {
            0 => ROLLBACK.set(u64::MAX),
            1 => {
                owner.request_stop();
                state.advance(&mut owner, &config, &r).unwrap();
                ROLLBACK.set(1)
            }
            2 => {
                f.service
                    .store
                    .commit(
                        "foreign",
                        0,
                        "foreign-cmd",
                        &serde_json::json!({}),
                        &[NewEvent::new(
                            domain(f.command.experiment_id),
                            "foreign",
                            serde_json::json!({}),
                        )],
                    )
                    .unwrap();
            }
            _ => {
                f.service
                    .store
                    .commit(
                        "foreign",
                        0,
                        &command(f.command.experiment_id, 99),
                        &serde_json::json!({}),
                        &[],
                    )
                    .unwrap();
            }
        }
        assert!(snapshot(&f).is_err());
        ROLLBACK.set(0);
    }
    let f = Fixture::new();
    let (_owner, _config) = staged(&f);
    f.service
        .store
        .commit(
            "orphan",
            0,
            "orphan-cmd",
            &serde_json::json!({}),
            &[NewEvent::new(
                domain(f.command.experiment_id),
                "orphan",
                serde_json::json!({}),
            )],
        )
        .unwrap();
    assert!(snapshot(&f).is_err());
}
#[test]
fn tampered_index_or_primary_projection_cannot_relabel_original_receipts() {
    for index in [false, true] {
        let f = Fixture::new();
        let (_owner, _config, state) = prepare(&f);
        let id = f.command.experiment_id;
        if index {
            f.service
                .store
                .commit(
                    &index_key(id),
                    1,
                    "tamper-index",
                    &serde_json::json!({"commandId":Uuid::new_v4()}),
                    &[],
                )
                .unwrap();
        } else {
            let mut value = serde_json::to_value(state.record().unwrap().record.clone()).unwrap();
            value["binding"]["frames"][0]["bytes"] = serde_json::json!("foreign\n");
            f.service
                .store
                .commit(&key(id), 1, "tamper-head", &value, &[])
                .unwrap();
        }
        assert!(snapshot(&f).is_err());
    }
}

#[test]
fn authority_preimage_and_final_launch_bytes_have_independent_cycle_free_hashes() {
    let f = Fixture::new();
    let (_owner, _config, state) = prepare(&f);
    let binding = &state.record().unwrap().record.binding;
    for (description, wire, digest) in [
        (
            &binding.positive_launch,
            &binding.positive_launch_bytes,
            &binding.positive_launch_sha256,
        ),
        (
            &binding.restricted_launch,
            &binding.restricted_launch_bytes,
            &binding.restricted_launch_sha256,
        ),
    ] {
        let expected = serde_json::json!({"protocolVersion":5,"binding":description.binding,"command":{"program":description.program,"arguments":description.arguments,"workingDirectory":description.working_directory,"environment":description.environment},"policy":{"heartbeatTimeoutMs":1000,"maxRuntimeMs":30000,"stopGraceMs":250,"maxOutputBytes":65536,"ioMode":"duplex"}});
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(wire).unwrap(),
            expected
        );
        assert_eq!(&format!("{:x}", Sha256::digest(wire.as_bytes())), digest);
        let validated: codeswitch_runner::RunnerLaunch = serde_json::from_str(wire).unwrap();
        validated.validate().unwrap();
    }
    let mut preimage = binding.clone();
    preimage.binding_digest.clear();
    assert_eq!(
        format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&("experimentExecutionBindingV1", &preimage)).unwrap()
            )
        ),
        binding.binding_digest
    );
    preimage.authority_digest.clear();
    preimage.positive_launch.binding.authority_digest.clear();
    preimage.restricted_launch.binding.authority_digest.clear();
    preimage.positive_launch_bytes.clear();
    preimage.positive_launch_sha256.clear();
    preimage.restricted_launch_bytes.clear();
    preimage.restricted_launch_sha256.clear();
    assert_eq!(
        format!(
            "{:x}",
            Sha256::digest(
                serde_json::to_vec(&("experimentExecutionInputsV1", &preimage)).unwrap()
            )
        ),
        binding.authority_digest
    );
}
#[test]
fn stop_after_measurement_before_commit_does_not_create_intent_or_reset_prior_journals() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let stop = owner.stop_token();
    let original = serde_json::to_vec(owner.record().unwrap()).unwrap();
    let staged = serde_json::to_vec(config.record().unwrap()).unwrap();
    AFTER_READS.with(|s| *s.borrow_mut() = Some(Box::new(move || stop.cancel())));
    let mut state = ExecutionIntentState::new(&r).unwrap();
    assert!(state.advance(&mut owner, &config, &r).is_err());
    assert!(state.anchor.is_some());
    assert!(snapshot(&f).unwrap().is_none());
    assert_eq!(
        serde_json::to_vec(owner.record().unwrap()).unwrap(),
        original
    );
    assert_eq!(
        serde_json::to_vec(config.record().unwrap()).unwrap(),
        staged
    );
}

#[test]
fn before_commit_failure_then_stop_or_physical_drift_cannot_publish_a_fresh_intent() {
    for drift in 0..4 {
        let f = Fixture::new();
        let (mut owner, config) = staged(&f);
        let r = request(&config);
        let mut state = ExecutionIntentState::new(&r).unwrap();
        FAULT.set(1);
        assert!(matches!(
            state.advance(&mut owner, &config, &r),
            Err(Error::Persistence(_))
        ));
        let pending = state.pending.clone().unwrap();
        assert!(snapshot(&f).unwrap().is_none());
        let identity = state.anchor.as_ref().unwrap().identities().clone();
        match drift {
            0 => owner.request_stop(),
            1 => fs::write(f.dir.path().join("helper"), b"late changed helper").unwrap(),
            2 => fs::write(
                config
                    .record()
                    .unwrap()
                    .record
                    .binding
                    .paths
                    .configuration_root
                    .join("provider-home/config.toml"),
                b"late changed config",
            )
            .unwrap(),
            _ => fs::write(
                owner
                    .backend
                    .fixture
                    .as_ref()
                    .unwrap()
                    .root()
                    .join("repository/allowed.txt"),
                b"late changed fixture",
            )
            .unwrap(),
        }
        assert!(state.advance(&mut owner, &config, &r).is_err());
        assert!(snapshot(&f).unwrap().is_none());
        assert_eq!(state.pending.as_ref(), Some(&pending));
        assert_eq!(state.anchor.as_ref().unwrap().identities(), &identity);
        assert!(state.record().is_none());
        assert!(owner.stop.is_cancelled());
    }
}
#[test]
fn already_committed_lost_ack_remains_historical_even_after_physical_drift() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    FAULT.set(2);
    assert!(matches!(
        state.advance(&mut owner, &config, &r),
        Err(Error::Persistence(_))
    ));
    let saved = snapshot(&f).unwrap().unwrap();
    fs::write(f.dir.path().join("helper"), b"late changed helper").unwrap();
    owner.request_stop();
    assert_eq!(state.advance(&mut owner, &config, &r).unwrap(), &saved);
    assert!(state.pending.is_none());
    let stopped = state.advance(&mut owner, &config, &r).unwrap();
    assert_eq!(
        stopped.record.phase,
        ExperimentExecutionIntentPhase::StoppedBeforeLaunch
    );
    assert_eq!(stopped.record.binding, saved.record.binding);
}

#[test]
fn preparation_budget_is_fresh_but_pending_retry_never_resets_its_deadline() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    owner.backend.budget.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    let r = request(&config);
    let mut state = ExecutionIntentState::new(&r).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.advance(&mut owner, &config, &r),
        Err(Error::Persistence(_))
    ));
    assert!(state.prepared.is_some());
    let pending = state.pending.clone();
    state.budget.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    assert!(state.advance(&mut owner, &config, &r).is_err());
    assert!(owner.stop.is_cancelled());
    assert_eq!(state.pending, pending);
    assert!(snapshot(&f).unwrap().is_none());
}

#[test]
fn actual_intent_original_index_inventory_and_stop_remain_metadata_only() {
    let f = Fixture::new();
    let (mut owner, mut config, mut state) = prepare(&f);
    let id = f.command.experiment_id;
    let first = state.record().unwrap().clone();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let original = f
        .service
        .store
        .read_native_experiment_execution_intent_original(id, 1)
        .unwrap()
        .unwrap();
    assert_eq!(original.projection, value(&first.record).unwrap());
    let primary = f
        .service
        .store
        .authenticated_command_projection(&key(id), &first.command_id)
        .unwrap()
        .unwrap();
    let application = InventoryOwnership {
        application: true,
        projects: vec![],
    };
    assert_eq!(primary.ownership, application);
    assert_eq!(
        f.service
            .store
            .event_ownership(first.event_sequence)
            .unwrap(),
        Some(application.clone())
    );
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let index = f
            .service
            .store
            .authenticated_projection_from_original_primary(
                &gate,
                &key(id),
                &first.command_id,
                &index_key(id),
            )
            .unwrap();
        assert_eq!(index.ownership(), &application);
        assert_eq!(index.projection().revision, 1);
        assert_eq!(
            index.projection().value,
            value(&IntentIndex::of(&first.record)).unwrap()
        );
        assert_eq!(index.original().projection, primary.projection);
    }
    // Stop can advance both original sources before the exact stopped receipt.
    owner.request_stop();
    owner.advance().unwrap();
    config.advance(&mut owner).unwrap();
    let request = state.request.clone();
    let stopped = state
        .advance(&mut owner, &config, &request)
        .unwrap()
        .clone();
    assert_eq!(stopped.record.revision, 2);
    assert!(stopped.record.stop_requested);
    assert!(!stopped.record.native_effects_started);
    assert!(!stopped.record.user_approval_verified);
    assert!(!stopped.record.execution_available);
    assert_eq!(native(), before_native);
    assert_eq!(
        f.service
            .store
            .read_native_experiment_execution_intent_original(id, 1)
            .unwrap(),
        Some(original.clone())
    );
    let reopened = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_execution_intent_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        reopened
            .read_native_experiment_execution_intent_original(id, 2)
            .unwrap()
            .unwrap()
            .projection,
        value(&stopped.record).unwrap()
    );
    assert_eq!(snapshot(&f).unwrap(), Some(stopped));
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&Uuid::new_v4().to_string())
        .unwrap();
    let resource = inventory
        .resources
        .iter()
        .find(|r| r.resource.identity == configuration::configuration_key(id))
        .unwrap();
    assert_eq!(
        resource.resource.kind,
        InventoryResourceKind::ManagedResource
    );
    assert_eq!(resource.resource.bytes, None);
    assert!(resource.referenced_by_application);
    assert!(resource.referenced_by_projects.is_empty());
    assert!(!resource.physical_state_verified);
    assert!(!f.dir.path().join("execution-marker").exists());
}

#[test]
fn actual_intent_owner_recovers_legacy_original_and_index_before_stopped_retry() {
    let f = Fixture::new();
    let (mut owner, config) = staged(&f);
    let request = request(&config);
    let mut state = ExecutionIntentState::new(&request).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.advance(&mut owner, &config, &request),
        Err(Error::Persistence(_))
    ));
    let record = state.pending.as_ref().unwrap().clone();
    let id = f.command.experiment_id;
    let guards = [
        current(&f.service.store, &f.session).unwrap(),
        ProjectionGuard {
            key: super::super::super::key(id),
            expected_revision: owner.record().unwrap().record.revision,
        },
        ProjectionGuard {
            key: configuration::configuration_key(id),
            expected_revision: config.record().unwrap().record.revision,
        },
    ];
    f.service
        .store
        .commit_with_updates(
            &key(id),
            0,
            &command(id, 1),
            &value(&record).unwrap(),
            &[event(&record).unwrap()],
            &[ProjectionUpdate {
                key: index_key(id),
                expected_revision: 0,
                value: value(&IntentIndex::of(&record)).unwrap(),
            }],
            &guards,
        )
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(&key(id), &command(id, 1))
        .unwrap()
        .unwrap();
    let project = Uuid::new_v4().to_string();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project)
        .unwrap();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    fs::write(f.dir.path().join("helper"), b"after original intent").unwrap();
    owner.request_stop();
    assert_eq!(
        state.advance(&mut owner, &config, &request).unwrap().record,
        record
    );
    assert!(state.pending.is_none());
    assert_eq!(native(), before_native);
    assert_eq!(
        f.service
            .store
            .read_native_experiment_execution_intent_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        f.service
            .store
            .project_deletion_inventory(&project)
            .unwrap(),
        inventory
    );
    assert!(matches!(
        f.service
            .store
            .authenticated_command_projection(&key(id), &command(id, 1)),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert_eq!(
        state
            .advance(&mut owner, &config, &request)
            .unwrap()
            .record
            .revision,
        2
    );
    assert_eq!(native(), before_native);
    assert!(!f.dir.path().join("execution-marker").exists());
}

#[test]
fn actual_intent_owner_refuses_erased_declared_inventory_without_effect_or_new_receipt() {
    let f = Fixture::new();
    let (mut owner, config, mut state) = prepare(&f);
    let id = f.command.experiment_id;
    let saved = state.record().unwrap().clone();
    let request = state.request.clone();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&saved.command_id]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [&saved.command_id]
        )
        .unwrap(),
        1
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(f
        .service
        .store
        .read_native_experiment_execution_intent_original(id, 1)
        .is_err());
    assert!(snapshot(&f).is_err());
    owner.request_stop();
    assert!(state.advance(&mut owner, &config, &request).is_err());
    assert_eq!(state.record(), Some(&saved));
    assert_eq!(count(), before);
    assert_eq!(native(), before_native);
    assert!(!f.dir.path().join("execution-marker").exists());
}

#[test]
fn missing_all_public_intent_locators_never_recreates_original_over_protected_witnesses() {
    let f = Fixture::new();
    let (mut owner, config, state) = prepare(&f);
    let id = f.command.experiment_id;
    let saved = state.record().unwrap().clone();
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute(
        "DELETE FROM outbox WHERE event_sequence=?1",
        [saved.event_sequence],
    )
    .unwrap();
    c.execute(
        "DELETE FROM event_search WHERE rowid=?1",
        [saved.event_sequence],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM events WHERE sequence=?1",
            [saved.event_sequence]
        )
        .unwrap(),
        1
    );
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)", [&saved.command_id]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    c.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [&saved.command_id],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [&saved.command_id]
        )
        .unwrap(),
        1
    );
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key IN (?1,?2)",
            [key(id), index_key(id)]
        )
        .unwrap(),
        2
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(snapshot(&f).is_err());
    let next = request(&config);
    let mut new_state = ExecutionIntentState::new(&next).unwrap();
    assert!(new_state.advance(&mut owner, &config, &next).is_err());
    assert!(new_state.anchor.is_none());
    assert!(new_state.record().is_none());
    assert_eq!(count(), before);
    assert_eq!(native(), before_native);
    assert!(!f.dir.path().join("execution-marker").exists());
}
