//! Actual immutable artifact/catalog receipts with synthetic encrypted-volume
//! backends. No APFS, Keychain, provider, shell or native helper is invoked.
use super::artifact_check_requests::{
    change, publish, request, stop, InspectedArtifactCheckRequest,
};
use super::*;
use crate::managed_workspace::validation::hooks as validation_hooks;
use crate::managed_workspace::{
    validation::*, ManagedVolume, ManagedWorkspaceService, MountCommand, MountOperation,
};
use crate::project_checks::{artifact_requests::ArtifactCheckRequest, ProjectCheckOperation};
use crate::workspace_storage::{
    WorkspaceStorageCommand, WorkspaceStorageOperation, WorkspaceStorageService,
};
use std::{os::unix::fs::MetadataExt, time::Duration};

fn input(f: &Fixture) -> ArtifactCheckRequest {
    let artifact = publish(f);
    let input = request(f, &artifact);
    f.service
        .artifact_check_requests()
        .request_inspected(&f.session, &input)
        .unwrap();
    input
}
fn command(input: &ArtifactCheckRequest) -> BeginValidationWorkspace {
    BeginValidationWorkspace {
        command_id: Uuid::new_v4(),
        check_request_id: input.command_id,
        expected_request_revision: 1,
    }
}
fn destination(f: &Fixture) -> (ManagedVolume<'_, Mount>, Fake) {
    let root = f
        ._temp
        .path()
        .join(format!("validation-volumes-{}", Uuid::new_v4()));
    let id = Uuid::new_v4();
    let fake = f.fake(id);
    let options = VolumeOperationOptions::default();
    let storage =
        WorkspaceStorageService::with_backends(&f.service.store, &root, fake.clone(), fake.clone())
            .unwrap();
    let enrollment = storage
        .execute(
            &f.session,
            &WorkspaceStorageCommand {
                command_id: format!("validation-volume-{id}"),
                expected_revision: 0,
                actor: Actor::User,
                operation: WorkspaceStorageOperation::Provision {
                    volume_id: id,
                    size_mib: 512,
                },
            },
            &options,
        )
        .unwrap();
    let mounted =
        ManagedWorkspaceService::with_backends(&f.service.store, &root, fake.clone(), fake.clone())
            .unwrap()
            .mount(
                &f.session,
                &MountCommand {
                    command_id: format!("validation-mount-{id}"),
                    expected_revision: 0,
                    actor: Actor::User,
                    volume_id: id,
                    enrollment_revision: enrollment.revision,
                    operation: MountOperation::Unlock,
                },
                &options,
            )
            .unwrap();
    (mounted.volume.unwrap(), fake)
}
fn owner<'s, 'v>(
    f: &'s Fixture,
    c: &BeginValidationWorkspace,
    volume: &'v ManagedVolume<'s, Mount>,
    options: VolumeOperationOptions,
) -> ValidationWorkspaceOwner<'s, 'v, Mount> {
    f.service
        .begin_artifact_validation_workspace(&f.session, c, volume, &f.blobs, options, Arc::new(()))
        .unwrap()
}
fn finish_validation(
    owner: &mut ValidationWorkspaceOwner<'_, '_, Mount>,
) -> ValidationWorkspaceRecord {
    for _ in 0..6 {
        let progress = owner.advance().unwrap();
        if progress
            .record
            .as_ref()
            .is_some_and(|r| r.phase == ValidationPreparationPhase::Prepared)
        {
            return owner.prepared().unwrap().record().clone();
        }
    }
    panic!("bounded validation preparation did not finish");
}
fn history(f: &Fixture, r: &ArtifactCheckRequest) -> ValidationWorkspaceHistory {
    f.service
        .artifact_validation_workspace_history(&f.session, r.command_id)
        .unwrap()
        .unwrap()
}
fn child(record: &ValidationWorkspaceRecord) -> PathBuf {
    record
        .destination_volume
        .mount_path
        .as_ref()
        .unwrap()
        .join(format!("validation-{}", record.workspace_id))
}
fn journal_key(record: &ValidationWorkspaceRecord) -> String {
    format!("validation.workspace.v1.{}", record.workspace_id)
}
struct ProjectionOverride;
impl ProjectionOverride {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        validation_hooks::PROJECTION.replace(Some((key, value)));
        Self
    }
}
impl Drop for ProjectionOverride {
    fn drop(&mut self) {
        validation_hooks::PROJECTION.replace(None);
    }
}

#[test]
fn materializes_exact_published_bytes_on_distinct_original_volume_without_allocation_or_execution()
{
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, fake) = destination(&f);
    let before = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let lifecycle_before = WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap();
    let capture_before = CaptureArchiveService::new(&f.service.store)
        .selection(r.selection.expected_project_id)
        .unwrap();
    let counts = {
        let s = fake.state.lock().unwrap();
        (s.creates, s.unlocks)
    };
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    assert!(original.progress().record.is_none());
    let prepared = finish_validation(&mut original);
    assert_ne!(
        prepared.source_volume_id,
        prepared.destination_volume.volume_id
    );
    assert_eq!(
        fs::read(child(&prepared).join("app.txt")).unwrap(),
        b"exact output under test\n"
    );
    let repo = git2::Repository::open(child(&prepared)).unwrap();
    assert!(repo.statuses(None).unwrap().is_empty());
    assert_eq!(
        prepared.observation.as_ref().unwrap().snapshot_id,
        r.artifact.snapshot_id
    );
    assert_eq!(
        prepared.observation.as_ref().unwrap().capture_digest,
        r.artifact.capture_digest
    );
    assert!(!prepared.execution_available);
    assert_eq!(
        serde_json::to_value(before).unwrap(),
        serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap()
    );
    let after = WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap();
    assert!(after.active.is_empty());
    assert_eq!(
        serde_json::to_value(lifecycle_before.allocations).unwrap(),
        serde_json::to_value(after.allocations).unwrap()
    );
    assert_eq!(
        serde_json::to_value(capture_before).unwrap(),
        serde_json::to_value(
            CaptureArchiveService::new(&f.service.store)
                .selection(r.selection.expected_project_id)
                .unwrap()
        )
        .unwrap()
    );
    let s = fake.state.lock().unwrap();
    assert_eq!((s.creates, s.unlocks), counts);
    assert_eq!(history(&f, &r).record.revision, 5);
}

#[test]
fn reserves_before_archive_read_and_never_requires_the_live_publication_source() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    fs::rename(&f.root, f._temp.path().join("source-volume-unavailable")).unwrap();
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = original.advance().unwrap().record.unwrap();
    assert_eq!(reserved.phase, ValidationPreparationPhase::Intent);
    assert!(!child(&reserved).exists());
    assert_eq!(history(&f, &r).record.revision, 1);
    finish_validation(&mut original);
}

#[test]
fn unavailable_blob_preserves_reservation_and_cannot_redecode_after_failure() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let blobs = f._temp.path().join("blobs");
    let hidden = f._temp.path().join("hidden-blobs");
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = original.advance().unwrap().record.unwrap();
    fs::rename(&blobs, &hidden).unwrap();
    assert!(original.advance().is_err());
    fs::rename(hidden, blobs).unwrap();
    assert!(original.advance().is_err());
    assert!(original.progress().reconciliation_required);
    assert!(!child(&reserved).exists());
    assert_eq!(history(&f, &r).record.revision, 1);
}

#[test]
fn exact_history_duplicate_and_competing_command_never_recreate_an_owner() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut first = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = first.advance().unwrap().record.unwrap();
    let mut duplicate = owner(&f, &c, &volume, VolumeOperationOptions::default());
    assert!(duplicate.advance().unwrap().historical_only);
    assert!(duplicate.prepared().is_err());
    let mut competing = owner(&f, &command(&r), &volume, VolumeOperationOptions::default());
    assert!(competing.advance().is_err());
    assert!(!child(&reserved).exists());
    let prepared = finish_validation(&mut first);
    assert!(duplicate.advance().unwrap().historical_only);
    assert!(duplicate.prepared().is_err());
    assert_eq!(
        fs::read(child(&prepared).join("app.txt")).unwrap(),
        b"exact output under test\n"
    );
}

#[test]
fn pre_effect_ack_losses_continue_exact_retained_transitions_without_duplicate_stage_or_decode() {
    for revision in 1..=3 {
        let f = Fixture::new();
        let r = input(&f);
        let c = command(&r);
        let (volume, _) = destination(&f);
        let options = VolumeOperationOptions::default();
        let stop = options.cancellation.clone();
        let mut original = owner(&f, &c, &volume, options);
        validation_hooks::LOST_ACK.set(revision);
        for _ in 0..revision {
            if original.advance().is_err() {
                break;
            }
        }
        assert!(original.progress().persistence_pending);
        assert!(!stop.is_cancelled());
        assert_eq!(history(&f, &r).record.revision, revision);
        if revision >= 2 {
            fs::rename(
                f._temp.path().join("blobs"),
                f._temp.path().join("blobs-unavailable-after-decode"),
            )
            .unwrap();
        }
        let prepared = finish_validation(&mut original);
        assert_eq!(prepared.revision, 5);
        assert_eq!(
            f.service
                .store
                .replay(
                    &format!("validation-workspace:{}", prepared.workspace_id),
                    0,
                    10
                )
                .unwrap()
                .len(),
            5
        );
    }
}

#[test]
fn prepared_evidence_ack_loss_retains_tree_and_global_started_fence_without_replay() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    original.advance().unwrap();
    original.advance().unwrap();
    validation_hooks::LOST_ACK.set(4);
    assert!(original.advance().is_err());
    let saved = history(&f, &r).record;
    assert_eq!(saved.phase, ValidationPreparationPhase::PreparedEvidence);
    let inode = fs::metadata(child(&saved)).unwrap().ino();
    assert!(original.progress().retention.unwrap().root_held);
    assert!(original.advance().is_err());
    assert!(!original.progress().persistence_pending);
    assert!(original.prepared().is_err());
    assert_eq!(fs::metadata(child(&saved)).unwrap().ino(), inode);
    let lifecycle = WorkspaceLifecycleService::new(&f.service.store);
    assert_eq!(
        lifecycle
            .operation(saved.lifecycle_operation_id)
            .unwrap()
            .unwrap()
            .phase,
        crate::workspace_lifecycle::LifecyclePhase::Started
    );
    assert!(
        lifecycle.snapshot().unwrap().active[&saved.lifecycle_operation_id]
            .scope
            .is_none()
    );
    drop(original);
    assert!(child(&saved).exists());
    assert!(lifecycle
        .snapshot()
        .unwrap()
        .active
        .contains_key(&saved.lifecycle_operation_id));
}

#[test]
fn final_ack_recovers_original_completed_owner_but_a_fresh_owner_is_history_only() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    original.advance().unwrap();
    original.advance().unwrap();
    validation_hooks::LOST_ACK.set(5);
    assert!(original.advance().is_err());
    assert!(original.progress().persistence_pending);
    let saved = history(&f, &r).record;
    let inode = fs::metadata(child(&saved)).unwrap().ino();
    assert_eq!(saved.phase, ValidationPreparationPhase::Prepared);
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .is_empty());
    original.advance().unwrap();
    original.prepared().unwrap();
    assert_eq!(fs::metadata(child(&saved)).unwrap().ino(), inode);
    let mut historical = owner(&f, &c, &volume, VolumeOperationOptions::default());
    assert!(historical.advance().unwrap().historical_only);
    assert!(historical.prepared().is_err());
}

#[test]
fn stop_after_final_commit_can_recover_receipt_but_never_prepared_authority() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut original = owner(&f, &c, &volume, options);
    original.advance().unwrap();
    original.advance().unwrap();
    validation_hooks::LOST_ACK.set(5);
    assert!(original.advance().is_err());
    stop.cancel();
    assert!(original.advance().is_err());
    assert!(!original.progress().persistence_pending);
    assert!(original.prepared().is_err());
    assert_eq!(
        history(&f, &r).record.phase,
        ValidationPreparationPhase::Prepared
    );
}

#[test]
fn stop_during_materialization_keeps_output_and_unknown_scope_fence_without_sealed_output() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut original = owner(&f, &c, &volume, options);
    original.advance().unwrap();
    original.advance().unwrap();
    validation_hooks::AFTER_MATERIALIZE.replace(Some(Box::new(move || stop.cancel())));
    assert!(original.advance().is_err());
    assert!(original.prepared().is_err());
    let saved = history(&f, &r).record;
    assert_eq!(saved.phase, ValidationPreparationPhase::PreparationEntering);
    assert!(saved.observation.is_none());
    assert!(child(&saved).exists());
    assert!(original.progress().retention.unwrap().root_held);
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .contains_key(&saved.lifecycle_operation_id));
}

#[test]
fn plan_stop_or_check_revocation_before_effects_cannot_create_repository_but_history_stays_readable(
) {
    for revoke in [false, true] {
        let f = Fixture::new();
        let r = input(&f);
        let c = command(&r);
        let (volume, _) = destination(&f);
        let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
        let saved = original.advance().unwrap().record.unwrap();
        original.advance().unwrap();
        if revoke {
            change(
                &f,
                ProjectCheckOperation::Revoke {
                    check_id: r.check.check_id,
                    definition_revision: r.check.definition_revision,
                    definition_hash: r.check.definition_hash.clone(),
                },
            );
        } else {
            stop(&f, &r);
        }
        assert!(original.advance().is_err());
        assert!(!child(&saved).exists());
        assert_eq!(
            history(&f, &r).record.phase,
            ValidationPreparationPhase::SourceAuthenticated
        );
    }
}

#[test]
fn restart_preserves_history_without_resuming_held_or_completed_preparation() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let saved = finish_validation(&mut original);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(original.prepared().is_err());
    let historical = f
        .service
        .artifact_validation_workspace_history(&next, r.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(historical.record.revision, saved.revision);
    assert!(historical.history_only);
    let mut reopened = f
        .service
        .begin_artifact_validation_workspace(
            &next,
            &c,
            &volume,
            &f.blobs,
            VolumeOperationOptions::default(),
            Arc::new(()),
        )
        .unwrap();
    assert!(reopened.advance().unwrap().historical_only);
    assert!(reopened.prepared().is_err());
}

#[test]
fn destination_collision_retains_unknown_scope_fence_and_never_cleans_existing_tree() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let saved = original.advance().unwrap().record.unwrap();
    original.advance().unwrap();
    fs::create_dir(child(&saved)).unwrap();
    fs::write(child(&saved).join("preserve"), b"existing").unwrap();
    assert!(original.advance().is_err());
    drop(original);
    assert_eq!(
        fs::read(child(&saved).join("preserve")).unwrap(),
        b"existing"
    );
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .contains_key(&saved.lifecycle_operation_id));
}

#[test]
fn rollback_or_missing_request_binding_never_hides_the_original_reservation() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = original.advance().unwrap().record.unwrap();
    let initial = f
        .service
        .store
        .load_projection(&journal_key(&reserved))
        .unwrap()
        .unwrap();
    original.advance().unwrap();
    for replacement in [None, Some(initial)] {
        let _replace = ProjectionOverride::set(journal_key(&reserved), replacement);
        assert!(f
            .service
            .artifact_validation_workspace_history(&f.session, r.command_id)
            .is_err());
    }
    let _replace = ProjectionOverride::set(
        format!("validation.workspace.request.v1.{}", r.command_id),
        None,
    );
    assert!(f
        .service
        .artifact_validation_workspace_history(&f.session, r.command_id)
        .is_err());
    let mut retry = owner(&f, &c, &volume, VolumeOperationOptions::default());
    assert!(retry.advance().is_err());
}

#[test]
fn missing_or_corrupt_original_check_request_is_rejected_by_saved_validation_history() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    original.advance().unwrap();
    let key = format!("artifact.check.request.v1.{}", r.command_id);
    let mut changed = f.service.store.load_projection(&key).unwrap().unwrap();
    changed.value["record"]["definition"]["definition"]["args"] = serde_json::json!(["different"]);
    for p in [None, Some(changed)] {
        crate::project_checks::artifact_requests::hooks::PROJECTION.replace(Some((key.clone(), p)));
        assert!(f
            .service
            .artifact_validation_workspace_history(&f.session, r.command_id)
            .is_err());
        crate::project_checks::artifact_requests::hooks::PROJECTION.replace(None);
    }
}

#[test]
fn original_app_keepalive_and_mount_survive_owner_errors_until_their_own_lifetimes_end() {
    struct Marker(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Marker {
        fn drop(&mut self) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, fake) = destination(&f);
    let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let marker = Arc::new(Marker(drops.clone()));
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut original = f
        .service
        .begin_artifact_validation_workspace(
            &f.session,
            &c,
            &volume,
            &f.blobs,
            options,
            marker.clone(),
        )
        .unwrap();
    drop(marker);
    original.advance().unwrap();
    stop.cancel();
    assert!(original.advance().is_err());
    assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert_eq!(fake.state.lock().unwrap().held, 1);
    drop(original);
    assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(fake.state.lock().unwrap().held, 1);
    drop(volume);
    assert_eq!(fake.state.lock().unwrap().held, 0);
}

#[test]
fn unrelated_unreleased_writer_blocks_unknown_scope_before_any_repository_effect() {
    use crate::execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings};
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let saved = original.advance().unwrap().record.unwrap();
    original.advance().unwrap();
    let root = f._temp.path().join("unrelated-writer");
    fs::create_dir(&root).unwrap();
    let authority = ExecutionAuthority::new(&f.service.store);
    authority
        .execute(
            &f.session,
            &ExecutionCommand {
                command_id: "independent-writer".into(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation: ExecutionOperation::ReserveWriter {
                    run_id: Uuid::new_v4(),
                    root,
                    bindings: RunBindings {
                        assignment_id: Uuid::new_v4(),
                        assignment_generation: 1,
                        connection: ConnectionBinding {
                            id: Uuid::new_v4(),
                            generation: 1,
                            provider: ProviderKind::Codex,
                            account_fingerprint: "a".repeat(64),
                            runtime_version: "explicit-synthetic-fixture".into(),
                            configuration_digest: "b".repeat(64),
                        },
                        supervisor: None,
                        policy_revision: 1,
                        runner_instance: Uuid::new_v4(),
                    },
                },
            },
        )
        .unwrap();
    assert!(original.advance().is_err());
    assert!(!child(&saved).exists());
    assert!(original.progress().reconciliation_required);
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .is_empty());
}

#[test]
fn the_original_total_deadline_cancels_stop_without_renewal_or_effects() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(10),
        ..VolumeOperationOptions::default()
    };
    let stop = options.cancellation.clone();
    let mut original = owner(&f, &c, &volume, options);
    let wait_until = std::time::Instant::now() + Duration::from_secs(2);
    while !stop.is_cancelled() && std::time::Instant::now() < wait_until {
        std::thread::sleep(Duration::from_millis(2));
    }
    assert!(stop.is_cancelled());
    assert!(original.advance().is_err());
    assert!(original.advance().is_err());
    assert!(f
        .service
        .artifact_validation_workspace_history(&f.session, r.command_id)
        .unwrap()
        .is_none());
}

#[test]
fn original_mount_directory_replacement_is_rejected_before_repository_mutation() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let saved = original.advance().unwrap().record.unwrap();
    original.advance().unwrap();
    let root = saved.destination_volume.mount_path.as_ref().unwrap();
    fs::rename(root, root.with_extension("original")).unwrap();
    fs::create_dir(root).unwrap();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(original.advance().is_err());
    assert!(!child(&saved).exists());
}

#[test]
fn prepared_tree_tampering_cannot_return_a_borrowed_prepared_input() {
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let saved = finish_validation(&mut original);
    fs::write(
        child(&saved).join("app.txt"),
        b"changed after observation\n",
    )
    .unwrap();
    assert!(original.prepared().is_err());
    assert_eq!(history(&f, &r).record.revision, 5);
}

#[test]
fn precommit_failures_keep_exact_intent_or_final_settlement_without_repeating_effects() {
    for revision in [1, 5] {
        let f = Fixture::new();
        let r = input(&f);
        let c = command(&r);
        let (volume, _) = destination(&f);
        let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
        if revision == 5 {
            original.advance().unwrap();
            original.advance().unwrap();
        }
        validation_hooks::BEFORE_COMMIT_FAILURE.set(revision);
        assert!(original.advance().is_err());
        assert!(original.progress().persistence_pending);
        if revision == 1 {
            assert!(f
                .service
                .artifact_validation_workspace_history(&f.session, r.command_id)
                .unwrap()
                .is_none());
        } else {
            assert_eq!(
                history(&f, &r).record.phase,
                ValidationPreparationPhase::PreparedEvidence
            );
            assert!(WorkspaceLifecycleService::new(&f.service.store)
                .snapshot()
                .unwrap()
                .active
                .is_empty());
        }
        assert!(original.prepared().is_err());
        let completed = finish_validation(&mut original);
        assert_eq!(completed.revision, 5);
        assert_eq!(
            f.service
                .store
                .replay(
                    &format!("validation-workspace:{}", completed.workspace_id),
                    0,
                    10
                )
                .unwrap()
                .len(),
            5
        );
    }
}

#[test]
fn plan_stop_after_materialization_blocks_evidence_publication_and_leaves_original_fence() {
    use crate::plans::{PlanActor, PlanCommand, PlanOperation, PlanRegistry};
    let f = Fixture::new();
    let r = input(&f);
    let c = command(&r);
    let (volume, _) = destination(&f);
    let mut original = owner(&f, &c, &volume, VolumeOperationOptions::default());
    let reserved = original.advance().unwrap().record.unwrap();
    original.advance().unwrap();
    let db = f.database.clone();
    let core = f.session.clone();
    let team_id = r.selection.expected_team_id;
    validation_hooks::AFTER_MATERIALIZE.replace(Some(Box::new(move || {
        let store = Store::open(db, &KEY).unwrap();
        let plans = PlanRegistry::new(&store);
        let team = plans.snapshot(team_id).unwrap().unwrap();
        plans
            .execute(
                &core,
                &PlanCommand {
                    command_id: "stop-after-materialization".into(),
                    expected_revision: team.revision,
                    team_id,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            )
            .unwrap();
    })));
    assert!(original.advance().is_err());
    assert!(original.prepared().is_err());
    assert!(child(&reserved).exists());
    assert_eq!(
        PlanRegistry::new(&f.service.store)
            .snapshot(team_id)
            .unwrap()
            .unwrap()
            .status,
        crate::plans::TeamPlanStatus::Stopped
    );
    assert_eq!(
        history(&f, &r).record.phase,
        ValidationPreparationPhase::PreparationEntering
    );
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .contains_key(&reserved.lifecycle_operation_id));
}

#[path = "validation_workspace_lifecycle_tests.rs"]
mod project_lifecycle_tests;
