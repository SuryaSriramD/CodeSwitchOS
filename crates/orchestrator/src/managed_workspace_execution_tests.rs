//! Synthetic mount backend tests of actual storage/mount/repository services.
//! No APFS, Keychain or provider qualification is claimed by these fixtures.
use super::*;
use codeswitch_workspace::{
    capture, SnapshotLimits, VolumeLifecycleState, VolumeReconciliation, VolumeStatus,
};
use std::{os::fd::AsRawFd, sync::Arc};
use zeroize::Zeroizing;

#[derive(Default)]
struct BackendState {
    key_exists: bool,
    volume: Option<VolumeStatus>,
    mounted: bool,
    held: bool,
    verify_calls: usize,
}
#[derive(Clone, Default)]
struct SyntheticBackend(Arc<Mutex<BackendState>>);
impl WorkspaceKeyVault for SyntheticBackend {
    fn volume_key(
        &self,
        service: &str,
        _: &str,
        create: bool,
    ) -> std::result::Result<Zeroizing<[u8; 32]>, KeyVaultFailure> {
        assert_eq!(service, VOLUME_KEYCHAIN_SERVICE);
        let mut state = self.0.lock().unwrap();
        if create {
            state.key_exists = true;
        }
        if !state.key_exists {
            return Err(KeyVaultFailure::Missing);
        }
        Ok(Zeroizing::new([7; 32]))
    }
}
impl WorkspaceVolumeBackend for SyntheticBackend {
    fn inspect_slot(
        &self,
        _: &Path,
        _: Uuid,
    ) -> std::result::Result<VolumeSlot, VolumeBackendFailure> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .volume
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
        self.0.lock().unwrap().volume = Some(status.clone());
        Ok(status)
    }
    fn reconcile(
        &self,
        _: &Path,
        _: Uuid,
        _: &VolumeOperationOptions,
    ) -> std::result::Result<VolumeReconciliation, VolumeBackendFailure> {
        Ok(VolumeReconciliation {
            status: self.0.lock().unwrap().volume.clone().unwrap(),
            settled: true,
        })
    }
}
struct SyntheticMount {
    backend: SyntheticBackend,
    path: PathBuf,
    uuid: String,
}
impl SyntheticBackend {
    fn hold(&self, root: &Path, id: Uuid) -> Result<SyntheticMount> {
        let mut state = self.0.lock().unwrap();
        if state.held {
            return Err(Error::InvalidState(
                "Synthetic lifecycle handle already held".into(),
            ));
        }
        state.held = true;
        Ok(SyntheticMount {
            backend: self.clone(),
            path: root
                .join(id.to_string())
                .join("mounted")
                .canonicalize()
                .unwrap(),
            uuid: state.volume.as_ref().unwrap().volume_uuid.clone().unwrap(),
        })
    }
}
impl WorkspaceMountBackend for SyntheticBackend {
    type Mount = SyntheticMount;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        _: &[u8; 32],
        _: &VolumeOperationOptions,
    ) -> Result<Self::Mount> {
        {
            let mut state = self.0.lock().unwrap();
            state.mounted = true;
            state.volume.as_mut().unwrap().state = VolumeLifecycleState::Mounted;
        }
        self.hold(root, id)
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        _: &VolumeOperationOptions,
    ) -> Result<Option<Self::Mount>> {
        let mounted = self.0.lock().unwrap().mounted;
        if mounted {
            self.hold(root, id).map(Some)
        } else {
            Ok(None)
        }
    }
}
impl HeldWorkspaceMount for SyntheticMount {
    fn mount_path(&self) -> &Path {
        &self.path
    }
    fn volume_uuid(&self) -> &str {
        &self.uuid
    }
    fn verify(&self, _: &VolumeOperationOptions) -> Result<()> {
        let mut state = self.backend.0.lock().unwrap();
        state.verify_calls += 1;
        if !state.mounted
            || !state.held
            || state.volume.as_ref().and_then(|v| v.volume_uuid.as_deref())
                != Some(self.uuid.as_str())
        {
            return Err(Error::InvalidState(
                "Synthetic mount was replaced or disappeared".into(),
            ));
        }
        Ok(())
    }
    fn verify_local_identity(&self) -> Result<()> {
        let state = self.backend.0.lock().unwrap();
        if !state.mounted
            || !state.held
            || state.volume.as_ref().and_then(|v| v.volume_uuid.as_deref())
                != Some(self.uuid.as_str())
        {
            return Err(Error::InvalidState(
                "Synthetic mount was replaced or disappeared".into(),
            ));
        }
        Ok(())
    }
}
impl Drop for SyntheticMount {
    fn drop(&mut self) {
        self.backend.0.lock().unwrap().held = false;
    }
}
struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    session: crate::execution::CoreSession,
    root: PathBuf,
    backend: SyntheticBackend,
    volume: Uuid,
    enrollment_revision: u64,
    captured: Snapshot,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        fs::set_permissions(directory.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::open(directory.path().join("store.db"), &[13; 32]).unwrap();
        let session = crate::execution::ExecutionAuthority::new(&store)
            .begin_core("fixture-core", 0)
            .unwrap()
            .session;
        let root = directory.path().join("private");
        let backend = SyntheticBackend::default();
        let volume = Uuid::new_v4();
        let enrollment =
            WorkspaceStorageService::with_backends(&store, &root, backend.clone(), backend.clone())
                .unwrap()
                .execute(
                    &session,
                    &WorkspaceStorageCommand {
                        command_id: Uuid::new_v4().to_string(),
                        expected_revision: 0,
                        actor: Actor::User,
                        operation: WorkspaceStorageOperation::Provision {
                            volume_id: volume,
                            size_mib: 256,
                        },
                    },
                    &VolumeOperationOptions::default(),
                )
                .unwrap();
        let source = directory.path().join("source");
        git2::Repository::init(&source).unwrap();
        fs::write(source.join("fixture.txt"), "immutable selected baseline\n").unwrap();
        let captured =
            capture(&source, &["fixture.txt".into()], SnapshotLimits::default()).unwrap();
        Self {
            _directory: directory,
            store,
            session,
            root,
            backend,
            volume,
            enrollment_revision: enrollment.revision,
            captured,
        }
    }
    fn service(&self) -> ManagedWorkspaceService<'_, SyntheticBackend, SyntheticBackend> {
        ManagedWorkspaceService::with_backends(
            &self.store,
            &self.root,
            self.backend.clone(),
            self.backend.clone(),
        )
        .unwrap()
    }
    fn mounted(&self) -> ManagedVolume<'_, SyntheticMount> {
        self.service()
            .mount(
                &self.session,
                &MountCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    actor: Actor::User,
                    volume_id: self.volume,
                    enrollment_revision: self.enrollment_revision,
                    operation: MountOperation::Unlock,
                },
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .volume
            .unwrap()
    }
    fn binding(&self) -> WorkspaceBinding {
        WorkspaceBinding {
            workspace_id: Uuid::new_v4(),
            project_id: Uuid::new_v4().to_string(),
            assignment_id: Some(Uuid::new_v4().to_string()),
            kind: WorkspaceKind::Worker,
        }
    }
    fn prepare<'m>(
        &self,
        volume: &'m ManagedVolume<'m, SyntheticMount>,
        binding: &WorkspaceBinding,
    ) -> PreparedWorkspace<'m, SyntheticMount> {
        volume
            .prepare(
                &self.session,
                &PrepareWorkspaceCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: 0,
                    actor: Actor::User,
                    binding: binding.clone(),
                    operation: PrepareOperation::Create,
                },
                &self.captured,
                &VolumeOperationOptions::default(),
            )
            .unwrap()
            .workspace
            .unwrap()
    }
}
fn options() -> VolumeOperationOptions {
    VolumeOperationOptions::default()
}

#[test]
fn live_binding_preserves_volume_lease_metadata_and_borrowed_directory_descriptor() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let mount = assert_managed_original(
        &f.store,
        &mount_key(f.volume),
        InventoryOwnership {
            application: true,
            projects: vec![],
        },
    );
    let repository = assert_managed_original(
        &f.store,
        &repository_key(binding.workspace_id),
        InventoryOwnership::project(&binding.project_id),
    );
    assert_ne!(mount, repository);
    let inventory = f
        .store
        .project_deletion_inventory(&binding.project_id)
        .unwrap();
    for (identity, shared) in [
        (repository_key(binding.workspace_id), false),
        (format!("workspace.storage.volume.v1:{}", f.volume), true),
    ] {
        let resource = inventory
            .resources
            .iter()
            .find(|r| r.resource.identity == identity)
            .unwrap();
        assert_eq!(
            resource.resource.kind,
            InventoryResourceKind::ManagedResource
        );
        assert_eq!(resource.resource.bytes, None);
        assert!(resource
            .referenced_by_projects
            .contains(&binding.project_id));
        if shared {
            assert!(resource.referenced_by_application);
        }
        assert!(!resource.physical_state_verified);
    }
    {
        let execution = prepared.execution_binding(&binding, &options()).unwrap();
        execution.verify(&options()).unwrap();
        assert_eq!(execution.binding(), &binding);
        assert_eq!(execution.volume_id(), f.volume);
        assert_eq!(execution.volume_uuid(), prepared.snapshot().volume_uuid);
        assert_eq!(execution.snapshot_id(), prepared.snapshot().snapshot_id);
        assert_eq!(
            execution.capture_digest(),
            prepared.snapshot().capture_digest
        );
        assert_eq!(execution.root(), prepared.root());
        assert_eq!(
            execution.root_identity(),
            prepared.snapshot().root_identity.as_ref().unwrap()
        );
        assert!(execution.belongs_to_store(&f.store));
        let other = Store::open(f._directory.path().join("store.db"), &[13; 32]).unwrap();
        assert!(!execution.belongs_to_store(&other));
        let borrowed = execution.directory_fd();
        let descriptor = borrowed.try_clone_to_owned().unwrap();
        let metadata = File::from(descriptor).metadata().unwrap();
        assert!(metadata.is_dir());
        assert_eq!(metadata.dev(), execution.device());
        assert_eq!(
            directory_identity(&metadata).unwrap(),
            *execution.root_identity()
        );
        assert_ne!(borrowed.as_raw_fd(), -1);
        let guards = execution.projection_guards();
        assert_eq!(guards.len(), 3);
        assert_eq!(guards[0].expected_revision, f.enrollment_revision);
        assert_eq!(guards[2].expected_revision, prepared.snapshot().revision);
        assert!(f.backend.0.lock().unwrap().held);
    }
    assert!(f.backend.0.lock().unwrap().held);
    drop(prepared);
    assert!(f.backend.0.lock().unwrap().held);
    drop(volume);
    assert!(!f.backend.0.lock().unwrap().held);
}

#[test]
fn project_assignment_workspace_and_kind_must_match_the_prepared_binding() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    for variant in 0..4 {
        let mut wrong = binding.clone();
        match variant {
            0 => wrong.project_id = Uuid::new_v4().to_string(),
            1 => wrong.assignment_id = Some(Uuid::new_v4().to_string()),
            2 => wrong.workspace_id = Uuid::new_v4(),
            _ => {
                wrong.kind = WorkspaceKind::Integration;
                wrong.assignment_id = None;
            }
        }
        assert!(prepared.execution_binding(&wrong, &options()).is_err());
    }
    assert!(prepared.execution_binding(&binding, &options()).is_ok());
}

#[test]
fn repository_recovery_revision_fences_old_live_binding_and_its_transaction_guards() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let execution = prepared.execution_binding(&binding, &options()).unwrap();
    let guards = execution.projection_guards();
    let recovered = volume
        .prepare(
            &f.session,
            &PrepareWorkspaceCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: prepared.snapshot().revision,
                actor: Actor::User,
                binding: binding.clone(),
                operation: PrepareOperation::Recover,
            },
            &f.captured,
            &options(),
        )
        .unwrap()
        .workspace
        .unwrap();
    assert!(execution.verify(&options()).is_err());
    assert!(prepared.execution_binding(&binding, &options()).is_err());
    assert!(recovered.execution_binding(&binding, &options()).is_ok());
    assert!(matches!(
        f.store.commit_guarded(
            "synthetic.admission",
            0,
            "guarded-dispatch",
            &serde_json::json!({}),
            &[],
            &guards
        ),
        Err(codeswitch_storage::Error::GuardConflict { .. })
    ));
    assert!(f
        .store
        .load_projection("synthetic.admission")
        .unwrap()
        .is_none());
}

#[test]
fn enrollment_recovery_fences_old_binding_even_when_mount_identity_is_unchanged() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let execution = prepared.execution_binding(&binding, &options()).unwrap();
    let next = WorkspaceStorageService::with_backends(
        &f.store,
        &f.root,
        f.backend.clone(),
        f.backend.clone(),
    )
    .unwrap()
    .execute(
        &f.session,
        &WorkspaceStorageCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: f.enrollment_revision,
            actor: Actor::User,
            operation: WorkspaceStorageOperation::Recover {
                volume_id: f.volume,
            },
        },
        &options(),
    )
    .unwrap();
    assert!(next.revision > f.enrollment_revision);
    assert!(execution.verify(&options()).is_err());
    assert!(matches!(
        f.store.commit_guarded(
            "synthetic.admission",
            0,
            "guarded-dispatch",
            &serde_json::json!({}),
            &[],
            &execution.projection_guards()
        ),
        Err(codeswitch_storage::Error::GuardConflict { .. })
    ));
}

#[test]
fn interrupted_mount_recovery_fences_old_binding_without_recreating_a_lifecycle_handle() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let execution = prepared.execution_binding(&binding, &options()).unwrap();
    assert!(f
        .service()
        .mount(
            &f.session,
            &MountCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: volume.snapshot.revision,
                actor: Actor::User,
                volume_id: f.volume,
                enrollment_revision: f.enrollment_revision,
                operation: MountOperation::Recover
            },
            &options()
        )
        .is_err());
    assert!(execution.verify(&options()).is_err());
    assert!(matches!(
        f.store.commit_guarded(
            "synthetic.admission",
            0,
            "guarded-dispatch",
            &serde_json::json!({}),
            &[],
            &execution.projection_guards()
        ),
        Err(codeswitch_storage::Error::GuardConflict { .. })
    ));
    assert!(f.backend.0.lock().unwrap().held);
}

#[test]
fn replaced_directory_and_disappeared_backend_reject_a_held_execution_binding() {
    for replace_directory in [false, true] {
        let f = Fixture::new();
        let volume = f.mounted();
        let binding = f.binding();
        let prepared = f.prepare(&volume, &binding);
        let execution = prepared.execution_binding(&binding, &options()).unwrap();
        if replace_directory {
            fs::rename(prepared.root(), prepared.root().with_extension("replaced")).unwrap();
            fs::create_dir(prepared.root()).unwrap();
            fs::set_permissions(prepared.root(), fs::Permissions::from_mode(0o700)).unwrap();
        } else {
            f.backend.0.lock().unwrap().mounted = false;
        }
        assert!(execution.verify(&options()).is_err());
        assert!(prepared.execution_binding(&binding, &options()).is_err());
    }
}

#[test]
fn descriptor_identity_verification_does_not_claim_edited_tree_recovery_is_implemented() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let execution = prepared.execution_binding(&binding, &options()).unwrap();
    fs::write(
        prepared.root().join("fixture.txt"),
        "admitted worker edits\n",
    )
    .unwrap();
    execution.verify(&options()).unwrap();
    assert!(volume
        .prepare(
            &f.session,
            &PrepareWorkspaceCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: prepared.snapshot().revision,
                actor: Actor::User,
                binding,
                operation: PrepareOperation::Recover
            },
            &f.captured,
            &options()
        )
        .is_err());
}

#[test]
fn scope_verification_matches_the_actual_reserved_writer_and_rejects_other_store_and_scope() {
    use crate::execution::*;
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let execution = prepared.execution_binding(&binding, &options()).unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    let core = f.session.clone();
    let run_id = Uuid::new_v4();
    let snapshot = authority
        .execute(
            &core,
            &ExecutionCommand {
                command_id: "fixture-reserve-writer".into(),
                expected_revision: 1,
                operation: ExecutionOperation::ReserveWriter {
                    run_id,
                    root: prepared.root().into(),
                    bindings: RunBindings {
                        assignment_id: Uuid::parse_str(binding.assignment_id.as_ref().unwrap())
                            .unwrap(),
                        assignment_generation: 1,
                        connection: ConnectionBinding {
                            id: Uuid::new_v4(),
                            generation: 1,
                            provider: codeswitch_providers::ProviderKind::Codex,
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
        )
        .unwrap()
        .snapshot;
    let scope = &snapshot.runs[&run_id].lease.scope;
    assert_eq!(
        execution
            .verify_scope(&f.store, &binding, scope, &options())
            .unwrap(),
        execution.projection_guards()
    );
    let another_store = Store::open(f._directory.path().join("store.db"), &[13; 32]).unwrap();
    assert!(execution
        .verify_scope(&another_store, &binding, scope, &options())
        .is_err());
    let mut wrong_binding = binding.clone();
    wrong_binding.project_id = Uuid::new_v4().to_string();
    assert!(execution
        .verify_scope(&f.store, &wrong_binding, scope, &options())
        .is_err());
    let mut wrong_scope = scope.clone();
    wrong_scope.ancestors.pop();
    assert!(execution
        .verify_scope(&f.store, &binding, &wrong_scope, &options())
        .is_err());
    wrong_scope = scope.clone();
    wrong_scope.identity.inode += 1;
    assert!(execution
        .verify_scope(&f.store, &binding, &wrong_scope, &options())
        .is_err());
    wrong_scope = PhysicalScope::observe(&f.root).unwrap();
    assert!(execution
        .verify_scope(&f.store, &binding, &wrong_scope, &options())
        .is_err());
}

#[test]
fn shared_cancellation_and_invalid_helper_limits_prevent_further_mount_verification() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let bounded = options();
    let execution = prepared.execution_binding(&binding, &bounded).unwrap();
    let cloned = bounded.clone();
    let count = f.backend.0.lock().unwrap().verify_calls;
    cloned.cancellation.cancel();
    assert!(execution.verify(&bounded).is_err());
    let mut invalid = options();
    invalid.timeout = std::time::Duration::ZERO;
    assert!(execution.verify(&invalid).is_err());
    assert_eq!(f.backend.0.lock().unwrap().verify_calls, count);
}

/// Synthetic managed volume plus real capture archive registration, never APFS provenance.
fn register_archived_fixture<'a>(
    f: &'a Fixture,
    prepared: &'a PreparedWorkspace<'_, SyntheticMount>,
) {
    use crate::capture_archive::{CaptureArchiveService, CaptureRequest};
    use codeswitch_storage::BlobStore;
    let service = CaptureArchiveService::new(&f.store);
    let project = Uuid::parse_str(&prepared.snapshot().binding.project_id).unwrap();
    let request = CaptureRequest {
        command_id: Uuid::new_v4().to_string(),
        expected_project_id: project,
        expected_selection_revision: 0,
        selected_paths: vec!["fixture.txt".into()],
        limits: SnapshotLimits::default(),
    };
    let blobs = BlobStore::open(f._directory.path().join("blobs"), &[13; 32]).unwrap();
    let published = service
        .prepare(&f.session, &request)
        .unwrap()
        .publish(&blobs)
        .unwrap();
    let record = service.commit(&f.session, &published).unwrap().capture;
    let managed = prepared
        .execution_binding(&prepared.snapshot().binding, &options())
        .unwrap();
    let lifecycle = crate::workspace_lifecycle::WorkspaceLifecycleService::new(&f.store);
    let state = lifecycle
        .register_allocation(
            &f.session,
            &Uuid::new_v4().to_string(),
            lifecycle.snapshot().unwrap().revision,
            record.capture_id,
            &managed,
            &options(),
        )
        .unwrap();
    assert_eq!(
        state.allocations[&prepared.snapshot().binding.workspace_id]
            .volume_scope
            .canonical_path,
        managed.volume_root()
    );
}
fn archived_binding(f: &Fixture) -> WorkspaceBinding {
    let service = crate::service::CoordinatorService::new(
        Store::open(f._directory.path().join("store.db"), &[13; 32]).unwrap(),
    );
    let state = service
        .execute(crate::Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            operation: crate::Operation::CreateProject {
                name: "Synthetic archived workspace".into(),
                root_path: f.captured.source_root().to_string_lossy().into_owned(),
            },
        })
        .unwrap();
    WorkspaceBinding {
        project_id: state.project.unwrap().id,
        ..f.binding()
    }
}
fn reserve_fixture(f: &Fixture, root: &Path) -> crate::execution::ExecutionReceipt {
    use crate::execution::*;
    let authority = ExecutionAuthority::new(&f.store);
    authority
        .execute(
            &f.session,
            &ExecutionCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation: ExecutionOperation::ReserveWriter {
                    run_id: Uuid::new_v4(),
                    root: root.into(),
                    bindings: RunBindings {
                        assignment_id: Uuid::new_v4(),
                        assignment_generation: 1,
                        connection: ConnectionBinding {
                            id: Uuid::new_v4(),
                            generation: 1,
                            provider: codeswitch_providers::ProviderKind::Codex,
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
        )
        .unwrap()
}
#[test]
fn archive_bound_allocation_uses_whole_volume_scope_and_allows_only_disjoint_lifecycle() {
    use crate::workspace_lifecycle::*;
    let f = Fixture::new();
    let binding = archived_binding(&f);
    let volume = f.mounted();
    let prepared = f.prepare(&volume, &binding);
    register_archived_fixture(&f, &prepared);
    let cache = volume.root.path.join("cache");
    fs::create_dir(&cache).unwrap();
    reserve_fixture(&f, &cache);
    let lifecycle = WorkspaceLifecycleService::new(&f.store);
    let state = lifecycle.snapshot().unwrap();
    let mount = LifecycleRequest {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: state.revision,
        target: LifecycleTarget::Volume {
            volume_id: f.volume,
        },
        kind: LifecycleKind::Mount,
        operation_digest: "d".repeat(64),
    };
    assert!(lifecycle.begin(&f.session, &mount).is_err());
    let prepare = LifecycleRequest {
        command_id: Uuid::new_v4().to_string(),
        target: LifecycleTarget::Workspace {
            workspace_id: binding.workspace_id,
        },
        kind: LifecycleKind::Prepare,
        ..mount
    };
    let permit = lifecycle.begin(&f.session, &prepare).unwrap();
    assert!(crate::workspace_lifecycle::writer_guard(
        &f.store,
        &crate::execution::PhysicalScope::observe(prepared.root()).unwrap()
    )
    .is_err());
    assert!(crate::workspace_lifecycle::writer_guard(
        &f.store,
        &crate::execution::PhysicalScope::observe(&cache).unwrap()
    )
    .is_ok());
    drop(permit);
}
#[test]
fn production_lifecycle_entrypoints_reject_a_prepared_unadmitted_writer() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let receipt = reserve_fixture(&f, prepared.root());
    assert!(receipt
        .snapshot
        .runs
        .values()
        .next()
        .unwrap()
        .actions
        .is_empty());
    let current = prepared.snapshot();
    assert!(volume
        .prepare(
            &f.session,
            &PrepareWorkspaceCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: current.revision,
                actor: Actor::User,
                binding,
                operation: PrepareOperation::Recover
            },
            &f.captured,
            &options()
        )
        .is_err());
    let service = f.service();
    let mount = service.snapshot(f.volume).unwrap().unwrap();
    assert!(service
        .mount(
            &f.session,
            &MountCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: mount.revision,
                actor: Actor::User,
                volume_id: f.volume,
                enrollment_revision: f.enrollment_revision,
                operation: MountOperation::Recover
            },
            &options()
        )
        .is_err());
    assert!(WorkspaceStorageService::with_backends(
        &f.store,
        &f.root,
        f.backend.clone(),
        f.backend.clone()
    )
    .unwrap()
    .execute(
        &f.session,
        &WorkspaceStorageCommand {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: f.enrollment_revision,
            actor: Actor::User,
            operation: WorkspaceStorageOperation::Recover {
                volume_id: f.volume
            }
        },
        &options()
    )
    .is_err());
    assert_eq!(prepared.snapshot().revision, current.revision);
}

#[test]
fn pre_lifecycle_mount_intent_cannot_be_unfenced_by_an_observed_mount() {
    use crate::workspace_lifecycle::*;
    let f = Fixture::new();
    let service = f.service();
    let command = MountCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: 0,
        actor: Actor::User,
        volume_id: f.volume,
        enrollment_revision: f.enrollment_revision,
        operation: MountOperation::Unlock,
    };
    // Deliberately invoke the private primitive to reconstruct a pre-migration
    // database. Production calls can only use the current-core fenced wrapper.
    f.backend.0.lock().unwrap().held = true;
    assert!(service.mount_unfenced(&command, &options(), false).is_err());
    f.backend.0.lock().unwrap().held = false;
    let before = service.snapshot(f.volume).unwrap().unwrap();
    assert_eq!(before.phase, MountPhase::Intent);
    let recovery = MountCommand {
        command_id: Uuid::new_v4().to_string(),
        expected_revision: before.revision,
        operation: MountOperation::Recover,
        ..command
    };
    let observed = service.mount(&f.session, &recovery, &options()).unwrap();
    assert!(observed.volume.is_some());
    let lifecycle = WorkspaceLifecycleService::new(&f.store);
    let state = lifecycle.snapshot().unwrap();
    assert_eq!(state.active.len(), 1);
    let record = lifecycle
        .operation(*state.active.keys().next().unwrap())
        .unwrap()
        .unwrap();
    assert!(record.requires_quiescence);
    assert_eq!(record.phase, LifecyclePhase::Uncertain);
    let root = observed.volume.unwrap();
    assert!(crate::workspace_lifecycle::writer_guard(
        &f.store,
        &crate::execution::PhysicalScope::observe(&root.root.path).unwrap()
    )
    .is_err());
}

#[test]
fn preflight_requires_exact_handle_and_rechecks_records_without_native_helpers() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let first = prepared.execution_binding(&binding, &options()).unwrap();
    let second = prepared.execution_binding(&binding, &options()).unwrap();
    let scope = crate::execution::PhysicalScope::observe(prepared.root()).unwrap();
    let observed = first.preflight(&options()).unwrap();
    let calls = f.backend.0.lock().unwrap().verify_calls;
    {
        let _gate = f.store.dispatch_guard().unwrap();
        first
            .verify_scope_current(&observed, &f.store, &binding, &scope, &options())
            .unwrap();
        assert!(second
            .verify_scope_current(&observed, &f.store, &binding, &scope, &options())
            .is_err());
    }
    assert_eq!(f.backend.0.lock().unwrap().verify_calls, calls);
    volume
        .prepare(
            &f.session,
            &PrepareWorkspaceCommand {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: prepared.snapshot().revision,
                actor: Actor::User,
                binding: binding.clone(),
                operation: PrepareOperation::Recover,
            },
            &f.captured,
            &options(),
        )
        .unwrap();
    let calls = f.backend.0.lock().unwrap().verify_calls;
    let _gate = f.store.dispatch_guard().unwrap();
    assert!(first
        .verify_scope_current(&observed, &f.store, &binding, &scope, &options())
        .is_err());
    assert_eq!(f.backend.0.lock().unwrap().verify_calls, calls);
}

#[test]
fn local_check_rejects_directory_replacement_after_successful_native_preflight() {
    let f = Fixture::new();
    let volume = f.mounted();
    let binding = f.binding();
    let prepared = f.prepare(&volume, &binding);
    let managed = prepared.execution_binding(&binding, &options()).unwrap();
    let scope = crate::execution::PhysicalScope::observe(prepared.root()).unwrap();
    let observed = managed.preflight(&options()).unwrap();
    let calls = f.backend.0.lock().unwrap().verify_calls;
    let moved = prepared.root().with_extension("original");
    fs::rename(prepared.root(), &moved).unwrap();
    fs::create_dir(prepared.root()).unwrap();
    fs::set_permissions(prepared.root(), fs::Permissions::from_mode(0o700)).unwrap();
    let _gate = f.store.dispatch_guard().unwrap();
    assert!(managed
        .verify_scope_current(&observed, &f.store, &binding, &scope, &options())
        .is_err());
    assert_eq!(f.backend.0.lock().unwrap().verify_calls, calls);
    assert!(moved.join("fixture.txt").exists());
}

#[test]
fn source_control_catalog_uses_registered_managed_allocation_and_keeps_original_independent() {
    use crate::source_control::ScmScope;
    let f = Fixture::new();
    let binding = archived_binding(&f);
    let volume = f.mounted();
    let prepared = f.prepare(&volume, &binding);
    register_archived_fixture(&f, &prepared);
    reserve_fixture(&f, prepared.root());
    let service = crate::service::CoordinatorService::new(
        Store::open(f._directory.path().join("store.db"), &[13; 32]).unwrap(),
    );
    let scope = ScmScope {
        expected_project_id: binding.project_id.parse().unwrap(),
        expected_project_revision: service.snapshot().unwrap().revision,
        repository_id: "original".into(),
    };
    let original = service.source_control_status(&f.session, &scope).unwrap();
    assert!(
        original.writable,
        "Independent agent metadata must not lock the user's original"
    );
    let managed = original
        .git
        .working_copies
        .iter()
        .find(|copy| copy.kind == "agent")
        .unwrap();
    assert!(!managed.writable);
    assert_eq!(Path::new(&managed.path), prepared.root());
    let agent = service
        .source_control_status(
            &f.session,
            &ScmScope {
                repository_id: managed.id.clone(),
                ..scope
            },
        )
        .unwrap();
    assert!(!agent.writable);
    assert_eq!(Path::new(&agent.git.root_path), prepared.root());
}

fn assert_managed_original(store: &Store, key: &str, owner: InventoryOwnership) -> String {
    let current = store.authenticated_latest_projection(key).unwrap().unwrap();
    assert_eq!(current.ownership, owner);
    let original = store
        .load_command_evidence(key, &current.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(original.projection, current.projection);
    assert_eq!(original.events.len(), 1);
    assert_eq!(
        store.event_ownership(original.events[0].sequence).unwrap(),
        Some(owner)
    );
    current.command_id
}

#[test]
fn legacy_mount_original_is_not_rewritten_or_adopted_by_receipt_read() {
    let f = Fixture::new();
    let volume = f.mounted();
    let legacy = Store::open(f._directory.path().join("legacy.db"), &[13; 32]).unwrap();
    let command = "legacy-mount-receipt";
    let mut snapshot = volume.snapshot.clone();
    snapshot.revision = 1;
    let state = Record {
        snapshot,
        digest: "a".repeat(64),
        active_command: None,
    };
    let key = mount_key(f.volume);
    legacy.commit_guarded(&key, 0, command, &serde_json::to_value(&state).unwrap(),
        &[NewEvent::new("application:managed-workspaces", "workspace.mount.observed",
            serde_json::json!({"workspaceRecord":key,"revision":state.snapshot.revision,"executionEligible":false}))], &[]).unwrap();
    let before = legacy
        .load_command_evidence(&key, command)
        .unwrap()
        .unwrap();
    let inventory = legacy
        .project_deletion_inventory(&Uuid::new_v4().to_string())
        .unwrap();
    let receipt = load_receipt::<MountSnapshot>(&legacy, &key, command, &state.digest)
        .unwrap()
        .unwrap();
    assert_eq!(receipt.snapshot, state.snapshot);
    assert_eq!(
        legacy
            .load_command_evidence(&key, command)
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(
        legacy
            .project_deletion_inventory(&inventory.project_id)
            .unwrap(),
        inventory
    );
    assert!(matches!(
        legacy.authenticated_command_projection(&key, command),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
}
