use super::super::super::tests::Fixture;
use super::super::tests::{native_counts, prepared_for_configuration, FakePlatform};
use super::*;
use std::{cell::Cell, fs};
type Owner<'a> = ExperimentWorkspaceOwner<'a, NativeBackend<FakePlatform>>;
thread_local! {static ROLLBACK:Cell<u64>=const{Cell::new(0)};}
pub(super) fn projection_read(
    store: &Store,
    id: Uuid,
    projection: Option<codeswitch_storage::Projection>,
) -> Result<Option<codeswitch_storage::Projection>> {
    let revision = ROLLBACK.get();
    if revision == 0 {
        return Ok(projection);
    }
    if revision == u64::MAX {
        return Ok(None);
    }
    let evidence = store
        .load_command_evidence(&configuration_key(id), &configuration_command(id, revision))
        .map_err(storage)?
        .ok_or_else(invalid_configuration)?;
    Ok(Some(codeswitch_storage::Projection {
        revision,
        value: evidence.projection,
    }))
}
fn started(owner: &mut Owner<'_>) -> ConfigurationState {
    let mut state = ConfigurationState::new(owner).unwrap();
    assert_eq!(
        state.advance(owner).unwrap().record.phase,
        ExperimentConfigurationPhase::Intent
    );
    assert_eq!(
        state.advance(owner).unwrap().record.phase,
        ExperimentConfigurationPhase::StagingStarted
    );
    state
}
fn snapshot(f: &Fixture) -> Result<Option<ExperimentConfigurationHistory>> {
    ExperimentWorkspaceService::new(&f.service.store)
        .configuration_snapshot(&f.session, f.command.experiment_id)
}
#[test]
fn staging_has_separate_receipts_and_never_changes_original_workspace_bytes_or_native_calls() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let native = native_counts(&owner.backend.platform);
    let original = serde_json::to_vec(owner.record().unwrap()).unwrap();
    let mut state = ConfigurationState::new(&owner).unwrap();
    let root = state.rendered.binding.paths.configuration_root.clone();
    assert!(!root.exists());
    assert_eq!(state.advance(&mut owner).unwrap().record.revision, 1);
    assert!(!root.exists());
    assert_eq!(state.advance(&mut owner).unwrap().record.revision, 2);
    assert!(!root.exists());
    let observed = state.advance(&mut owner).unwrap().clone();
    assert_eq!(
        observed.record.phase,
        ExperimentConfigurationPhase::StagedEvidence
    );
    assert_eq!(observed.record.revision, 3);
    assert!(!observed.record.execution_available);
    assert_eq!(native(), (1, 1, 1, 0));
    assert_eq!(
        serde_json::to_vec(owner.record().unwrap()).unwrap(),
        original
    );
    assert_eq!(snapshot(&f).unwrap(), Some(observed.clone()));
    assert_eq!(state.advance(&mut owner).unwrap(), &observed);
    owner
        .backend
        .fixture
        .as_ref()
        .unwrap()
        .verify_pristine()
        .unwrap();
    state.stager.as_ref().unwrap().verify(&owner.stop).unwrap();
    assert!(root.join("provider-home/config.toml").is_file());
    assert_eq!(
        fs::read(root.join("provider-home/config.toml")).unwrap(),
        state.rendered.toml
    );
    assert!(state.rendered.binding.environment["TMPDIR"].ends_with("configuration/runtime-tmp"));
}
#[test]
fn wrong_recipe_preparation_or_changed_candidate_never_creates_configuration_intent() {
    let f = Fixture::new();
    let owner = prepared_for_configuration(&f, false);
    assert!(ConfigurationState::new(&owner).is_err());
    assert!(snapshot(&f).unwrap().is_none());
    let f = Fixture::new();
    let owner = prepared_for_configuration(&f, true);
    fs::write(f.dir.path().join("helper"), b"changed fixture").unwrap();
    assert!(ConfigurationState::new(&owner).is_err());
    assert!(snapshot(&f).unwrap().is_none());
}
#[test]
fn stopped_intent_and_lost_started_ack_never_perform_the_effect() {
    for lost_started in [false, true] {
        let f = Fixture::new();
        let mut owner = prepared_for_configuration(&f, true);
        let mut state = ConfigurationState::new(&owner).unwrap();
        let root = state.rendered.binding.paths.configuration_root.clone();
        state.advance(&mut owner).unwrap();
        if lost_started {
            FAULT.set(2);
            assert!(matches!(
                state.advance(&mut owner),
                Err(Error::Persistence(_))
            ));
            assert!(state.pending.is_some());
        }
        owner.request_stop();
        if lost_started {
            assert_eq!(
                state.advance(&mut owner).unwrap().record.phase,
                ExperimentConfigurationPhase::StagingStarted
            );
        }
        let end = state.advance(&mut owner).unwrap();
        assert_eq!(
            end.record.phase,
            if lost_started {
                ExperimentConfigurationPhase::ReconciliationRequired
            } else {
                ExperimentConfigurationPhase::StoppedBeforeStaging
            }
        );
        assert!(end.record.stop_requested);
        assert!(!root.exists());
        assert!(state.stager.is_none());
        assert!(!state.called);
    }
}
#[test]
fn lost_observed_ack_retains_exact_pending_record_then_stop_appends_revision_four() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let native = native_counts(&owner.backend.platform);
    let mut state = started(&mut owner);
    FAULT.set(2);
    assert!(matches!(
        state.advance(&mut owner),
        Err(Error::Persistence(_))
    ));
    let pending = state.pending.clone().unwrap();
    let saved = snapshot(&f).unwrap().unwrap();
    assert_eq!(pending, saved.record);
    assert!(state.called);
    assert_eq!(native(), (1, 1, 1, 0));
    let inode = state.stager.as_ref().unwrap().observation().unwrap().nodes[0].identity;
    owner.request_stop();
    assert_eq!(state.advance(&mut owner).unwrap(), &saved);
    assert!(state.pending.is_none());
    let stopped = state.advance(&mut owner).unwrap().clone();
    assert_eq!(
        stopped.record.phase,
        ExperimentConfigurationPhase::ReconciliationRequired
    );
    assert_eq!(stopped.record.revision, 4);
    assert_eq!(stopped.record.observation, saved.record.observation);
    assert_eq!(state.advance(&mut owner).unwrap(), &stopped);
    assert_eq!(
        state.stager.as_ref().unwrap().observation().unwrap().nodes[0].identity,
        inode
    );
    assert_eq!(native(), (1, 1, 1, 0));
}
#[test]
fn precommit_failure_after_files_exist_retries_only_identical_pending_receipt() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    FAULT.set(1);
    assert!(matches!(
        state.advance(&mut owner),
        Err(Error::Persistence(_))
    ));
    assert_eq!(
        snapshot(&f).unwrap().unwrap().record.phase,
        ExperimentConfigurationPhase::StagingStarted
    );
    let original = state.stager.as_ref().unwrap().observation().cloned();
    let pending = state.pending.clone();
    assert_eq!(state.advance(&mut owner).unwrap().record, pending.unwrap());
    assert_eq!(
        state.stager.as_ref().unwrap().observation(),
        original.as_ref()
    );
}
#[test]
fn existing_configuration_child_or_corrupted_fixture_retains_resources_and_requires_reconciliation()
{
    for corrupt_fixture in [false, true] {
        let f = Fixture::new();
        let mut owner = prepared_for_configuration(&f, true);
        let native = native_counts(&owner.backend.platform);
        let mut state = started(&mut owner);
        let root = state.rendered.binding.paths.configuration_root.clone();
        if corrupt_fixture {
            fs::write(
                owner
                    .backend
                    .fixture
                    .as_ref()
                    .unwrap()
                    .root()
                    .join("repository/allowed.txt"),
                b"unexpected change",
            )
            .unwrap();
        } else {
            fs::create_dir(&root).unwrap();
        }
        let end = state.advance(&mut owner).unwrap().clone();
        assert_eq!(
            end.record.phase,
            ExperimentConfigurationPhase::ReconciliationRequired
        );
        assert!(owner.stop.is_cancelled());
        assert!(end.record.stop_requested);
        assert!(end.record.observation.is_none());
        assert_eq!(native(), (1, 1, 1, 0));
        assert_eq!(state.advance(&mut owner).unwrap(), &end);
    }
}
#[test]
fn core_replacement_fences_pending_publication_without_reconstructing_or_repeating_effects() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    FAULT.set(2);
    assert!(state.advance(&mut owner).is_err());
    let saved = snapshot(&f).unwrap().unwrap();
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(state.advance(&mut owner).is_err());
    assert!(owner.stop.is_cancelled());
    assert!(state.pending.is_some());
    assert!(ConfigurationState::new(&owner).is_err());
    assert_eq!(
        ExperimentWorkspaceService::new(&f.service.store)
            .configuration_snapshot(&next, f.command.experiment_id)
            .unwrap(),
        Some(saved)
    );
}
#[test]
fn restart_reads_original_history_and_never_returns_an_owner_or_fresh_reservation() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    let saved = state.advance(&mut owner).unwrap().clone();
    let root = state.rendered.binding.paths.configuration_root.clone();
    let native = native_counts(&owner.backend.platform);
    drop(state);
    drop(owner);
    assert!(native().3 > 0);
    let store = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    let service = crate::service::CoordinatorService::new(store);
    let next = service.begin_execution_lifecycle().unwrap();
    assert_eq!(
        ExperimentWorkspaceService::new(&service.store)
            .configuration_snapshot(&next, f.command.experiment_id)
            .unwrap(),
        Some(saved)
    );
    assert!(root.join("provider-home/config.toml").is_file());
}
#[test]
fn later_original_workspace_stop_preserves_configuration_history_but_blocks_new_effects() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    owner.request_stop();
    owner.advance().unwrap();
    assert_eq!(
        owner.record().unwrap().record.phase,
        ExperimentWorkspacePhase::ReconciliationRequired
    );
    let end = state.advance(&mut owner).unwrap().clone();
    assert_eq!(
        end.record.phase,
        ExperimentConfigurationPhase::ReconciliationRequired
    );
    assert!(!state.called);
    assert_eq!(snapshot(&f).unwrap(), Some(end));
}
#[test]
fn orphan_event_without_a_head_and_later_event_beyond_an_authentic_head_are_rejected() {
    for head in [false, true] {
        let f = Fixture::new();
        let mut owner = prepared_for_configuration(&f, true);
        let mut state = ConfigurationState::new(&owner).unwrap();
        if head {
            state.advance(&mut owner).unwrap();
        }
        f.service
            .store
            .commit(
                "orphan-event-projection",
                0,
                "orphan-event-command",
                &serde_json::json!({}),
                &[NewEvent::new(
                    configuration_event_domain(f.command.experiment_id),
                    "orphan",
                    serde_json::json!({}),
                )],
            )
            .unwrap();
        assert!(snapshot(&f).is_err());
        assert!(state.advance(&mut owner).is_err());
        assert!(!state.called);
        assert!(!state.rendered.binding.paths.configuration_root.exists());
    }
}
#[test]
fn unknown_revision_receipt_and_intact_rolled_back_projection_cannot_hide_later_evidence() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    ROLLBACK.set(1);
    assert!(snapshot(&f).is_err());
    assert!(state.advance(&mut owner).is_err());
    ROLLBACK.set(0);
    assert_eq!(snapshot(&f).unwrap().unwrap().record.revision, 2);
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = ConfigurationState::new(&owner).unwrap();
    state.advance(&mut owner).unwrap();
    f.service
        .store
        .commit(
            "orphan-receipt-projection",
            0,
            &configuration_command(f.command.experiment_id, 99),
            &serde_json::json!({}),
            &[],
        )
        .unwrap();
    assert!(snapshot(&f).is_err());
    assert!(state.advance(&mut owner).is_err());
    assert!(!state.called);
}
#[test]
fn missing_projection_with_receipts_and_changed_binding_projection_fail_closed() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    ROLLBACK.set(u64::MAX);
    assert!(snapshot(&f).is_err());
    ROLLBACK.set(0);
    let mut tampered = serde_json::to_value(state.record().unwrap().record.clone()).unwrap();
    tampered["binding"]["environment"]["HOME"] = serde_json::json!("/foreign");
    f.service
        .store
        .commit(
            &configuration_key(f.command.experiment_id),
            2,
            "configuration-tamper",
            &tampered,
            &[],
        )
        .unwrap();
    assert!(snapshot(&f).is_err());
    assert!(state.advance(&mut owner).is_err());
    assert!(!state.called);
}

thread_local! {static EXPIRED_BUDGET:Cell<bool>=const{Cell::new(false)};static PANIC_AFTER_FILES:Cell<bool>=const{Cell::new(false)};}
pub(super) fn budget_override() -> Option<Duration> {
    EXPIRED_BUDGET.get().then_some(Duration::ZERO)
}
pub(super) fn after_files() {
    assert!(
        !PANIC_AFTER_FILES.replace(false),
        "Synthetic staging panic after held files"
    );
}
#[test]
fn configuration_has_its_own_deadline_but_uses_the_same_sticky_stop_token() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    owner.backend.budget.as_mut().unwrap().deadline = Instant::now() - Duration::from_secs(1);
    assert!(!owner.stop.is_cancelled());
    let mut state = started(&mut owner);
    assert_eq!(
        state.advance(&mut owner).unwrap().record.phase,
        ExperimentConfigurationPhase::StagedEvidence
    );
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let original_stop = owner.stop_token();
    let mut state = started(&mut owner);
    EXPIRED_BUDGET.set(true);
    let record = state.advance(&mut owner).unwrap().clone();
    EXPIRED_BUDGET.set(false);
    assert_eq!(
        record.record.phase,
        ExperimentConfigurationPhase::ReconciliationRequired
    );
    assert!(original_stop.is_cancelled());
    assert!(!state.rendered.binding.paths.configuration_root.exists());
    assert!(state.advance(&mut owner).unwrap().record.stop_requested);
}
#[test]
fn caught_panic_after_files_preserves_observation_and_descriptors_for_reconciliation() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = started(&mut owner);
    PANIC_AFTER_FILES.set(true);
    let record = state.advance(&mut owner).unwrap().clone();
    assert_eq!(
        record.record.phase,
        ExperimentConfigurationPhase::ReconciliationRequired
    );
    assert!(record.record.observation.is_some());
    assert!(state.stager.is_some());
    assert!(owner.stop.is_cancelled());
    assert!(state
        .rendered
        .binding
        .paths
        .configuration_root
        .join("provider-home/config.toml")
        .is_file());
    assert_eq!(state.advance(&mut owner).unwrap(), &record);
}

#[test]
fn actual_configuration_inventory_and_historical_guards_survive_workspace_stop() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let mut state = ConfigurationState::new(&owner).unwrap();
    for revision in 1..=3 {
        let saved = state.advance(&mut owner).unwrap().clone();
        assert_eq!(saved.record.revision, revision);
        let original = f
            .service
            .store
            .read_native_experiment_configuration_original(f.command.experiment_id, revision)
            .unwrap()
            .unwrap();
        assert_eq!(original.projection, value(&saved.record).unwrap());
        let proof = f
            .service
            .store
            .authenticated_command_projection(
                &configuration_key(f.command.experiment_id),
                &saved.command_id,
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            proof.ownership,
            InventoryOwnership {
                application: true,
                projects: vec![]
            }
        );
        assert_eq!(
            f.service
                .store
                .event_ownership(saved.event_sequence)
                .unwrap(),
            Some(proof.ownership)
        );
    }
    let first = f
        .service
        .store
        .read_native_experiment_configuration_original(f.command.experiment_id, 1)
        .unwrap()
        .unwrap();
    owner.request_stop();
    owner.advance().unwrap();
    assert!(owner.record().unwrap().record.revision > state.prepared.record.revision);
    let stopped = state.advance(&mut owner).unwrap().clone();
    assert_eq!(stopped.record.revision, 4);
    assert!(stopped.record.stop_requested);
    assert!(!stopped.record.execution_available);
    assert_eq!(
        f.service
            .store
            .read_native_experiment_configuration_original(f.command.experiment_id, 1)
            .unwrap()
            .unwrap(),
        first
    );
    let reopened = Store::open(f.dir.path().join("state.db"), &[197; 32]).unwrap();
    assert_eq!(
        reopened
            .read_native_experiment_configuration_original(f.command.experiment_id, 1)
            .unwrap()
            .unwrap(),
        first
    );
    assert_eq!(
        reopened
            .read_native_experiment_configuration_original(f.command.experiment_id, 4)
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
        .find(|r| r.resource.identity == super::super::super::key(f.command.experiment_id))
        .unwrap();
    assert_eq!(
        resource.resource.kind,
        InventoryResourceKind::ManagedResource
    );
    assert_eq!(resource.resource.bytes, None);
    assert!(resource.referenced_by_application);
    assert!(resource.referenced_by_projects.is_empty());
    assert!(!resource.physical_state_verified);
}

#[test]
fn actual_configuration_owner_recovers_legacy_original_before_staging_or_new_inventory() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let mut state = ConfigurationState::new(&owner).unwrap();
    let record = state.pending.as_ref().unwrap().clone();
    let root = state.rendered.binding.paths.configuration_root.clone();
    let original = configuration_command(f.command.experiment_id, 1);
    let execution = current(&f.service.store, &f.session).unwrap();
    let workspace = ProjectionGuard {
        key: super::super::super::key(f.command.experiment_id),
        expected_revision: owner.record().unwrap().record.revision,
    };
    f.service
        .store
        .commit_guarded(
            &configuration_key(f.command.experiment_id),
            0,
            &original,
            &value(&record).unwrap(),
            &[configuration_event(&record).unwrap()],
            &[execution, workspace],
        )
        .unwrap();
    let saved = f
        .service
        .store
        .load_command_evidence(&configuration_key(f.command.experiment_id), &original)
        .unwrap()
        .unwrap();
    let project = Uuid::new_v4().to_string();
    let inventory = f
        .service
        .store
        .project_deletion_inventory(&project)
        .unwrap();
    assert_eq!(state.advance(&mut owner).unwrap().record, record);
    assert!(!state.called);
    assert!(state.stager.is_none());
    assert!(!root.exists());
    assert_eq!(native(), before_native);
    assert_eq!(
        f.service
            .store
            .read_native_experiment_configuration_original(f.command.experiment_id, 1)
            .unwrap()
            .unwrap(),
        saved
    );
    assert_eq!(
        f.service
            .store
            .project_deletion_inventory(&project)
            .unwrap(),
        inventory
    );
    assert!(matches!(
        f.service.store.authenticated_command_projection(
            &configuration_key(f.command.experiment_id),
            &original
        ),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    assert_eq!(
        state.advance(&mut owner).unwrap().record.phase,
        ExperimentConfigurationPhase::StagingStarted
    );
    assert!(!root.exists());
    assert_eq!(native(), before_native);
}

#[test]
fn erased_configuration_inventory_blocks_actual_staging_without_resource_reconstruction() {
    let f = Fixture::new();
    let mut owner = prepared_for_configuration(&f, true);
    let native = native_counts(&owner.backend.platform);
    let before_native = native();
    let mut state = ConfigurationState::new(&owner).unwrap();
    let saved = state.advance(&mut owner).unwrap().clone();
    let root = state.rendered.binding.paths.configuration_root.clone();
    let original = &saved.command_id;
    let c = rusqlite::Connection::open(f.dir.path().join("state.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "c5".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    c.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[original]).unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [original],
    )
    .unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM data_inventory_commits WHERE command_id=?1",
            [original]
        )
        .unwrap(),
        1
    );
    let count = || {
        c.query_row("SELECT count(*) FROM commands", [], |r| r.get::<_, u64>(0))
            .unwrap()
    };
    let before = count();
    assert!(state.advance(&mut owner).is_err());
    assert_eq!(state.committed.as_ref(), Some(&saved));
    assert!(!state.called);
    assert!(state.stager.is_none());
    assert!(!root.exists());
    assert_eq!(native(), before_native);
    assert_eq!(count(), before);
    assert!(snapshot(&f).is_err());
    assert_eq!(count(), before);
}
