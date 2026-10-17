//! Real SQLCipher, Git and encrypted blob evidence with a synthetic held mount.
//! No native APFS, Keychain, provider execution or quiescence claim.
#[path = "support/project_selection.rs"]
mod project_selection_fixture;
use codeswitch_orchestrator::{
    capture_archive::{CaptureArchiveService, CaptureRequest},
    execution::{
        ConnectionBinding, CoreSession, ExecutionAuthority, ExecutionCommand, ExecutionOperation,
        RunBindings,
    },
    managed_workspace::*,
    service::CoordinatorService,
    workspace_lifecycle::{
        LifecycleKind, LifecycleRequest, LifecycleTarget, WorkspaceLifecycleService,
    },
    workspace_observation::*,
    workspace_storage::*,
    Actor, Command, Error, Operation,
};
use codeswitch_providers::ProviderKind;
use codeswitch_storage::{BlobStore, Store};
use codeswitch_workspace::{
    Snapshot, SnapshotLimits, VolumeLifecycleState, VolumeOperationOptions, VolumeReconciliation,
    VolumeStatus,
};
use project_selection_fixture::ProjectSelectionFixture as _;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use uuid::Uuid;
use zeroize::Zeroizing;
type Result<T> = codeswitch_orchestrator::Result<T>;
const KEY: [u8; 32] = [94; 32];

#[path = "workspace_observation/inventory.rs"]
mod inventory;

#[derive(Clone, Default)]
struct Backend(Arc<Mutex<Option<VolumeStatus>>>);
impl WorkspaceKeyVault for Backend {
    fn volume_key(
        &self,
        _: &str,
        _: &str,
        _: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        Ok(Zeroizing::new([8; 32]))
    }
}
impl WorkspaceVolumeBackend for Backend {
    fn inspect_slot(
        &self,
        _: &Path,
        _: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .clone()
            .map_or(VolumeSlot::Vacant, VolumeSlot::Owned))
    }
    fn create(
        &self,
        root: &Path,
        id: Uuid,
        _: u64,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeStatus, VolumeBackendFailure> {
        let mounted = root.join(id.to_string()).join("mounted");
        fs::create_dir_all(&mounted).unwrap();
        fs::set_permissions(&mounted, fs::Permissions::from_mode(0o700)).unwrap();
        let status = VolumeStatus {
            id,
            state: VolumeLifecycleState::Detached,
            pending_operation: None,
            operation_id: None,
            volume_uuid: Some(Uuid::new_v4().to_string()),
        };
        *self.0.lock().unwrap() = Some(status.clone());
        Ok(status)
    }
    fn reconcile(
        &self,
        _: &Path,
        _: Uuid,
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        Ok(VolumeReconciliation {
            status: self.0.lock().unwrap().clone().unwrap(),
            settled: true,
        })
    }
}
struct Mount {
    root: PathBuf,
    uuid: String,
    backend: Backend,
}
impl HeldWorkspaceMount for Mount {
    fn mount_path(&self) -> &Path {
        &self.root
    }
    fn volume_uuid(&self) -> &str {
        &self.uuid
    }
    fn verify(&self, _: &VolumeOperationOptions) -> Result<()> {
        self.verify_local_identity()
    }
    fn verify_local_identity(&self) -> Result<()> {
        if self.root.is_dir()
            && self
                .backend
                .0
                .lock()
                .unwrap()
                .as_ref()
                .and_then(|s| s.volume_uuid.as_deref())
                == Some(self.uuid.as_str())
        {
            Ok(())
        } else {
            Err(Error::Permission("Synthetic mount unavailable".into()))
        }
    }
}
impl WorkspaceMountBackend for Backend {
    type Mount = Mount;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> Result<Mount> {
        let mut state = self.0.lock().unwrap();
        let state = state.as_mut().unwrap();
        state.state = VolumeLifecycleState::Mounted;
        Ok(Mount {
            root: root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap(),
            uuid: state.volume_uuid.clone().unwrap(),
            backend: self.clone(),
        })
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<Option<Mount>> {
        self.unlock(root, id, &[8; 32], options).map(Some)
    }
}
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    blobs: BlobStore,
    core: CoreSession,
    backend: Backend,
    volume_id: Uuid,
    enrollment_revision: u64,
    binding: WorkspaceBinding,
    snapshot: Snapshot,
    capture_id: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let root = directory.path().canonicalize().unwrap();
        let source = root.join("source");
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("file.txt"), b"captured original\n").unwrap();
        let db = root.join("store.db");
        let coordinator = CoordinatorService::new(Store::open(&db, &KEY).unwrap());
        let project = coordinator
            .execute(Command {
                command_id: "project".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Observation fixture".into(),
                    root_path: source.to_str().unwrap().into(),
                },
            })
            .unwrap()
            .project
            .unwrap();
        drop(coordinator);
        let store = Store::open(&db, &KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("fixture-core", 0)
            .unwrap()
            .session;
        let blobs = BlobStore::open(root.join("blobs"), &KEY).unwrap();
        let archives = CaptureArchiveService::new(&store);
        let published = archives
            .prepare(
                &core,
                &CaptureRequest {
                    command_id: "capture".into(),
                    expected_project_id: Uuid::parse_str(&project.id).unwrap(),
                    expected_selection_revision: 0,
                    selected_paths: vec!["file.txt".into()],
                    limits: SnapshotLimits::default(),
                },
            )
            .unwrap()
            .publish(&blobs)
            .unwrap();
        let receipt = archives.commit(&core, &published).unwrap();
        let snapshot = receipt.capture.open(&blobs).unwrap();
        let capture_id = receipt.capture.capture_id;
        let backend = Backend::default();
        let volume_id = Uuid::new_v4();
        let enrollment = WorkspaceStorageService::with_backends(
            &store,
            root.join("private"),
            backend.clone(),
            backend.clone(),
        )
        .unwrap()
        .execute(
            &core,
            &WorkspaceStorageCommand {
                command_id: "provision".into(),
                expected_revision: 0,
                actor: Actor::User,
                operation: WorkspaceStorageOperation::Provision {
                    volume_id,
                    size_mib: 256,
                },
            },
            &VolumeOperationOptions::default(),
        )
        .unwrap();
        let binding = WorkspaceBinding {
            workspace_id: Uuid::new_v4(),
            project_id: project.id,
            assignment_id: Some(Uuid::new_v4().to_string()),
            kind: WorkspaceKind::Worker,
        };
        Self {
            directory,
            store,
            blobs,
            core,
            backend,
            volume_id,
            enrollment_revision: enrollment.revision,
            binding,
            snapshot,
            capture_id,
        }
    }
    fn database(&self) -> PathBuf {
        self.directory.path().join("store.db")
    }
    fn with_workspace<T>(&self, callback: impl FnOnce(&ManagedWorkspaceExecution<'_>) -> T) -> T {
        let service = ManagedWorkspaceService::with_backends(
            &self.store,
            self.directory.path().join("private"),
            self.backend.clone(),
            self.backend.clone(),
        )
        .unwrap();
        let volume = service
            .mount(
                &self.core,
                &MountCommand {
                    command_id: "mount".into(),
                    expected_revision: 0,
                    actor: Actor::User,
                    volume_id: self.volume_id,
                    enrollment_revision: self.enrollment_revision,
                    operation: MountOperation::Unlock,
                },
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .volume
            .unwrap();
        let prepared = volume
            .prepare(
                &self.core,
                &PrepareWorkspaceCommand {
                    command_id: "prepare".into(),
                    expected_revision: 0,
                    actor: Actor::User,
                    binding: self.binding.clone(),
                    operation: PrepareOperation::Create,
                },
                &self.snapshot,
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .workspace
            .unwrap();
        let workspace = prepared
            .execution_binding(&self.binding, &VolumeOperationOptions::default())
            .unwrap();
        let lifecycle = WorkspaceLifecycleService::new(&self.store);
        lifecycle
            .register_allocation(
                &self.core,
                "allocate",
                lifecycle.snapshot().unwrap().revision,
                self.capture_id,
                &workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        callback(&workspace)
    }
    fn command(&self, name: &str) -> ObservationCommand {
        ObservationCommand {
            command_id: name.into(),
            workspace_id: self.binding.workspace_id,
            expected_revision: 0,
            expected_lifecycle_revision: WorkspaceLifecycleService::new(&self.store)
                .snapshot()
                .unwrap()
                .revision,
        }
    }
    fn with_inspection<T>(&self, callback: impl FnOnce(&dyn WorkspaceObservationAccess) -> T) -> T {
        let service = ManagedWorkspaceService::with_backends(
            &self.store,
            self.directory.path().join("private"),
            self.backend.clone(),
            self.backend.clone(),
        )
        .unwrap();
        let revision = service.snapshot(self.volume_id).unwrap().unwrap().revision;
        let volume = service
            .mount(
                &self.core,
                &MountCommand {
                    command_id: format!("inspect-mount-{revision}"),
                    expected_revision: revision,
                    actor: Actor::User,
                    volume_id: self.volume_id,
                    enrollment_revision: self.enrollment_revision,
                    operation: MountOperation::Recover,
                },
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .volume
            .unwrap();
        let inspection = volume
            .inspection_handle(&self.binding, &VolumeOperationOptions::default())
            .unwrap();
        callback(&inspection)
    }
    fn stage<'a>(
        &'a self,
        command: &ObservationCommand,
        workspace: &dyn WorkspaceObservationAccess,
    ) -> Box<PreparedWorkspaceObservation<'a>> {
        match WorkspaceObservationService::new(&self.store)
            .prepare(
                &self.core,
                command,
                workspace,
                &self.blobs,
                &VolumeOperationOptions::default(),
            )
            .unwrap()
        {
            ObservationPreparation::Prepared(stage) => stage,
            ObservationPreparation::Committed(_) => panic!("expected a new stage"),
        }
    }
    fn reserve(&self, root: &Path) -> Result<()> {
        let authority = ExecutionAuthority::new(&self.store);
        authority.execute(
            &self.core,
            &ExecutionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: authority.snapshot()?.revision,
                operation: ExecutionOperation::ReserveWriter {
                    run_id: Uuid::new_v4(),
                    root: root.into(),
                    bindings: RunBindings {
                        assignment_id: Uuid::new_v4(),
                        assignment_generation: 1,
                        connection: ConnectionBinding {
                            id: Uuid::new_v4(),
                            generation: 1,
                            provider: ProviderKind::Codex,
                            account_fingerprint: "a".repeat(64),
                            runtime_version: "synthetic".into(),
                            configuration_digest: "b".repeat(64),
                        },
                        supervisor: None,
                        policy_revision: 1,
                        runner_instance: Uuid::new_v4(),
                    },
                },
            },
        )?;
        Ok(())
    }
}

#[test]
fn edited_evidence_is_immutable_encrypted_and_does_not_restore_execution() {
    let f = Fixture::new();
    let command = f.with_workspace(|workspace| {
        fs::write(workspace.root().join("file.txt"), b"edited observation\n").unwrap();
        fs::write(workspace.root().join("new.bin"), [0, 255, 1]).unwrap();
        // Source is no longer needed: the service authenticates the archived capture.
        fs::remove_dir_all(f.directory.path().join("source")).unwrap();
        let command = f.command("observe");
        let stage = f.stage(&command, workspace);
        assert!(f.reserve(workspace.root()).is_err());
        let detailed = stage.record().open(&f.blobs).unwrap();
        assert_eq!(detailed.tree()["record"]["workingFileCount"], 2);
        assert_eq!(stage.record().changed_path_count, 2);
        fs::write(workspace.root().join("file.txt"), b"later external edit\n").unwrap();
        let service = WorkspaceObservationService::new(&f.store);
        let receipt = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert!(!receipt.duplicate);
        assert!(!receipt.record.execution_available);
        assert_eq!(receipt.record.binding.core_generation, f.core.generation());
        assert_eq!(receipt.record.binding.allocation.capture_id, f.capture_id);
        assert_eq!(receipt.record.tree_digest, stage.record().tree_digest);
        assert!(WorkspaceLifecycleService::new(&f.store)
            .snapshot()
            .unwrap()
            .active
            .is_empty());
        assert!(ExecutionAuthority::new(&f.store)
            .snapshot()
            .unwrap()
            .runs
            .is_empty());
        let event = f
            .store
            .replay(&f.binding.project_id, 0, 1000)
            .unwrap()
            .into_iter()
            .find(|e| e.kind == "workspaceEditedObserved")
            .unwrap();
        assert!(!event.payload.to_string().contains("edited observation"));
        command
    });
    let reopened = Store::open(f.database(), &KEY).unwrap();
    let service = WorkspaceObservationService::new(&reopened);
    let receipt = service.receipt(&command).unwrap().unwrap();
    assert!(receipt.duplicate);
    assert_eq!(
        receipt.record.open(&f.blobs).unwrap().tree()["record"]["workingFileCount"],
        2
    );
    assert_eq!(
        service
            .record(command.workspace_id)
            .unwrap()
            .unwrap()
            .tree_digest,
        receipt.record.tree_digest
    );
}

#[test]
fn lost_ack_retry_does_not_read_changed_tree_or_append_another_event() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("lost-ack");
        let stage = f.stage(&command, workspace);
        let service = WorkspaceObservationService::new(&f.store);
        let original = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        // Simulate receipt loss and make any second tree read fail.
        fs::remove_file(workspace.root().join(".git/index")).unwrap();
        let repeated = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert!(repeated.duplicate);
        assert_eq!(repeated.record.tree_digest, original.record.tree_digest);
        assert!(matches!(
            service
                .prepare(
                    &f.core,
                    &command,
                    workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default()
                )
                .unwrap(),
            ObservationPreparation::Committed(_)
        ));
        let events = f.store.replay(&f.binding.project_id, 0, 1000).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "workspaceEditedObserved")
                .count(),
            1
        );
        let mut altered = command.clone();
        altered.expected_revision = 1;
        assert!(service.receipt(&altered).is_err());
    });
}

#[test]
fn losing_stage_blocks_old_command_reobservation_across_core_restart() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("lost-stage");
        let stage = f.stage(&command, workspace);
        drop(stage);
        fs::write(
            workspace.root().join("file.txt"),
            b"changed after stage loss\n",
        )
        .unwrap();
        let service = WorkspaceObservationService::new(&f.store);
        assert!(service
            .prepare(
                &f.core,
                &command,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert!(service.record(command.workspace_id).unwrap().is_none());
        let authority = ExecutionAuthority::new(&f.store);
        let next = authority
            .begin_core("restart", authority.snapshot().unwrap().revision)
            .unwrap()
            .session;
        assert!(service
            .prepare(
                &next,
                &command,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(
            WorkspaceLifecycleService::new(&f.store)
                .snapshot()
                .unwrap()
                .active
                .len(),
            1
        );
        assert!(authority.snapshot().unwrap().runs.is_empty());
    });
}

#[test]
fn current_core_and_held_root_are_rechecked_before_commit() {
    for fault in ["core", "root", "mount", "repository-revision"] {
        let f = Fixture::new();
        f.with_workspace(|workspace| {
            let command = f.command(fault);
            let stage = f.stage(&command, workspace);
            match fault {
                "core" => {
                    let authority = ExecutionAuthority::new(&f.store);
                    authority
                        .begin_core("replacement", authority.snapshot().unwrap().revision)
                        .unwrap();
                }
                "root" => {
                    fs::rename(workspace.root(), workspace.root().with_extension("old")).unwrap();
                    fs::create_dir(workspace.root()).unwrap();
                }
                "mount" => {
                    f.backend.0.lock().unwrap().as_mut().unwrap().volume_uuid =
                        Some(Uuid::new_v4().to_string())
                }
                "repository-revision" => {
                    let guard = &workspace.projection_guards()[2];
                    let old = f.store.load_projection(&guard.key).unwrap().unwrap();
                    f.store
                        .commit(
                            &guard.key,
                            old.revision,
                            "change-repository",
                            &old.value,
                            &[],
                        )
                        .unwrap();
                }
                _ => unreachable!(),
            }
            assert!(
                WorkspaceObservationService::new(&f.store)
                    .commit(
                        &f.core,
                        &stage,
                        workspace,
                        &VolumeOperationOptions::default()
                    )
                    .is_err(),
                "accepted {fault}"
            );
            assert!(WorkspaceObservationService::new(&f.store)
                .record(command.workspace_id)
                .unwrap()
                .is_none());
            assert_eq!(
                WorkspaceLifecycleService::new(&f.store)
                    .snapshot()
                    .unwrap()
                    .active
                    .len(),
                1
            );
        });
    }
}

#[test]
fn existing_unadmitted_writer_and_mutation_intent_exclude_observation() {
    for writer in [true, false] {
        let f = Fixture::new();
        f.with_workspace(|workspace| {
            if writer {
                f.reserve(workspace.root()).unwrap();
            } else {
                let lifecycle = WorkspaceLifecycleService::new(&f.store);
                let permit = lifecycle
                    .begin(
                        &f.core,
                        &LifecycleRequest {
                            command_id: "uncertain-mount".into(),
                            expected_revision: lifecycle.snapshot().unwrap().revision,
                            target: LifecycleTarget::Volume {
                                volume_id: f.volume_id,
                            },
                            kind: LifecycleKind::Mount,
                            operation_digest: "c".repeat(64),
                        },
                    )
                    .unwrap();
                drop(permit);
            }
            let command = f.command("excluded");
            assert!(WorkspaceObservationService::new(&f.store)
                .prepare(
                    &f.core,
                    &command,
                    workspace,
                    &f.blobs,
                    &VolumeOperationOptions::default()
                )
                .is_err());
            assert!(WorkspaceObservationService::new(&f.store)
                .record(command.workspace_id)
                .unwrap()
                .is_none());
        });
    }
}

#[test]
fn corrupt_archive_is_rejected_after_intent_without_observing_edited_contents() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let capture = CaptureArchiveService::new(&f.store)
            .record(f.capture_id)
            .unwrap()
            .unwrap();
        fs::write(
            f.directory
                .path()
                .join("blobs")
                .join(format!("{}.blob", capture.chunks[0].hash)),
            b"corrupt",
        )
        .unwrap();
        let command = f.command("corrupt-archive");
        assert!(WorkspaceObservationService::new(&f.store)
            .prepare(
                &f.core,
                &command,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert_eq!(
            WorkspaceLifecycleService::new(&f.store)
                .snapshot()
                .unwrap()
                .active
                .len(),
            1
        );
        let events = f.store.replay(&f.binding.project_id, 0, 1000).unwrap();
        assert_eq!(
            events
                .iter()
                .filter(|e| e.kind == "workspaceObservationIntent")
                .count(),
            1
        );
        assert!(!events.iter().any(|e| e.kind == "workspaceEditedObserved"));
    });
}

#[test]
fn encrypted_details_and_inline_summary_must_agree_on_reopen() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("auth");
        let stage = f.stage(&command, workspace);
        let receipt = WorkspaceObservationService::new(&f.store)
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let mut changed = receipt.record.clone();
        changed.working_file_count += 1;
        assert!(changed.open(&f.blobs).is_err());
        let wrong_key = BlobStore::open(f.directory.path().join("blobs"), &[3; 32]).unwrap();
        assert!(receipt.record.open(&wrong_key).is_err());
        let path = f
            .directory
            .path()
            .join("blobs")
            .join(format!("{}.blob", receipt.record.evidence.hash));
        let mut ciphertext = fs::read(&path).unwrap();
        let last = ciphertext.len() - 1;
        ciphertext[last] ^= 1;
        fs::write(path, ciphertext).unwrap();
        assert!(receipt.record.open(&f.blobs).is_err());
        assert!(WorkspaceObservationService::new(&f.store)
            .record(command.workspace_id)
            .unwrap()
            .is_some());
    });
}

#[test]
fn different_store_or_changed_command_cannot_adopt_a_live_stage() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("exact-store");
        let stage = f.stage(&command, workspace);
        let other = Store::open(f.database(), &KEY).unwrap();
        assert!(WorkspaceObservationService::new(&other)
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default()
            )
            .is_err());
        assert!(WorkspaceObservationService::new(&other)
            .prepare(
                &f.core,
                &command,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        let service = WorkspaceObservationService::new(&f.store);
        let mut changed = command.clone();
        changed.expected_lifecycle_revision += 1;
        assert!(service
            .prepare(
                &f.core,
                &changed,
                workspace,
                &f.blobs,
                &VolumeOperationOptions::default()
            )
            .is_err());
        service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
    });
}

#[test]
fn failed_commit_keeps_exact_stage_for_explicit_retry_without_reobserving() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("retry-staged");
        let stage = f.stage(&command, workspace);
        let original_digest = stage.record().tree_digest.clone();
        let service = WorkspaceObservationService::new(&f.store);
        let cancelled = VolumeOperationOptions::default();
        cancelled.cancellation.cancel();
        assert!(service
            .commit(&f.core, &stage, workspace, &cancelled)
            .is_err());
        assert!(service.record(command.workspace_id).unwrap().is_none());
        assert_eq!(
            WorkspaceLifecycleService::new(&f.store)
                .snapshot()
                .unwrap()
                .active
                .len(),
            1
        );
        fs::write(
            workspace.root().join("file.txt"),
            b"changed while retry awaited\n",
        )
        .unwrap();
        let receipt = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert_eq!(receipt.record.tree_digest, original_digest);
        assert_eq!(receipt.record.changed_path_count, 0);
        assert!(!receipt.record.execution_available);
    });
}

#[test]
fn latest_projection_cannot_substitute_for_the_exact_command_and_event_evidence() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("historical-proof");
        let stage = f.stage(&command, workspace);
        let service = WorkspaceObservationService::new(&f.store);
        service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        let key = format!("workspace.observation.v1.{}", command.workspace_id);
        let projection = f.store.load_projection(&key).unwrap().unwrap();
        let mut changed = projection.value;
        changed["record"]["binding"]["revision"] = 2.into();
        changed["record"]["workingFileCount"] = 19.into();
        f.store
            .commit(
                &key,
                projection.revision,
                "poison-latest-observation",
                &changed,
                &[],
            )
            .unwrap();
        assert!(service.record(command.workspace_id).is_err());
        let original = service.receipt(&command).unwrap().unwrap();
        assert_eq!(original.record.binding.revision, 1);
        assert_eq!(original.record.working_file_count, 1);
        original.record.open(&f.blobs).unwrap();
    });
}

#[test]
fn transient_storage_path_failure_preserves_the_same_prepared_evidence() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        let command = f.command("storage-retry");
        let stage = f.stage(&command, workspace);
        let service = WorkspaceObservationService::new(&f.store);
        // The live SQLite handle remains open; a missing canonical database
        // path makes the shared dispatch gate fail before any new SQL commit.
        // Restoring the same inode restores the original storage identity.
        let hidden = f.database().with_extension("held");
        fs::rename(f.database(), &hidden).unwrap();
        let failure = service.commit(
            &f.core,
            &stage,
            workspace,
            &VolumeOperationOptions::default(),
        );
        fs::rename(&hidden, f.database()).unwrap();
        assert!(matches!(failure, Err(Error::Persistence(_))));
        assert!(service.record(command.workspace_id).unwrap().is_none());
        fs::write(
            workspace.root().join("file.txt"),
            b"changed after storage failure\n",
        )
        .unwrap();
        let receipt = service
            .commit(
                &f.core,
                &stage,
                workspace,
                &VolumeOperationOptions::default(),
            )
            .unwrap();
        assert_eq!(receipt.record.tree_digest, stage.record().tree_digest);
        assert_eq!(receipt.record.changed_path_count, 0);
        assert!(!receipt.duplicate);
    });
}

#[test]
fn inspection_after_core_restart_preserves_edits_without_recreating_execution_handle() {
    let mut f = Fixture::new();
    let root = f.with_workspace(|workspace| {
        let root = workspace.root().to_path_buf();
        fs::write(root.join("file.txt"), b"staged replacement\n").unwrap();
        let repo = git2::Repository::open(&root).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("file.txt")).unwrap();
        index.write().unwrap();
        fs::write(root.join("file.txt"), b"unstaged replacement\n").unwrap();
        fs::write(root.join("local.bin"), [0, 255, 17]).unwrap();
        fs::set_permissions(root.join("file.txt"), fs::Permissions::from_mode(0o700)).unwrap();
        assert!(codeswitch_workspace::reopen_baseline(&f.snapshot, &root).is_err());
        root
    });
    // All original volume/repository/execution borrows have ended. Reopen the
    // encrypted Store and supersede the core; no original source read is possible.
    let index_before = fs::read(root.join(".git/index")).unwrap();
    fs::remove_dir_all(f.directory.path().join("source")).unwrap();
    let database = f.database();
    f.store = Store::open(database, &KEY).unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    f.core = authority
        .begin_core("inspection-restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let receipt = f.with_inspection(|inspection| {
        let command = f.command("inspect-edits-after-restart");
        let stage = f.stage(&command, inspection);
        assert!(f.reserve(inspection.root()).is_err());
        WorkspaceObservationService::new(&f.store)
            .commit(
                &f.core,
                &stage,
                inspection,
                &VolumeOperationOptions::default(),
            )
            .unwrap()
    });
    let details = receipt.record.open(&f.blobs).unwrap();
    let paths = details.tree()["record"]["paths"].as_array().unwrap();
    let file = paths.iter().find(|p| p["path"] == "file.txt").unwrap();
    assert_eq!(file["staged"], "modified");
    assert_eq!(file["unstaged"], "modified");
    assert_eq!(file["working"]["executable"], true);
    assert!(paths
        .iter()
        .any(|p| p["path"] == "local.bin" && p["untracked"] == true));
    assert_eq!(
        fs::read(root.join("file.txt")).unwrap(),
        b"unstaged replacement\n"
    );
    assert_eq!(fs::read(root.join("local.bin")).unwrap(), [0, 255, 17]);
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);
    assert!(!receipt.record.execution_available);
    assert!(ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .runs
        .is_empty());
    assert!(WorkspaceLifecycleService::new(&f.store)
        .snapshot()
        .unwrap()
        .active
        .is_empty());
}

#[test]
fn inspection_requires_original_root_and_settled_preparation_identity() {
    let f = Fixture::new();
    let root = f.with_workspace(|workspace| workspace.root().to_path_buf());
    f.with_inspection(|inspection| {
        let stage = f.stage(&f.command("inspection-before-replacement"), inspection);
        fs::rename(&root, root.with_extension("original")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(WorkspaceObservationService::new(&f.store)
            .commit(
                &f.core,
                &stage,
                inspection,
                &VolumeOperationOptions::default()
            )
            .is_err());
    });
    assert!(WorkspaceObservationService::new(&f.store)
        .record(f.binding.workspace_id)
        .unwrap()
        .is_none());
}

#[test]
fn inspection_cannot_read_under_an_unreleased_writer_or_mutation_fence() {
    for writer in [true, false] {
        let f = Fixture::new();
        f.with_workspace(|_| ());
        f.with_inspection(|inspection| {
            if writer {
                f.reserve(inspection.root()).unwrap();
            } else {
                let lifecycle = WorkspaceLifecycleService::new(&f.store);
                let permit = lifecycle
                    .begin(
                        &f.core,
                        &LifecycleRequest {
                            command_id: "unresolved-native-mutation".into(),
                            expected_revision: lifecycle.snapshot().unwrap().revision,
                            target: LifecycleTarget::Workspace {
                                workspace_id: f.binding.workspace_id,
                            },
                            kind: LifecycleKind::Detach,
                            operation_digest: "e".repeat(64),
                        },
                    )
                    .unwrap();
                drop(permit);
            }
            // Reading the metadata handle has not waived either exclusion.
            // Remove the index so an accidental content read would also fail;
            // the returned denial must be the writer/lifecycle gate instead.
            fs::remove_file(inspection.root().join(".git/index")).unwrap();
            let result = WorkspaceObservationService::new(&f.store).prepare(
                &f.core,
                &f.command("denied-inspection"),
                inspection,
                &f.blobs,
                &VolumeOperationOptions::default(),
            );
            let error = match result {
                Err(error) => error,
                Ok(_) => panic!("unresolved scope was inspected"),
            };
            assert!(matches!(error, Error::Permission(_)), "{error:?}");
            assert!(WorkspaceObservationService::new(&f.store)
                .record(f.binding.workspace_id)
                .unwrap()
                .is_none());
        });
    }
}

#[test]
fn inspection_authenticates_baseline_metadata_before_publishing_dirty_facts() {
    let f = Fixture::new();
    f.with_workspace(|workspace| {
        fs::write(workspace.root().join("file.txt"), b"legitimate edit\n").unwrap();
        fs::write(workspace.root().join(".git/index"), b"corrupt index").unwrap();
    });
    f.with_inspection(|inspection| {
        assert!(WorkspaceObservationService::new(&f.store)
            .prepare(
                &f.core,
                &f.command("corrupt-inspection"),
                inspection,
                &f.blobs,
                &VolumeOperationOptions::default(),
            )
            .is_err());
        assert!(WorkspaceObservationService::new(&f.store)
            .record(f.binding.workspace_id)
            .unwrap()
            .is_none());
        assert!(!WorkspaceLifecycleService::new(&f.store)
            .snapshot()
            .unwrap()
            .active
            .is_empty());
        assert_eq!(
            fs::read(inspection.root().join(".git/index")).unwrap(),
            b"corrupt index"
        );
    });
}
