//! Actual immutable encrypted source receipts and original synthetic mounts.
//! No provider, APFS, Keychain, check command or invented capture authority.
use super::*;
use crate::managed_workspace::integration::hooks as preparation_hooks;
use crate::managed_workspace::{
    integration::*, ManagedVolume, ManagedWorkspaceService, MountCommand, MountOperation,
};
use crate::workspace_storage::{
    WorkspaceStorageCommand, WorkspaceStorageOperation, WorkspaceStorageService,
};
use std::{os::unix::fs::MetadataExt, time::Duration};

fn destination(f: &Fixture) -> (ManagedVolume<'_, Mount>, Fake) {
    let root = f
        ._temp
        .path()
        .join(format!("integration-volumes-{}", Uuid::new_v4()));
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
                command_id: format!("integration-volume-{id}"),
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
                    command_id: format!("integration-mount-{id}"),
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

fn input(f: &Fixture) -> IntegrationCandidateReceipt {
    let artifacts = outputs(f, [left, right]);
    publish(f, &request(f, &artifacts))
}
fn command(r: &IntegrationCandidateReceipt) -> BeginIntegrationWorkspace {
    BeginIntegrationWorkspace {
        command_id: Uuid::new_v4(),
        selection: r.record.request.selection.clone(),
        expected_project_revision: r.record.request.expected_project_revision,
        expected_team_revision: r.record.request.expected_team_revision,
        candidate_id: r.record.candidate_id,
        expected_candidate_revision: 1,
        expected_merge_digest: r.record.merge_digest.clone(),
    }
}
fn owner<'s, 'v>(
    f: &'s Fixture,
    c: &BeginIntegrationWorkspace,
    v: &'v ManagedVolume<'s, Mount>,
    options: VolumeOperationOptions,
) -> IntegrationWorkspaceOwner<'s, 'v, Mount> {
    f.service
        .begin_integration_workspace(&f.session, c, v, &f.blobs, options, Arc::new(()))
        .unwrap()
}
fn finish_integration(
    o: &mut IntegrationWorkspaceOwner<'_, '_, Mount>,
) -> IntegrationWorkspaceRecord {
    for _ in 0..6 {
        let p = o.advance().unwrap();
        if p.record
            .as_ref()
            .is_some_and(|r| r.phase == IntegrationPreparationPhase::Prepared)
        {
            return o.prepared().unwrap().record().clone();
        }
    }
    panic!("bounded preparation did not finish");
}
fn history(f: &Fixture, c: &BeginIntegrationWorkspace) -> IntegrationWorkspaceHistory {
    f.service
        .integration_workspace_history(&f.session, c.selection.expected_project_id, c.candidate_id)
        .unwrap()
        .unwrap()
}
fn child(r: &IntegrationWorkspaceRecord) -> PathBuf {
    r.destination_volume
        .mount_path
        .as_ref()
        .unwrap()
        .join(format!("integration-{}", r.workspace_id))
}
fn stopped_options() -> VolumeOperationOptions {
    let o = VolumeOperationOptions::default();
    o.cancellation.cancel();
    o
}
struct ProjectionOverride;
impl ProjectionOverride {
    fn set(key: String, value: Option<codeswitch_storage::Projection>) -> Self {
        preparation_hooks::PROJECTION.replace(Some((key, value)));
        Self
    }
}
impl Drop for ProjectionOverride {
    fn drop(&mut self) {
        preparation_hooks::PROJECTION.replace(None);
    }
}

#[test]
fn complete_original_journey_writes_exact_merge_without_execution_or_baseline_change() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, fake) = destination(&f);
    let before = serde_json::to_value(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap(),
    )
    .unwrap();
    let baseline = CaptureArchiveService::new(&f.service.store)
        .selection(c.selection.expected_project_id)
        .unwrap();
    let counts = {
        let s = fake.state.lock().unwrap();
        (s.creates, s.unlocks)
    };
    let mut original = owner(&f, &c, &v, VolumeOperationOptions::default());
    assert!(original.progress().record.is_none());
    let r = finish_integration(&mut original);
    let root = child(&r);
    assert_eq!(fs::read(root.join("app.txt")).unwrap(), b"left changes\n");
    assert_eq!(fs::read(root.join("right.bin")).unwrap(), [0, 255, 42]);
    let observed = original.prepared().unwrap().observation().clone();
    assert_eq!(observed.merge_digest, input.record.merge_digest);
    assert_eq!(observed.candidate, input.record.candidate.clone().unwrap());
    assert_eq!(
        observed.repository.snapshot_id,
        observed.candidate.content_digest
    );
    assert!(observed.repository.source_head.is_none());
    let repo = git2::Repository::open(&root).unwrap();
    let commit = repo.head().unwrap().peel_to_commit().unwrap();
    assert_eq!(
        repo.index().unwrap().write_tree().unwrap(),
        commit.tree_id()
    );
    assert!(repo.statuses(None).unwrap().is_empty());
    assert!(!r.execution_available);
    assert!(!observed.execution_available);
    assert_eq!(
        serde_json::to_value(
            ExecutionAuthority::new(&f.service.store)
                .snapshot()
                .unwrap()
        )
        .unwrap(),
        before
    );
    assert_eq!(
        CaptureArchiveService::new(&f.service.store)
            .selection(c.selection.expected_project_id)
            .unwrap(),
        baseline
    );
    let s = fake.state.lock().unwrap();
    assert_eq!((s.creates, s.unlocks), counts);
    assert_eq!(history(&f, &c).record.revision, 5);
}

#[test]
fn no_live_source_reads_and_no_new_capture_provenance() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    for pin in &input.record.request.artifacts {
        let source = crate::worker_artifact::authenticated_check_input(
            &f.service.store,
            pin.artifact.artifact_id,
        )
        .unwrap();
        fs::remove_dir_all(
            &source
                .record
                .source
                .allocation
                .workspace_scope
                .canonical_path,
        )
        .unwrap();
    }
    let (v, _) = destination(&f);
    let r = finish_integration(&mut owner(&f, &c, &v, VolumeOperationOptions::default()));
    assert_eq!(r.source_candidate.inputs, input.record.inputs);
    assert!(r.observation.unwrap().repository.source_head.is_none());
}

#[test]
fn preeffect_pending_sql_and_ack_retries_keep_original_bytes_and_one_binding() {
    for revision in 1..=3 {
        for lost in [false, true] {
            let f = Fixture::new();
            let c = command(&input(&f));
            let (v, _) = destination(&f);
            let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
            if revision >= 2 {
                o.advance().unwrap();
            }
            if revision >= 3 {
                o.advance().unwrap();
            }
            if lost {
                preparation_hooks::LOST_ACK.set(revision);
            } else {
                preparation_hooks::BEFORE_COMMIT_FAILURE.set(revision);
            }
            assert!(o.advance().is_err());
            assert!(o.progress().persistence_pending);
            let r = finish_integration(&mut o);
            assert_eq!(r.revision, 5);
            assert_eq!(history(&f, &c).record.command.command_id, c.command_id);
        }
    }
}

#[test]
fn final_ack_can_be_recovered_but_new_owner_is_history_only() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::LOST_ACK.set(5);
    assert!(o.advance().is_err());
    assert_eq!(history(&f, &c).record.revision, 5);
    assert_eq!(finish_integration(&mut o).revision, 5);
    drop(o);
    let mut retry = owner(&f, &c, &v, VolumeOperationOptions::default());
    assert!(retry.advance().unwrap().historical_only);
    assert!(retry.prepared().is_err());
    let mut changed = c.clone();
    changed.command_id = Uuid::new_v4();
    assert!(owner(&f, &changed, &v, VolumeOperationOptions::default())
        .advance()
        .is_err());
}

#[test]
fn stop_after_final_commit_acknowledges_history_without_prepared_availability() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let options = VolumeOperationOptions::default();
    let token = options.cancellation.clone();
    let mut o = owner(&f, &c, &v, options);
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::LOST_ACK.set(5);
    assert!(o.advance().is_err());
    token.cancel();
    assert!(o.advance().is_err());
    assert_eq!(o.progress().record.unwrap().revision, 5);
    assert!(o.prepared().is_err());
    assert_eq!(history(&f, &c).record.revision, 5);
}

#[test]
fn evidence_ack_unknown_retains_output_and_started_fence_without_repeat() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::LOST_ACK.set(4);
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    assert_eq!(r.phase, IntegrationPreparationPhase::PreparedEvidence);
    let inode = fs::metadata(child(&r)).unwrap().ino();
    assert!(o.advance().is_err());
    assert!(o.progress().reconciliation_required);
    assert!(o.prepared().is_err());
    assert_eq!(fs::metadata(child(&r)).unwrap().ino(), inode);
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .contains_key(&r.lifecycle_operation_id));
    drop(o);
    assert!(child(&r).exists());
}

#[test]
fn started_ack_uncertainty_never_enters_or_replays_materializer() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::ENTERING_FAILURE.set(true);
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    assert_eq!(r.revision, 3);
    assert!(!child(&r).exists());
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert!(o.progress().reconciliation_required);
}

#[test]
fn stop_after_physical_response_retains_tree_and_never_publishes_success() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut o = owner(&f, &c, &v, options);
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::AFTER_MATERIALIZE.replace(Some(Box::new(move || stop.cancel())));
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    assert_eq!(r.revision, 3);
    assert!(child(&r).exists());
    assert!(o.prepared().is_err());
    assert!(o.advance().is_err());
    drop(o);
    assert!(child(&r).exists());
}

#[test]
fn original_deadline_cannot_be_rearmed_by_retained_retry() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let options = VolumeOperationOptions {
        timeout: Duration::from_millis(50),
        ..Default::default()
    };
    let stop = options.cancellation.clone();
    let mut o = owner(&f, &c, &v, options);
    std::thread::sleep(Duration::from_millis(75));
    assert!(stop.is_cancelled());
    assert!(o.advance().is_err());
    assert!(o.advance().is_err());
    assert!(o.progress().record.is_none());
    assert!(f
        .service
        .begin_integration_workspace(
            &f.session,
            &c,
            &v,
            &f.blobs,
            stopped_options(),
            Arc::new(())
        )
        .is_err());
}

#[test]
fn existing_child_fails_without_cleanup() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    let r = history(&f, &c).record;
    fs::create_dir(child(&r)).unwrap();
    fs::write(child(&r).join("keep"), b"untouched").unwrap();
    o.advance().unwrap();
    assert!(o.advance().is_err());
    assert_eq!(fs::read(child(&r).join("keep")).unwrap(), b"untouched");
    assert!(o.progress().retention.is_some());
    drop(o);
    assert!(child(&r).exists());
}

#[test]
fn output_drift_revokes_borrowed_prepared_evidence() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut o);
    fs::write(child(&r).join("right.bin"), b"changed").unwrap();
    assert!(o.prepared().is_err());
    assert_eq!(history(&f, &c).record.revision, 5);
}

#[test]
fn projection_rollback_missing_binding_and_later_receipts_fail_closed() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    let r = history(&f, &c).record;
    let key = format!("integration.workspace.v1.{}", r.workspace_id);
    let old = f.service.store.load_projection(&key).unwrap();
    finish_integration(&mut o);
    {
        let _guard = ProjectionOverride::set(key.clone(), old);
        assert!(f
            .service
            .integration_workspace_history(
                &f.session,
                c.selection.expected_project_id,
                c.candidate_id
            )
            .is_err());
    }
    {
        let _guard = ProjectionOverride::set(key, None);
        assert!(f
            .service
            .integration_workspace_history(
                &f.session,
                c.selection.expected_project_id,
                c.candidate_id
            )
            .is_err());
    }
    {
        let _guard = ProjectionOverride::set(
            format!(
                "integration.workspace.candidate.v1.{}.{}",
                c.selection.expected_project_id, c.candidate_id
            ),
            None,
        );
        assert!(f
            .service
            .integration_workspace_history(
                &f.session,
                c.selection.expected_project_id,
                c.candidate_id
            )
            .is_err());
    }
}

// Opt-in traversal observation only. A panic restores the original disabled
// counter, and no Store or authority state is altered by counting reads.
struct JournalReads;
impl JournalReads {
    fn begin() -> Self {
        assert!(preparation_hooks::JOURNAL_READS.replace(Some(0)).is_none());
        Self
    }
    fn count(&self) -> usize {
        preparation_hooks::JOURNAL_READS.get().unwrap()
    }
}
impl Drop for JournalReads {
    fn drop(&mut self) {
        preparation_hooks::JOURNAL_READS.set(None);
    }
}

#[test]
fn binding_read_pass_reuses_authenticated_history_only_within_the_current_guard() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut original = owner(&f, &c, &v, VolumeOperationOptions::default());
    original.advance().unwrap();
    let workspace = original.progress().record.unwrap().workspace_id;
    let journal_key = format!("integration.workspace.v1.{workspace}");
    let early = f.service.store.load_projection(&journal_key).unwrap();
    let prepared = finish_integration(&mut original);
    let companion_key = format!(
        "integration.workspace.candidate.v1.{}.{}",
        c.selection.expected_project_id, c.candidate_id
    );
    let mut conflicting = f
        .service
        .store
        .load_projection(&companion_key)
        .unwrap()
        .unwrap();
    conflicting.value["commandId"] = serde_json::json!(Uuid::new_v4());

    {
        let reads = JournalReads::begin();
        // prepared() acquires its own fresh dispatch guard and validates the
        // complete companion/history pair through current_binding().
        let observed = original.prepared().unwrap();
        assert_eq!(reads.count(), 1);
        assert_eq!(observed.record().workspace_id, workspace);
        assert_eq!(observed.record().command.command_id, c.command_id);
        assert_eq!(
            serde_json::to_value(observed.record()).unwrap(),
            serde_json::to_value(&prepared).unwrap()
        );
    }

    // Each subsequent gate must reopen the current companion and complete
    // immutable journal. A successful earlier pass cannot hide deletion,
    // an intact older head, or an unrelated companion request identity.
    for (key, replacement) in [
        (companion_key.clone(), None),
        (journal_key.clone(), None),
        (journal_key, early),
        (companion_key, Some(conflicting)),
    ] {
        {
            let _override = ProjectionOverride::set(key, replacement);
            assert!(original.prepared().is_err());
        }
        let reads = JournalReads::begin();
        assert!(original.prepared().is_ok());
        assert_eq!(reads.count(), 1);
    }
    assert_eq!(
        serde_json::to_value(history(&f, &c).record).unwrap(),
        serde_json::to_value(&prepared).unwrap()
    );
}

#[test]
fn current_plan_stop_before_effects_keeps_history_but_blocks_preparation() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    stop_plan(&f, &input.record.request);
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    assert_eq!(r.revision, 2);
    assert!(!child(&r).exists());
}

#[test]
fn plan_change_after_response_blocks_evidence_and_keeps_original_lifecycle_fence() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    let db = f.database.clone();
    let core = f.session.clone();
    let request = input.record.request.clone();
    preparation_hooks::AFTER_MATERIALIZE.replace(Some(Box::new(move || {
        let store = Store::open(db, &KEY).unwrap();
        let plans = PlanRegistry::new(&store);
        plans
            .execute(
                &core,
                &PlanCommand {
                    command_id: "stop-after-integration".into(),
                    expected_revision: request.expected_team_revision,
                    team_id: request.selection.expected_team_id,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            )
            .unwrap();
    })));
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    assert_eq!(r.revision, 3);
    assert!(child(&r).exists());
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .snapshot()
        .unwrap()
        .active
        .contains_key(&r.lifecycle_operation_id));
}

#[test]
fn new_core_reads_history_but_cannot_restore_original_owner() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut o);
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(o.prepared().is_err());
    assert!(f
        .service
        .integration_workspace_history(&f.session, c.selection.expected_project_id, c.candidate_id)
        .is_err());
    let h = f
        .service
        .integration_workspace_history(&next, c.selection.expected_project_id, c.candidate_id)
        .unwrap()
        .unwrap();
    assert_eq!(h.record.revision, r.revision);
    assert!(h.history_only);
    drop(o);
    let mut reopened = f
        .service
        .begin_integration_workspace(
            &next,
            &c,
            &v,
            &f.blobs,
            VolumeOperationOptions::default(),
            Arc::new(()),
        )
        .unwrap();
    assert!(reopened.advance().unwrap().historical_only);
    assert!(reopened.prepared().is_err());
}

#[test]
fn mismatched_current_inputs_and_foreign_store_fail_before_intent() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let foreign = Fixture::new();
    assert!(foreign
        .service
        .begin_integration_workspace(
            &foreign.session,
            &c,
            &v,
            &foreign.blobs,
            VolumeOperationOptions::default(),
            Arc::new(())
        )
        .is_err());
    for variant in 0..5 {
        let mut bad = c.clone();
        match variant {
            0 => bad.expected_merge_digest = "a".repeat(64),
            1 => bad.expected_project_revision += 1,
            2 => bad.expected_team_revision += 1,
            3 => bad.selection.expected_selection_revision += 1,
            _ => bad.selection.expected_team_id = Uuid::new_v4(),
        }
        let mut o = owner(&f, &bad, &v, VolumeOperationOptions::default());
        assert!(o.advance().is_err());
        assert!(o.progress().record.is_none());
    }
    assert!(f
        .service
        .integration_workspace_history(&f.session, c.selection.expected_project_id, c.candidate_id)
        .unwrap()
        .is_none());
}

#[test]
fn source_receipt_drift_before_reopen_fails_without_destination_or_substitution() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = o.advance().unwrap().record.unwrap();
    let key = format!(
        "integration.candidate.v1.{}.{}",
        c.selection.expected_project_id, c.candidate_id
    );
    let _override = super::Override::set(key, None);
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert!(o.prepared().is_err());
}

#[test]
fn original_root_replacement_prevents_effect() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = o.advance().unwrap().record.unwrap();
    let root = r.destination_volume.mount_path.as_ref().unwrap();
    let moved = root.with_extension("held-original");
    fs::rename(root, &moved).unwrap();
    fs::create_dir(root).unwrap();
    fs::set_permissions(root, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert!(moved.exists());
}

#[test]
fn original_app_lock_and_mount_are_retained_after_partial_failure_without_cleanup() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, fake) = destination(&f);
    let keepalive = Arc::new(());
    let weak = Arc::downgrade(&keepalive);
    let mut o = f
        .service
        .begin_integration_workspace(
            &f.session,
            &c,
            &v,
            &f.blobs,
            VolumeOperationOptions::default(),
            keepalive,
        )
        .unwrap();
    o.advance().unwrap();
    let r = history(&f, &c).record;
    fs::create_dir(child(&r)).unwrap();
    o.advance().unwrap();
    assert!(o.advance().is_err());
    assert!(weak.upgrade().is_some());
    assert_eq!(fake.state.lock().unwrap().held, 1);
    drop(o);
    assert!(weak.upgrade().is_none());
    assert!(child(&r).exists());
    assert_eq!(fake.state.lock().unwrap().held, 1);
    drop(v);
    assert_eq!(fake.state.lock().unwrap().held, 0);
    assert!(child(&r).exists());
}

#[test]
fn complete_conflicts_never_reserve_destination() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [left, |root| {
            fs::write(root.join("app.txt"), b"incompatible").unwrap();
        }],
    );
    let input = publish(&f, &request(&f, &artifacts));
    assert!(input.record.candidate.is_none());
    let c = command(&input);
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    assert!(o.advance().is_err());
    assert!(o.progress().record.is_none());
}

#[test]
fn unrelated_unreleased_writer_blocks_unknown_scope_before_any_repository_effect() {
    use crate::execution::{ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings};
    let f = Fixture::new();
    let c = command(&input(&f));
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
fn lost_original_lifecycle_intent_ack_cannot_obtain_another_permit() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    o.advance().unwrap();
    o.advance().unwrap();
    preparation_hooks::INTENT_ACK_FAILURE.set(true);
    assert!(o.advance().is_err());
    let r = history(&f, &c).record;
    let life = WorkspaceLifecycleService::new(&f.service.store);
    let first = life.operation(r.lifecycle_operation_id).unwrap().unwrap();
    assert_eq!(
        first.phase,
        crate::workspace_lifecycle::LifecyclePhase::Intent
    );
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert_eq!(
        life.operation(r.lifecycle_operation_id)
            .unwrap()
            .unwrap()
            .revision,
        first.revision
    );
    drop(o);
    let mut fresh = owner(&f, &c, &v, VolumeOperationOptions::default());
    assert!(fresh.advance().unwrap().historical_only);
    assert!(fresh.prepared().is_err());
    assert_eq!(
        life.operation(r.lifecycle_operation_id)
            .unwrap()
            .unwrap()
            .revision,
        first.revision
    );
}

#[test]
fn concurrent_same_candidate_has_one_original_owner_and_one_history_view() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let a = owner(&f, &c, &v, VolumeOperationOptions::default());
    let b = owner(&f, &c, &v, VolumeOperationOptions::default());
    let barrier = std::sync::Barrier::new(2);
    let (one, two) = std::thread::scope(|scope| {
        let run = |mut owner: IntegrationWorkspaceOwner<'_, '_, Mount>| {
            barrier.wait();
            owner.advance().unwrap()
        };
        let first = scope.spawn(move || run(a));
        let second = scope.spawn(move || run(b));
        (first.join().unwrap(), second.join().unwrap())
    });
    assert_ne!(one.historical_only, two.historical_only);
    assert_eq!(
        one.record.unwrap().command.command_id,
        two.record.unwrap().command.command_id
    );
    assert_eq!(history(&f, &c).record.revision, 1);
}

#[test]
fn same_volume_disjoint_sibling_is_supported_through_existing_verified_mount_boundary() {
    let f = Fixture::new();
    let job = f.create(0);
    let fake = f.fake(job.job_id);
    let mut left_output = None;
    f.service
        .assignment_workspaces()
        .with_prepared_backends(
            &f.session,
            job.job_id,
            &f.blobs,
            &VolumeOperationOptions::default(),
            (fake.clone(), fake.clone(), fake.clone()),
            |workspace| {
                left(workspace.root());
                let c = f.command(workspace, job.job_id, "same-volume-left");
                let artifacts = f.service.worker_artifacts();
                let mut o = artifacts.owner(
                    &f.session,
                    &c,
                    workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default(),
                )?;
                left_output = Some(finish(&mut o).record);
                Ok(())
            },
        )
        .unwrap();
    let left_output = left_output.unwrap();
    let right_output = output_versions(&f, 1, &[right]).remove(0);
    let candidate = publish(&f, &request(&f, &[left_output.clone(), right_output]));
    let c = command(&candidate);
    // Existing mount service re-observes actual synthetic mount identity; this
    // creates a new held volume through its verified-key boundary, never from
    // an integration history record and never by attaching again.
    #[derive(Clone)]
    struct Observe(Fake);
    impl WorkspaceMountBackend for Observe {
        type Mount = Mount;
        fn unlock(
            &self,
            _: &Path,
            _: Uuid,
            _: &[u8; 32],
            _: &VolumeOperationOptions,
        ) -> Result<Mount> {
            panic!("observation must not attach")
        }
        fn observe(
            &self,
            root: &Path,
            id: Uuid,
            _: &VolumeOperationOptions,
        ) -> Result<Option<Mount>> {
            let path = root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap();
            let mut s = self.0.state.lock().unwrap();
            s.held += 1;
            Ok(Some(Mount {
                state: self.0.state.clone(),
                path,
                uuid: s.volumes[&id].volume_uuid.clone().unwrap(),
            }))
        }
    }
    let service = ManagedWorkspaceService::with_backends(
        &f.service.store,
        &f.root,
        fake.clone(),
        Observe(fake.clone()),
    )
    .unwrap();
    let prior = service.snapshot(job.volume_id).unwrap().unwrap();
    let volume = service
        .mount(
            &f.session,
            &MountCommand {
                command_id: "integration-original-volume-observation".into(),
                expected_revision: prior.revision,
                actor: Actor::User,
                volume_id: job.volume_id,
                enrollment_revision: prior.enrollment_revision,
                operation: MountOperation::Recover,
            },
            &VolumeOperationOptions::default(),
        )
        .unwrap()
        .volume
        .unwrap();
    let r = finish_integration(&mut owner(
        &f,
        &c,
        &volume,
        VolumeOperationOptions::default(),
    ));
    assert_eq!(
        r.destination_volume.volume_id,
        left_output.source.allocation.volume_id
    );
    let source = &left_output.source.allocation.workspace_scope.canonical_path;
    assert!(!child(&r).starts_with(source));
    assert!(!source.starts_with(child(&r)));
    assert_eq!(
        fs::read(child(&r).join("app.txt")).unwrap(),
        b"left changes\n"
    );
}

#[test]
fn exact_delete_binary_and_executable_merge_is_preserved_on_disk() {
    let f = Fixture::new();
    let artifacts = outputs(
        &f,
        [
            |p| {
                fs::remove_file(p.join("app.txt")).unwrap();
            },
            |p| {
                fs::write(p.join("tool"), [0, 255, 10]).unwrap();
                fs::set_permissions(p.join("tool"), fs::Permissions::from_mode(0o755)).unwrap();
            },
        ],
    );
    let c = command(&publish(&f, &request(&f, &artifacts)));
    let (v, _) = destination(&f);
    let r = finish_integration(&mut owner(&f, &c, &v, VolumeOperationOptions::default()));
    assert!(!child(&r).join("app.txt").exists());
    assert_eq!(fs::read(child(&r).join("tool")).unwrap(), [0, 255, 10]);
    assert_ne!(
        fs::metadata(child(&r).join("tool")).unwrap().mode() & 0o111,
        0
    );
    let repo = git2::Repository::open(child(&r)).unwrap();
    let entry = repo
        .index()
        .unwrap()
        .get_path(Path::new("tool"), 0)
        .unwrap();
    assert_eq!(entry.mode, 0o100755);
}

#[test]
fn authenticated_mount_aliasing_a_source_root_is_rejected_before_intent_or_writes() {
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let source = crate::worker_artifact::authenticated_check_input(
        &f.service.store,
        input.record.request.artifacts[0].artifact.artifact_id,
    )
    .unwrap();
    let source_path = source
        .record
        .source
        .allocation
        .workspace_scope
        .canonical_path;
    let root = f._temp.path().join("alias-backend");
    let id = Uuid::new_v4();
    let fake = f.fake(id);
    #[derive(Clone)]
    struct Alias(Fake, PathBuf);
    impl WorkspaceMountBackend for Alias {
        type Mount = Mount;
        fn unlock(
            &self,
            _: &Path,
            id: Uuid,
            _: &[u8; 32],
            _: &VolumeOperationOptions,
        ) -> Result<Mount> {
            let mut s = self.0.state.lock().unwrap();
            s.unlocks += 1;
            s.held += 1;
            Ok(Mount {
                state: self.0.state.clone(),
                path: self.1.clone(),
                uuid: s.volumes[&id].volume_uuid.clone().unwrap(),
            })
        }
        fn observe(&self, _: &Path, _: Uuid, _: &VolumeOperationOptions) -> Result<Option<Mount>> {
            panic!("no mount replay")
        }
    }
    let options = VolumeOperationOptions::default();
    let enrollment =
        WorkspaceStorageService::with_backends(&f.service.store, &root, fake.clone(), fake.clone())
            .unwrap()
            .execute(
                &f.session,
                &WorkspaceStorageCommand {
                    command_id: "alias-enrollment".into(),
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
    let volume = ManagedWorkspaceService::with_backends(
        &f.service.store,
        &root,
        fake.clone(),
        Alias(fake, source_path.clone()),
    )
    .unwrap()
    .mount(
        &f.session,
        &MountCommand {
            command_id: "alias-mount".into(),
            expected_revision: 0,
            actor: Actor::User,
            volume_id: id,
            enrollment_revision: enrollment.revision,
            operation: MountOperation::Unlock,
        },
        &options,
    )
    .unwrap()
    .volume
    .unwrap();
    let before = fs::read(source_path.join("app.txt")).unwrap();
    let mut o = owner(&f, &c, &volume, options);
    assert!(o.advance().is_err());
    assert!(o.progress().record.is_none());
    assert_eq!(fs::read(source_path.join("app.txt")).unwrap(), before);
    assert!(f
        .service
        .integration_workspace_history(&f.session, c.selection.expected_project_id, c.candidate_id)
        .unwrap()
        .is_none());
}

#[test]
fn store_reopen_authenticates_history_without_original_handles() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut o);
    drop(o);
    drop(v);
    let service = CoordinatorService::new(Store::open(&f.database, &KEY).unwrap());
    let core = service.begin_execution_lifecycle().unwrap();
    let saved = service
        .integration_workspace_history(&core, c.selection.expected_project_id, c.candidate_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(saved.record).unwrap(),
        serde_json::to_value(r).unwrap()
    );
    assert!(saved.history_only);
}

#[test]
fn own_journal_missing_rollback_or_binding_loss_at_effect_entry_prevents_filesystem_mutation() {
    for variant in 0..3 {
        let f = Fixture::new();
        let c = command(&input(&f));
        let (v, _) = destination(&f);
        let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
        o.advance().unwrap();
        let r = o.advance().unwrap().record.unwrap();
        let key = format!("integration.workspace.v1.{}", r.workspace_id);
        let old = f.service.store.load_projection(&key).unwrap();
        let target = if variant == 2 {
            format!(
                "integration.workspace.candidate.v1.{}.{}",
                c.selection.expected_project_id, c.candidate_id
            )
        } else {
            key
        };
        let rollback = if variant == 1 { old } else { None };
        let _reset = ProjectionOverride;
        preparation_hooks::AFTER_ENTERING.replace(Some(Box::new(move || {
            preparation_hooks::PROJECTION.replace(Some((target, rollback)));
        })));
        assert!(o.advance().is_err(), "variant {variant}");
        assert!(!child(&r).exists(), "variant {variant} wrote a repository");
        assert!(o.progress().reconciliation_required);
        assert!(o.prepared().is_err());
        preparation_hooks::PROJECTION.replace(None);
        assert_eq!(history(&f, &c).record.revision, 3);
        assert!(o.advance().is_err());
        assert!(!child(&r).exists());
    }
}

#[test]
fn stop_after_reopen_is_sticky_and_never_starts_a_lifecycle_effect() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let options = VolumeOperationOptions::default();
    let stop = options.cancellation.clone();
    let mut o = owner(&f, &c, &v, options);
    o.advance().unwrap();
    let r = o.advance().unwrap().record.unwrap();
    stop.cancel();
    assert!(o.advance().is_err());
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert!(WorkspaceLifecycleService::new(&f.service.store)
        .operation(r.lifecycle_operation_id)
        .unwrap()
        .is_none());
    assert_eq!(history(&f, &c).record.revision, 2);
}

#[test]
fn missing_archive_does_not_replace_pinned_input_or_redecode_on_retry() {
    let f = Fixture::new();
    let c = command(&input(&f));
    let (v, _) = destination(&f);
    let mut o = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = o.advance().unwrap().record.unwrap();
    let blobs = f._temp.path().join("blobs");
    let hidden = f._temp.path().join("temporarily-missing");
    fs::rename(&blobs, &hidden).unwrap();
    assert!(o.advance().is_err());
    fs::rename(hidden, blobs).unwrap();
    assert!(o.advance().is_err());
    assert!(!child(&r).exists());
    assert!(o.prepared().is_err());
    assert_eq!(history(&f, &c).record.revision, 1);
}

#[test]
fn newer_optional_artifact_does_not_replace_the_exact_older_candidate_pin() {
    let f = Fixture::new();
    let versions = output_versions(
        &f,
        0,
        &[left, |p| {
            fs::write(p.join("app.txt"), b"later output").unwrap();
        }],
    );
    let right_output = output_versions(&f, 1, &[right]).remove(0);
    let input = publish(&f, &request(&f, &[versions[0].clone(), right_output]));
    let c = command(&input);
    let (v, _) = destination(&f);
    let r = finish_integration(&mut owner(&f, &c, &v, VolumeOperationOptions::default()));
    assert_eq!(
        fs::read(child(&r).join("app.txt")).unwrap(),
        b"left changes\n"
    );
    assert_eq!(
        r.source_candidate.request.artifacts[0].artifact.artifact_id,
        versions[0].artifact_id
    );
}

#[path = "integration_checks_tests.rs"]
mod checks;

#[test]
fn actual_integration_originals_own_project_blob_and_first_binding_without_transitive_claim() {
    use codeswitch_storage::{
        InventoryOwnership, InventoryRecordKind, InventoryResource, InventoryResourceKind,
    };
    let f = Fixture::new();
    let input = input(&f);
    let c = command(&input);
    let (v, fake) = destination(&f);
    let mut original = owner(&f, &c, &v, VolumeOperationOptions::default());
    let r = finish_integration(&mut original);
    let store = &f.service.store;
    let originals = store
        .read_native_integration_workspace_originals(r.workspace_id)
        .unwrap();
    let project = c.selection.expected_project_id.to_string();
    let expected_owner = InventoryOwnership::project(project.clone());
    let inventory = store.project_deletion_inventory(&project).unwrap();
    for (i, receipt) in originals.iter().enumerate() {
        let receipt = receipt.as_ref().unwrap();
        let revision = i as u64 + 1;
        let command = format!("integration-workspace:{}:{revision}", r.workspace_id);
        assert_eq!(receipt.projection["inventoryVersion"], json!(1));
        let proof = store
            .authenticated_command_projection(
                &format!("integration.workspace.v1.{}", r.workspace_id),
                &command,
            )
            .unwrap()
            .unwrap();
        assert_eq!(proof.projection, receipt.projection);
        assert_eq!(proof.ownership, expected_owner);
        for e in &receipt.events {
            assert_eq!(
                store.event_ownership(e.sequence).unwrap(),
                Some(expected_owner.clone())
            );
        }
        assert!(inventory
            .records
            .iter()
            .any(|row| row.kind == InventoryRecordKind::Command
                && row.id == command
                && row.ownership.as_ref() == Some(&expected_owner)));
    }
    let first = format!("integration-workspace:{}:1", r.workspace_id);
    let gate = store.dispatch_guard().unwrap();
    let bound = store
        .authenticated_projection_from_original_primary(
            &gate,
            &format!("integration.workspace.v1.{}", r.workspace_id),
            &first,
            &format!(
                "integration.workspace.candidate.v1.{}.{}",
                c.selection.expected_project_id, c.candidate_id
            ),
        )
        .unwrap();
    assert_eq!(bound.ownership(), &expected_owner);
    assert_eq!(
        bound.projection().value["workspaceId"],
        json!(r.workspace_id)
    );
    assert_eq!(
        bound.original().projection,
        originals[0].as_ref().unwrap().projection
    );
    drop(gate);
    let blob = inventory
        .resources
        .iter()
        .find(|resource| resource.resource.identity == input.record.frozen_record.hash)
        .unwrap();
    assert_eq!(
        blob.resource,
        InventoryResource::blob(&input.record.frozen_record)
    );
    assert!(!blob.physical_state_verified);
    assert!(blob.referenced_by_projects.contains(&project));
    for identity in [
        format!("integration.workspace.v1.{}", r.workspace_id),
        format!(
            "integration.candidate.v1.{}.{}",
            c.selection.expected_project_id, c.candidate_id
        ),
        format!(
            "workspace.storage.volume.v1:{}",
            r.destination_volume.volume_id
        ),
        format!(
            "workspace.managed.repository.v1:{}",
            input.record.inputs.artifacts[0].workspace_id
        ),
        format!(
            "workspace.managed.repository.v1:{}",
            input.record.inputs.artifacts[1].workspace_id
        ),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|resource| resource.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(!resource.physical_state_verified);
    }
    let sql = rusqlite::Connection::open(&f.database).unwrap();
    sql.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
        .unwrap();
    let count = || {
        sql.query_row("SELECT count(*) FROM commands", [], |row| {
            row.get::<_, u64>(0)
        })
        .unwrap()
    };
    let before = count();
    let effects = {
        let s = fake.state.lock().unwrap();
        (s.creates, s.unlocks)
    };
    original.advance().unwrap();
    assert_eq!(count(), before);
    assert_eq!(history(&f, &c).record.revision, 5);
    let s = fake.state.lock().unwrap();
    assert_eq!((s.creates, s.unlocks), effects);
    drop(s);
    let cold = Store::open(&f.database, &KEY).unwrap();
    assert_eq!(
        cold.read_native_integration_workspace_originals(r.workspace_id)
            .unwrap(),
        originals
    );
    assert!(!inventory.confirmation_available);
}

#[test]
fn original_integration_ack_refuses_missing_public_or_declared_inventory_before_materialization() {
    for erase_public in [false, true] {
        let f = Fixture::new();
        let c = command(&input(&f));
        let (v, fake) = destination(&f);
        let mut original = owner(&f, &c, &v, VolumeOperationOptions::default());
        preparation_hooks::LOST_ACK.set(1);
        assert!(original.advance().is_err());
        assert!(original.progress().persistence_pending);
        let saved = history(&f, &c).record;
        let command = format!("integration-workspace:{}:1", saved.workspace_id);
        let sql = rusqlite::Connection::open(&f.database).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
            .unwrap();
        sql.pragma_update(None, "foreign_keys", false).unwrap();
        if erase_public {
            assert_eq!(
                sql.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                    .unwrap(),
                1
            );
        } else {
            sql.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id=?1)",[&command]).unwrap();
            sql.execute(
                "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
                [&command],
            )
            .unwrap();
            assert_eq!(
                sql.execute(
                    "DELETE FROM data_inventory_commits WHERE command_id=?1",
                    [&command]
                )
                .unwrap(),
                1
            );
        }
        let count = || {
            sql.query_row("SELECT count(*) FROM commands", [], |row| {
                row.get::<_, u64>(0)
            })
            .unwrap()
        };
        let before = count();
        let effects = {
            let s = fake.state.lock().unwrap();
            (s.creates, s.unlocks)
        };
        assert!(original.advance().is_err());
        assert!(original.progress().persistence_pending);
        assert!(original.prepared().is_err());
        assert!(!child(&saved).exists());
        assert_eq!(count(), before);
        let s = fake.state.lock().unwrap();
        assert_eq!((s.creates, s.unlocks), effects);
    }
}
