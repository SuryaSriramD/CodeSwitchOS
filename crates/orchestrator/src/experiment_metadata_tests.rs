use super::super::super::tests::Fixture;
use super::super::tests::{native_counts, prepared_for_configuration, FakePlatform};
use super::*;
use std::cell::Cell;
type Owner<'a> = ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>>;
thread_local! { pub(super) static MISSING_HEAD: Cell<bool> = const { Cell::new(false) }; }
fn prepared(f: &Fixture) -> (Owner<'_>, configuration::ConfigurationState) {
    let mut owner = prepared_for_configuration(f, true);
    let mut config = configuration::ConfigurationState::new(&owner).unwrap();
    for _ in 0..3 {
        config.advance(&mut owner).unwrap();
    }
    (owner, config)
}
fn request(config: &configuration::ConfigurationState) -> ExperimentMetadataRequest {
    ExperimentMetadataRequest {
        command_id: Uuid::new_v4(),
        attempt_id: Uuid::new_v4(),
        expected_configuration_revision: 3,
        expected_binding_digest: config
            .record()
            .unwrap()
            .record
            .binding
            .binding_digest
            .clone(),
    }
}
fn snapshot(f: &Fixture) -> Result<Option<ExperimentMetadataHistory>> {
    ExperimentWorkspaceService::new(&f.service.store)
        .metadata_snapshot(&f.session, f.command.experiment_id)
}
#[test]
fn claim_has_no_staging_launch_or_grant_and_history_cannot_create_an_owner() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let counts = native_counts(&owner.backend.platform);
    let before = counts();
    let old = (
        value(owner.record().unwrap()).unwrap(),
        value(config.record().unwrap()).unwrap(),
    );
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    state.request(&owner, &config, &r).unwrap();
    let saved = snapshot(&f).unwrap().unwrap();
    assert_eq!(saved.record.phase, ExperimentMetadataPhase::StagingClaimed);
    assert!(!saved.record.binding.configuration_root.exists());
    assert!(state.stager.is_none() && state.listener.is_none() && state.stages.is_empty());
    assert!(
        !saved.record.execution_available
            && !saved.record.qualification_advanced
            && !saved.record.resources_released
    );
    assert!(MetadataState::new(&owner, &config, &r).is_err());
    assert_eq!(counts(), before);
    assert_eq!(
        (
            value(owner.record().unwrap()).unwrap(),
            value(config.record().unwrap()).unwrap()
        ),
        old
    );
}
#[test]
fn lost_staging_claim_ack_returns_only_exact_prior_record_without_effects() {
    for at in [1, 2] {
        let f = Fixture::new();
        let (owner, config) = prepared(&f);
        let r = request(&config);
        let mut state = MetadataState::new(&owner, &config, &r).unwrap();
        FAULT.set(at);
        assert!(matches!(
            state.request(&owner, &config, &r),
            Err(Error::Persistence(_))
        ));
        assert!(state.persistence_pending() && !state.staging_attempted);
        assert!(state.stager.is_none() && state.listener.is_none());
        let mut foreign = r.clone();
        foreign.command_id = Uuid::new_v4();
        assert!(state.request(&owner, &config, &foreign).is_err());
        let saved = state.request(&owner, &config, &r).unwrap().clone();
        assert_eq!(snapshot(&f).unwrap(), Some(saved.clone()));
        assert_eq!(state.request(&owner, &config, &r).unwrap(), &saved);
        assert!(!state.staging_attempted && !saved.record.binding.configuration_root.exists());
    }
}
#[test]
fn stopped_original_owner_records_failure_before_any_staging() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    state.request(&owner, &config, &r).unwrap();
    owner.stop.cancel();
    state.advance(&owner, &config).unwrap();
    let saved = snapshot(&f).unwrap().unwrap();
    assert_eq!(
        saved.record.phase,
        ExperimentMetadataPhase::ReconciliationRequired
    );
    assert_eq!(saved.record.staging_attempted, Some(false));
    assert_eq!(
        saved.record.failure,
        Some(ExperimentMetadataFailure::Stopped)
    );
    assert!(saved.record.launches.is_empty() && saved.record.observations.is_empty());
    assert!(!saved.record.binding.configuration_root.exists());
}
#[test]
fn missing_head_with_original_index_or_receipt_never_becomes_fresh() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    state.request(&owner, &config, &r).unwrap();
    MISSING_HEAD.set(true);
    assert!(snapshot(&f).is_err());
    assert!(state.advance(&owner, &config).is_err());
    MISSING_HEAD.set(false);
    assert!(!state.staging_attempted && state.stager.is_none());
    assert!(owner.stop.is_cancelled());
    assert!(MetadataState::new(&owner, &config, &r).is_err());
}
#[cfg(target_os = "macos")]
#[test]
fn lost_launch_batch_ack_retains_original_stager_listener_and_unconsumed_launches() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    state.request(&owner, &config, &r).unwrap();
    FAULT.set(2);
    assert!(matches!(
        state.advance(&owner, &config),
        Err(Error::Persistence(_))
    ));
    assert!(state.staging_attempted && state.persistence_pending());
    let root = state.stager.as_ref().unwrap().root_path();
    let inode = fs::metadata(&root).unwrap().ino();
    let port = state.listener.as_ref().unwrap().port().unwrap();
    let saved = snapshot(&f).unwrap().unwrap();
    assert_eq!(saved.record.phase, ExperimentMetadataPhase::LaunchesClaimed);
    assert_eq!(saved.record.launches.len(), 3);
    state.advance(&owner, &config).unwrap(); // Lost ACK only, not a first spawn.
    assert_eq!(state.record(), Some(&saved));
    assert_eq!(fs::metadata(&root).unwrap().ino(), inode);
    assert_eq!(state.listener.as_ref().unwrap().port().unwrap(), port);
    assert_eq!(state.launches.len(), 3);
    assert!(state.launches.iter().all(Option::is_some));
    assert!(state
        .stages
        .iter()
        .all(|s| !s.attempted && s.client.is_none()));
    assert!(MetadataState::new(&owner, &config, &r).is_err());
    config.verify_for_execution(&owner, &state.budget).unwrap();
}
#[test]
fn exact_metadata_write_receipt_cannot_be_reconstructed_after_claim_or_replayed() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let state = MetadataState::new(&owner, &config, &r).unwrap();
    let binding = &state.pending.as_ref().unwrap().binding;
    let launch = launch_recipe::launch(
        ExperimentMetadataStage::Metadata,
        binding,
        &state.source,
        None,
    )
    .unwrap();
    let mut live = LiveStage::new(
        &launch,
        ExperimentMetadataStage::Metadata,
        &binding.configuration_root,
    )
    .unwrap();
    let input = live
        .exchange
        .as_mut()
        .unwrap()
        .next_input()
        .unwrap()
        .unwrap();
    live.input_claim_in_progress = true;
    assert!(live
        .exchange
        .as_mut()
        .unwrap()
        .next_input()
        .unwrap()
        .is_none());
    // Even an otherwise matching ACK cannot reconstruct a lost native queue result.
    assert!(live
        .observe(ClientPoll::InputWritten {
            sequence: 1,
            control_sequence: 3,
            byte_count: input.bytes().len()
        })
        .is_err());
    let mut live = LiveStage::new(
        &launch,
        ExperimentMetadataStage::Metadata,
        &binding.configuration_root,
    )
    .unwrap();
    let input = live
        .exchange
        .as_mut()
        .unwrap()
        .next_input()
        .unwrap()
        .unwrap();
    live.input = Some(InputClaim {
        control_sequence: 3,
        sequence: input.sequence(),
        bytes: input.bytes().len(),
    });
    live.observe(ClientPoll::InputWritten {
        sequence: 1,
        control_sequence: 3,
        byte_count: input.bytes().len(),
    })
    .unwrap();
    assert_eq!(live.input_frames, 1);
    assert!(live
        .observe(ClientPoll::InputWritten {
            sequence: 2,
            control_sequence: 3,
            byte_count: input.bytes().len()
        })
        .is_err());
    assert_eq!(live.input_frames, 1);
}
#[test]
fn changed_request_source_or_duplicate_identifiers_are_rejected_before_journal() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let original = request(&config);
    for case in 0..4 {
        let mut bad = original.clone();
        match case {
            0 => bad.expected_configuration_revision += 1,
            1 => bad.expected_binding_digest = "a".repeat(64),
            2 => bad.attempt_id = bad.command_id,
            _ => bad.command_id = Uuid::nil(),
        }
        assert!(MetadataState::new(&owner, &config, &bad).is_err());
        assert!(snapshot(&f).unwrap().is_none());
    }
}

#[test]
fn actual_metadata_claim_inventory_index_and_stopped_cold_history_never_restore_effects() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    state.request(&owner, &config, &r).unwrap();
    let first = state.record().unwrap().clone();
    let id = f.command.experiment_id;
    let original = f
        .service
        .store
        .read_native_experiment_metadata_original(id, 1)
        .unwrap()
        .unwrap();
    assert_eq!(original.projection, value(&first.record).unwrap());
    let primary = f
        .service
        .store
        .authenticated_command_projection(&journal::key(id), &first.command_id)
        .unwrap()
        .unwrap();
    let application = codeswitch_storage::InventoryOwnership {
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
                &journal::key(id),
                &first.command_id,
                &format!("qualification.experiment.metadata-index.v1.{id}"),
            )
            .unwrap();
        assert_eq!(index.ownership(), &application);
        assert_eq!(
            index.projection().value,
            value(&first.record.binding).unwrap()
        );
        assert_eq!(index.original().projection, primary.projection);
    }
    let native = native_counts(&owner.backend.platform);
    let before = native();
    owner.request_stop();
    state.advance(&owner, &config).unwrap();
    let stopped = state.record().unwrap().clone();
    assert_eq!(
        stopped.record.phase,
        ExperimentMetadataPhase::ReconciliationRequired
    );
    assert_eq!(stopped.record.staging_attempted, Some(false));
    assert!(
        !stopped.record.execution_available
            && !stopped.record.qualification_advanced
            && !stopped.record.resources_released
    );
    assert!(!stopped.record.binding.configuration_root.exists());
    assert!(state.stager.is_none() && state.listener.is_none() && state.stages.is_empty());
    assert_eq!(native(), before);
    let cold = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    assert_eq!(
        cold.read_native_experiment_metadata_original(id, 1)
            .unwrap(),
        Some(original)
    );
    assert_eq!(
        cold.read_native_experiment_metadata_original(id, 2)
            .unwrap()
            .unwrap()
            .projection,
        value(&stopped.record).unwrap()
    );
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
    assert!(resource.referenced_by_application && resource.referenced_by_projects.is_empty());
    assert!(!resource.physical_state_verified);
}

#[test]
fn actual_metadata_pending_owner_recovers_legacy_claim_before_stopped_physical_drift() {
    let f = Fixture::new();
    let (owner, config) = prepared(&f);
    let r = request(&config);
    let mut state = MetadataState::new(&owner, &config, &r).unwrap();
    FAULT.set(1);
    assert!(matches!(
        state.request(&owner, &config, &r),
        Err(Error::Persistence(_))
    ));
    let record = state.pending.as_ref().unwrap().clone();
    let id = f.command.experiment_id;
    let command = format!("experiment-metadata:{id}:1");
    let guards = [
        current(&f.service.store, &f.session).unwrap(),
        ProjectionGuard {
            key: configuration::configuration_key(id),
            expected_revision: 3,
        },
        ProjectionGuard {
            key: super::super::super::key(id),
            expected_revision: owner.record().unwrap().record.revision,
        },
    ];
    f.service
        .store
        .commit_with_updates(
            &journal::key(id),
            0,
            &command,
            &value(&record).unwrap(),
            &[NewEvent::new(
                format!("application:qualification-experiment-metadata:{id}"),
                "experimentMetadataObserved",
                value(&record).unwrap(),
            )],
            &[codeswitch_storage::ProjectionUpdate {
                key: format!("qualification.experiment.metadata-index.v1.{id}"),
                expected_revision: 0,
                value: value(&record.binding).unwrap(),
            }],
            &guards,
        )
        .unwrap();
    let original = f
        .service
        .store
        .load_command_evidence(&journal::key(id), &command)
        .unwrap()
        .unwrap();
    let project = Uuid::new_v4().to_string();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project)
        .unwrap();
    let native = native_counts(&owner.backend.platform);
    let before = native();
    fs::write(f.dir.path().join("helper"), b"changed after metadata claim").unwrap();
    owner.request_stop();
    assert_eq!(state.request(&owner, &config, &r).unwrap().record, record);
    assert!(state.pending.is_none());
    assert_eq!(
        f.service
            .store
            .read_native_experiment_metadata_original(id, 1)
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
            .authenticated_command_projection(&journal::key(id), &command),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    state.advance(&owner, &config).unwrap();
    assert_eq!(
        state.record().unwrap().record.phase,
        ExperimentMetadataPhase::ReconciliationRequired
    );
    assert!(!record.binding.configuration_root.exists());
    assert!(state.stager.is_none() && state.listener.is_none() && state.stages.is_empty());
    assert_eq!(native(), before);
}

#[test]
fn erased_metadata_inventory_or_public_locators_never_stage_or_replace_original() {
    for erase_public in [false, true] {
        let f = Fixture::new();
        let (owner, config) = prepared(&f);
        let r = request(&config);
        let mut state = MetadataState::new(&owner, &config, &r).unwrap();
        state.request(&owner, &config, &r).unwrap();
        let saved = state.record().unwrap().clone();
        let id = f.command.experiment_id;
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
        if erase_public {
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
                    [
                        journal::key(id),
                        format!("qualification.experiment.metadata-index.v1.{id}")
                    ]
                )
                .unwrap(),
                2
            );
        }
        let count = || {
            c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
                .unwrap()
        };
        let before = count();
        assert!(f
            .service
            .store
            .read_native_experiment_metadata_original(id, 1)
            .is_err());
        assert!(snapshot(&f).is_err());
        assert!(state.advance(&owner, &config).is_err());
        assert_eq!(state.record(), Some(&saved));
        let next = request(&config);
        assert!(MetadataState::new(&owner, &config, &next).is_err());
        assert!(
            !state.staging_attempted
                && state.stager.is_none()
                && state.listener.is_none()
                && state.stages.is_empty()
        );
        assert!(!saved.record.binding.configuration_root.exists());
        assert_eq!(count(), before);
        assert_eq!(native(), before_native);
    }
}
