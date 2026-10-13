//! Trusted mounted-volume lifetime and snapshot-bound independent repository provisioning.
//! Readiness records are observations, never writer leases or permission to run a provider.

use crate::{service::CoordinatorService, workspace_storage::*, Actor, Error, Result};
use codeswitch_storage::{
    CommitInventory, InventoryAttribution, InventoryOwnership, InventoryResource,
    InventoryResourceKind, NewEvent, ProjectionGuard, Store,
};
use codeswitch_workspace::{
    materialize, reopen_baseline, ManagedRepository, MountedVolume, Snapshot,
    VolumeOperationOptions, WorkspaceVolume,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    os::fd::{AsFd, BorrowedFd},
    os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;

static OPERATIONS: Mutex<()> = Mutex::new(());

#[path = "validation_workspace.rs"]
pub mod validation;

#[path = "artifact_consumption.rs"]
pub mod consumption;

#[path = "integration_workspace.rs"]
pub mod integration;

#[path = "retained_repository_preparation.rs"]
mod preparation;

#[path = "managed_workspace_detach.rs"]
mod detach;
pub use detach::{
    managed_detach_receipt, DetachWorkspaceCommand, DetachableWorkspaceMount,
    DetachedMountEvidence, ManagedDetachPhase, ManagedDetachReceipt, ManagedDetachRecord,
};

#[path = "workspace_inspection.rs"]
mod inspection;
pub(crate) use inspection::{observation_preflight, verify_observation_scope_current};
pub use inspection::{ManagedWorkspaceInspection, WorkspaceObservationAccess};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MountOperation {
    Unlock,
    Recover,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub actor: Actor,
    pub volume_id: Uuid,
    pub enrollment_revision: u64,
    pub operation: MountOperation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MountPhase {
    Intent,
    ObservedMounted,
    ObservedDetached,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MountSnapshot {
    pub revision: u64,
    pub volume_id: Uuid,
    pub enrollment_revision: u64,
    pub app_owned_root: PathBuf,
    pub phase: MountPhase,
    pub volume_uuid: Option<String>,
    pub mount_path: Option<PathBuf>,
    pub execution_eligible: bool,
}

/// Trusted backend implementations only. The returned mount owns its lifecycle lease until drop.
/// A production implementation must not detach on drop or accept an arbitrary device identifier.
pub trait WorkspaceMountBackend: Send + Sync {
    type Mount: HeldWorkspaceMount;
    fn unlock(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> Result<Self::Mount>;
    /// Observe/reconcile only; None proves detached. Never reissue attach after an uncertain effect.
    fn observe(
        &self,
        app_root: &Path,
        volume_id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<Option<Self::Mount>>;
}
pub trait HeldWorkspaceMount {
    fn mount_path(&self) -> &Path;
    fn volume_uuid(&self) -> &str;
    fn verify(&self, options: &VolumeOperationOptions) -> Result<()>;
    /// Local held-identity checks only. Never invoke a native helper or acquire
    /// the dispatch gate here; callers use this immediately before guarded IO.
    fn verify_local_identity(&self) -> Result<()>;
}
pub struct ApfsWorkspaceMountBackend;
impl WorkspaceMountBackend for ApfsWorkspaceMountBackend {
    type Mount = MountedVolume;
    fn unlock(
        &self,
        root: &Path,
        id: Uuid,
        key: &[u8; 32],
        options: &VolumeOperationOptions,
    ) -> Result<Self::Mount> {
        WorkspaceVolume::open_with_options(root, id, options)
            .map_err(workspace_error)?
            .attach_with_options(key, options)
            .map_err(workspace_error)
    }
    fn observe(
        &self,
        root: &Path,
        id: Uuid,
        options: &VolumeOperationOptions,
    ) -> Result<Option<Self::Mount>> {
        let report =
            WorkspaceVolume::reconcile_with_options(root, id, options).map_err(workspace_error)?;
        if !report.settled {
            return Err(Error::InvalidState(
                "Workspace mount requires lifecycle recovery".into(),
            ));
        }
        WorkspaceVolume::open_with_options(root, id, options)
            .map_err(workspace_error)?
            .reclaim_mounted_with_options(options)
            .map_err(workspace_error)
    }
}
impl HeldWorkspaceMount for MountedVolume {
    fn mount_path(&self) -> &Path {
        self.mount_path()
    }
    fn volume_uuid(&self) -> &str {
        self.volume_uuid()
    }
    fn verify(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.verify_with_options(options).map_err(workspace_error)
    }
    fn verify_local_identity(&self) -> Result<()> {
        MountedVolume::verify_local_identity(self).map_err(workspace_error)
    }
}

/// The host holds its cross-process application lock. Current-core lifecycle admission
/// durably excludes every unreleased overlapping writer before mounting/reclaiming.
/// Mounting itself grants no writer authority.
/// Root configuration and injected backends are Rust-owned; never pass renderer-selected roots.
pub struct ManagedWorkspaceService<'a, K = MacWorkspaceKeyVault, B = ApfsWorkspaceMountBackend> {
    store: &'a Store,
    storage: WorkspaceStorageService<'a, K>,
    backend: B,
}
impl CoordinatorService {
    pub fn managed_workspaces(
        &self,
        root: impl AsRef<Path>,
    ) -> Result<ManagedWorkspaceService<'_>> {
        ManagedWorkspaceService::with_backends(
            &self.store,
            root,
            MacWorkspaceKeyVault,
            ApfsWorkspaceMountBackend,
        )
    }
}
impl<'a, K: WorkspaceKeyVault, B: WorkspaceMountBackend> ManagedWorkspaceService<'a, K, B> {
    pub fn with_backends(
        store: &'a Store,
        root: impl AsRef<Path>,
        keys: K,
        backend: B,
    ) -> Result<Self> {
        Ok(Self {
            store,
            storage: WorkspaceStorageService::with_backends(
                store,
                root,
                keys,
                ApfsWorkspaceVolumeBackend,
            )?,
            backend,
        })
    }
    pub fn snapshot(&self, id: Uuid) -> Result<Option<MountSnapshot>> {
        self.load_mount(id)
            .map(|state| state.map(|state| state.snapshot))
    }
    pub fn mount(
        &self,
        session: &crate::execution::CoreSession,
        command: &MountCommand,
        options: &VolumeOperationOptions,
    ) -> Result<MountResult<'a, B::Mount>> {
        validate(
            &command.command_id,
            command.expected_revision,
            &command.actor,
        )?;
        validate_options(options)?;
        let _operation_lock = OPERATIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let command_digest = digest(&(self.storage.app_root(), command))?;
        if load_receipt::<MountSnapshot>(
            self.store,
            &mount_key(command.volume_id),
            &command.command_id,
            &command_digest,
        )?
        .is_none()
        {
            check_revision(
                command.expected_revision,
                self.snapshot(command.volume_id)?
                    .map_or(0, |state| state.revision),
            )?;
        }
        let kind = if command.operation == MountOperation::Recover {
            crate::workspace_lifecycle::LifecycleKind::RecoverMount
        } else {
            crate::workspace_lifecycle::LifecycleKind::Mount
        };
        let permit = crate::workspace_lifecycle::service_permit_for_command_with_target(
            self.store,
            session,
            crate::workspace_lifecycle::LifecycleTarget::Volume {
                volume_id: command.volume_id,
            },
            kind,
            &command.command_id,
            &(self.storage.app_root(), command),
            self.snapshot(command.volume_id)?
                .is_some_and(|record| record.phase == MountPhase::Intent),
            &crate::workspace_lifecycle::ServiceTargetContext {
                volume_id: command.volume_id,
                volume_uuid: self
                    .snapshot(command.volume_id)?
                    .and_then(|state| state.volume_uuid),
                app_root: self.storage.app_root().to_owned(),
            },
        )?;
        permit.perform(|observation_only| {
            let result = self.mount_unfenced(command, options, observation_only)?;
            let evidence = digest(&result.snapshot)?;
            Ok((result, true, evidence))
        })
    }

    fn mount_unfenced(
        &self,
        command: &MountCommand,
        options: &VolumeOperationOptions,
        observation_only: bool,
    ) -> Result<MountResult<'a, B::Mount>> {
        validate(
            &command.command_id,
            command.expected_revision,
            &command.actor,
        )?;
        validate_options(options)?;
        let root = self.storage.app_root();
        let key = mount_key(command.volume_id);
        let digest = digest(&(root, command))?;
        let mut current = self.load_mount(command.volume_id)?;
        let receipt =
            load_receipt::<MountSnapshot>(self.store, &key, &command.command_id, &digest)?;
        if let Some(receipt) = receipt {
            if current
                .as_ref()
                .is_none_or(|current| current.snapshot != receipt.snapshot)
            {
                return Err(Error::InvalidState(
                    "This mount receipt was superseded; use current state".into(),
                ));
            }
            let (enrollment, _) = self
                .storage
                .existing_verified_key(command.volume_id, command.enrollment_revision)?;
            // Receipts cannot recreate live handles. Re-observe exact identity without attach or key enrollment.
            let mount = self.backend.observe(root, command.volume_id, options)?;
            return self.mount_result(receipt.snapshot, enrollment, mount, options);
        }
        let admitted = load_receipt::<MountSnapshot>(
            self.store,
            &key,
            &intent_id(&command.command_id),
            &digest,
        )?
        .is_some();
        let mut state = if admitted {
            let state = current
                .take()
                .ok_or_else(|| Error::Persistence("Mount intent lost its projection".into()))?;
            if state.active_command.as_deref() != Some(&command.command_id)
                || state.digest != digest
            {
                return Err(Error::InvalidState(
                    "Interrupted mount was superseded".into(),
                ));
            }
            state
        } else {
            check_revision(
                command.expected_revision,
                current.as_ref().map_or(0, |state| state.snapshot.revision),
            )?;
            if command.operation == MountOperation::Unlock
                && current
                    .as_ref()
                    .is_some_and(|state| state.snapshot.phase == MountPhase::Intent)
            {
                return Err(Error::InvalidState(
                    "Recover the uncertain mount before another unlock".into(),
                ));
            }
            if command.operation == MountOperation::Recover && current.is_none() {
                return Err(Error::InvalidState(
                    "No mount intent exists to recover".into(),
                ));
            }
            let snapshot = MountSnapshot {
                revision: command.expected_revision,
                volume_id: command.volume_id,
                enrollment_revision: command.enrollment_revision,
                app_owned_root: root.into(),
                phase: MountPhase::Intent,
                volume_uuid: current
                    .as_ref()
                    .and_then(|state| state.snapshot.volume_uuid.clone()),
                mount_path: current
                    .as_ref()
                    .and_then(|state| state.snapshot.mount_path.clone()),
                execution_eligible: false,
            };
            let mut state = Record {
                snapshot,
                digest: digest.clone(),
                active_command: Some(command.command_id.clone()),
            };
            // Existing-key validation occurs before the durable intent, but never performs enrollment.
            self.storage
                .existing_verified_key(command.volume_id, command.enrollment_revision)?;
            commit(
                self.store,
                &key,
                &intent_id(&command.command_id),
                "workspace.mount.intent",
                &mut state,
                &[enrollment_guard(
                    command.volume_id,
                    command.enrollment_revision,
                )],
            )?;
            state
        };
        let (enrollment, key_bytes) = self
            .storage
            .existing_verified_key(command.volume_id, command.enrollment_revision)?;
        let mounted =
            if admitted || observation_only || command.operation == MountOperation::Recover {
                self.backend.observe(root, command.volume_id, options)?
            } else {
                Some(
                    self.backend
                        .unlock(root, command.volume_id, &key_bytes, options)?,
                )
            };
        if let Some(mount) = &mounted {
            mount.verify(options)?;
            let canonical = DirectoryHold::open(mount.mount_path())?;
            if enrollment
                .volume_uuid
                .as_deref()
                .is_some_and(|uuid| uuid != mount.volume_uuid())
                || state
                    .snapshot
                    .volume_uuid
                    .as_deref()
                    .is_some_and(|uuid| uuid != mount.volume_uuid())
                || state
                    .snapshot
                    .mount_path
                    .as_ref()
                    .is_some_and(|path| path != &canonical.path)
            {
                return Err(Error::InvalidState(
                    "Mounted workspace volume identity changed".into(),
                ));
            }
            state.snapshot.phase = MountPhase::ObservedMounted;
            state.snapshot.volume_uuid = Some(mount.volume_uuid().into());
            state.snapshot.mount_path = Some(canonical.path);
        } else {
            state.snapshot.phase = MountPhase::ObservedDetached;
        }
        // Enrollment/key changes during an external helper invalidate this command's binding.
        let (enrollment, _) = self
            .storage
            .existing_verified_key(command.volume_id, command.enrollment_revision)?;
        state.active_command = None;
        commit(
            self.store,
            &key,
            &command.command_id,
            "workspace.mount.observed",
            &mut state,
            &[enrollment_guard(
                command.volume_id,
                command.enrollment_revision,
            )],
        )?;
        self.mount_result(state.snapshot, enrollment, mounted, options)
    }
    fn load_mount(&self, id: Uuid) -> Result<Option<Record<MountSnapshot>>> {
        let state = load::<MountSnapshot>(self.store, &mount_key(id))?;
        if state.as_ref().is_some_and(|state| {
            state.snapshot.volume_id != id
                || state.snapshot.app_owned_root != self.storage.app_root()
                || state.snapshot.execution_eligible
        }) {
            return Err(Error::Persistence(
                "Managed volume identity is inconsistent".into(),
            ));
        }
        Ok(state)
    }
    fn mount_result(
        &self,
        snapshot: MountSnapshot,
        enrollment: WorkspaceStorageSnapshot,
        mounted: Option<B::Mount>,
        options: &VolumeOperationOptions,
    ) -> Result<MountResult<'a, B::Mount>> {
        let volume = match mounted {
            Some(mount) => {
                mount.verify(options)?;
                let root = DirectoryHold::open(mount.mount_path())?;
                if snapshot.phase != MountPhase::ObservedMounted
                    || snapshot.mount_path.as_ref() != Some(&root.path)
                    || snapshot.volume_uuid.as_deref() != Some(mount.volume_uuid())
                {
                    return Err(Error::InvalidState(
                        "Durable mount receipt differs from current volume".into(),
                    ));
                }
                Some(ManagedVolume {
                    store: self.store,
                    mount,
                    root,
                    snapshot: snapshot.clone(),
                    enrollment,
                })
            }
            None if snapshot.phase == MountPhase::ObservedDetached => None,
            None => {
                return Err(Error::InvalidState(
                    "Recorded volume is no longer mounted; recover current state".into(),
                ))
            }
        };
        Ok(MountResult { snapshot, volume })
    }
}
pub struct MountResult<'a, M: HeldWorkspaceMount> {
    pub snapshot: MountSnapshot,
    pub volume: Option<ManagedVolume<'a, M>>,
}
/// Owns the mounted lifecycle handle and directory descriptor. Drop never detaches. The caller
/// retains this handle throughout any separately admitted execution using the returned repository.
pub struct ManagedVolume<'a, M: HeldWorkspaceMount> {
    // Original verified-key enrollment facts retained with this mount. They are
    // metadata, not independently reusable provisioning/admission authority.
    enrollment: WorkspaceStorageSnapshot,
    store: &'a Store,
    mount: M,
    root: DirectoryHold,
    snapshot: MountSnapshot,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceKind {
    Worker,
    Integration,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBinding {
    pub workspace_id: Uuid,
    pub project_id: String,
    pub assignment_id: Option<String>,
    pub kind: WorkspaceKind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrepareOperation {
    Create,
    Recover,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrepareWorkspaceCommand {
    pub command_id: String,
    pub expected_revision: u64,
    pub actor: Actor,
    pub binding: WorkspaceBinding,
    pub operation: PrepareOperation,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspacePhase {
    MaterializationIntent,
    VerifiedBaseline,
    ObservedAbsent,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ManagedWorkspaceSnapshot {
    pub revision: u64,
    pub binding: WorkspaceBinding,
    pub volume_id: Uuid,
    pub volume_uuid: String,
    pub snapshot_id: String,
    /// Covers the complete captured snapshot, including selected-path and source observations.
    pub capture_digest: String,
    pub root: PathBuf,
    pub phase: WorkspacePhase,
    pub repository: Option<ManagedRepository>,
    pub root_identity: Option<DirectoryIdentity>,
    pub execution_eligible: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryIdentity {
    inode: u64,
    created_seconds: u64,
    created_nanos: u32,
}

/// Borrowing the volume prevents its lifecycle handle from being dropped while this repository
/// reference is used. This is a storage handle, not a writer lease. No Deserialize implementation.
pub struct PreparedWorkspace<'m, M: HeldWorkspaceMount> {
    volume: &'m ManagedVolume<'m, M>,
    directory: DirectoryHold,
    snapshot: ManagedWorkspaceSnapshot,
}
pub struct PrepareResult<'m, M: HeldWorkspaceMount> {
    pub snapshot: ManagedWorkspaceSnapshot,
    pub workspace: Option<PreparedWorkspace<'m, M>>,
}

/// A live managed-volume binding borrowed from a prepared repository. This is
/// deliberately not Clone, Serialize, or Deserialize: recorded metadata and a
/// path cannot reconstruct a mounted lifecycle lease or its directory handle.
/// It grants no writer, spending, provider, or tool permission on its own.
///
/// The borrow cannot outlive the prepared repository (which itself borrows its volume):
/// ```compile_fail
/// use codeswitch_orchestrator::managed_workspace::{
///     HeldWorkspaceMount, ManagedWorkspaceExecution, PreparedWorkspace, WorkspaceBinding,
/// };
/// use codeswitch_workspace::VolumeOperationOptions;
/// fn escape<'p, 'm, M: HeldWorkspaceMount>(
///     workspace: &'p PreparedWorkspace<'m, M>, binding: &WorkspaceBinding,
///     options: &VolumeOperationOptions,
/// ) -> ManagedWorkspaceExecution<'static> {
///     workspace.execution_binding(binding, options).unwrap()
/// }
/// ```
pub struct ManagedWorkspaceExecution<'a> {
    source: &'a dyn ExecutionWorkspaceSource,
}

/// Fresh native observation tied to this exact live handle, never serialized or
/// cloned. It is a preflight witness, not a permission, cache or quiescence proof.
pub(crate) struct ManagedWorkspacePreflight<'handle, 'workspace> {
    workspace: &'handle ManagedWorkspaceExecution<'workspace>,
    guards: [ProjectionGuard; 3],
}

// Private and implemented only for PreparedWorkspace. A renderer/provider cannot
// implement a public trait over an arbitrary directory to recreate this handle.
trait ExecutionWorkspaceSource {
    fn verify_execution_binding(&self, options: &VolumeOperationOptions) -> Result<()>;
    fn verify_execution_current(&self, options: &VolumeOperationOptions) -> Result<()>;
    fn execution_snapshot(&self) -> &ManagedWorkspaceSnapshot;
    fn execution_guards(&self) -> [ProjectionGuard; 3];
    fn execution_fd(&self) -> BorrowedFd<'_>;
    fn execution_device(&self) -> u64;
    fn execution_store(&self) -> &Store;
    fn execution_volume_root(&self) -> &Path;
}

impl<'workspace> ManagedWorkspaceExecution<'workspace> {
    /// Borrow this same live source for a shorter scope. This cannot create a
    /// workspace from stored metadata or outlive the owner's original handle.
    /// ```compile_fail
    /// use codeswitch_orchestrator::managed_workspace::ManagedWorkspaceExecution;
    /// fn escape(handle: &ManagedWorkspaceExecution<'_>) -> ManagedWorkspaceExecution<'static> {
    ///     handle.reborrow()
    /// }
    /// ```
    pub fn reborrow(&self) -> ManagedWorkspaceExecution<'_> {
        ManagedWorkspaceExecution {
            source: self.source,
        }
    }

    /// May invoke native observers. Call before taking the shared dispatch gate.
    pub(crate) fn preflight(
        &self,
        options: &VolumeOperationOptions,
    ) -> Result<ManagedWorkspacePreflight<'_, 'workspace>> {
        self.verify(options)?;
        Ok(ManagedWorkspacePreflight {
            workspace: self,
            guards: self.projection_guards(),
        })
    }

    /// Recheck the exact preflight's descriptors, paths and durable revisions
    /// without native helpers. The caller retains the dispatch gate through IO.
    pub(crate) fn verify_scope_current(
        &self,
        preflight: &ManagedWorkspacePreflight<'_, '_>,
        store: &Store,
        expected: &WorkspaceBinding,
        admitted_scope: &crate::execution::PhysicalScope,
        options: &VolumeOperationOptions,
    ) -> Result<[ProjectionGuard; 3]> {
        if !std::ptr::eq(self, preflight.workspace) || self.projection_guards() != preflight.guards
        {
            return Err(Error::Permission(
                "Native preflight belongs to another held workspace".into(),
            ));
        }
        self.source.verify_execution_current(options)?;
        self.match_scope(store, expected, admitted_scope)
    }
    /// Exact root of the held verified mounted volume, including non-repository paths.
    pub(crate) fn volume_root(&self) -> &Path {
        self.source.execution_volume_root()
    }
    /// Reobserve mounted backend, enrollment, mount/repository projections and
    /// descriptor/path identities. Commit with projection_guards() to close
    /// database races; hold this borrow through descriptor-anchored dispatch.
    /// This does not claim the working tree remains at its captured baseline.
    pub fn verify(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.source.verify_execution_binding(options)
    }
    /// Match this live storage handle to a worker's current recorded scope. The
    /// caller supplies the binding and scope from trusted execution/plan state,
    /// verifies the writer generation, and commits these returned guards with
    /// the rest of its admission guards. A scope or pathname alone grants no
    /// authority: this method also requires the live borrowed mount and FD.
    ///
    /// Keep this handle and the same bounded options/cancellation token alive
    /// through dispatch and reconciliation. Reverification proves identity and
    /// current records, not unchanged file contents or provider containment.
    pub fn verify_scope(
        &self,
        store: &Store,
        expected: &WorkspaceBinding,
        admitted_scope: &crate::execution::PhysicalScope,
        options: &VolumeOperationOptions,
    ) -> Result<[ProjectionGuard; 3]> {
        self.match_namespace(store, expected)?;
        self.verify(options)?;
        self.match_scope(store, expected, admitted_scope)
    }
    fn match_namespace(&self, store: &Store, expected: &WorkspaceBinding) -> Result<()> {
        if !self.belongs_to_store(store) || self.binding() != expected {
            return Err(Error::Permission(
                "Managed execution handle belongs to another store or workspace binding".into(),
            ));
        }
        Ok(())
    }
    fn match_scope(
        &self,
        store: &Store,
        expected: &WorkspaceBinding,
        admitted_scope: &crate::execution::PhysicalScope,
    ) -> Result<[ProjectionGuard; 3]> {
        self.match_namespace(store, expected)?;
        let current_scope = crate::execution::PhysicalScope::observe(self.root())?;
        let identity = self.root_identity();
        let created_ns = identity
            .created_seconds
            .checked_mul(1_000_000_000)
            .and_then(|seconds| seconds.checked_add(u64::from(identity.created_nanos)))
            .ok_or_else(|| Error::Permission("Unsupported workspace creation identity".into()))?;
        if &current_scope != admitted_scope
            || current_scope.identity.device != self.device()
            || current_scope.identity.inode != identity.inode
            || current_scope.identity.created_ns != created_ns
        {
            return Err(Error::Permission(
                "Managed descriptor, path or ancestry does not match the admitted physical workspace"
                    .into(),
            ));
        }
        Ok(self.projection_guards())
    }
    pub fn binding(&self) -> &WorkspaceBinding {
        &self.snapshot().binding
    }
    pub fn snapshot(&self) -> &ManagedWorkspaceSnapshot {
        self.source.execution_snapshot()
    }
    pub fn volume_id(&self) -> Uuid {
        self.snapshot().volume_id
    }
    pub fn volume_uuid(&self) -> &str {
        &self.snapshot().volume_uuid
    }
    pub fn snapshot_id(&self) -> &str {
        &self.snapshot().snapshot_id
    }
    pub fn capture_digest(&self) -> &str {
        &self.snapshot().capture_digest
    }
    pub fn root(&self) -> &Path {
        &self.snapshot().root
    }
    pub fn root_identity(&self) -> &DirectoryIdentity {
        // Construction rejects all snapshots without an observed root identity.
        self.snapshot()
            .root_identity
            .as_ref()
            .expect("verified repository root identity")
    }
    pub fn device(&self) -> u64 {
        self.source.execution_device()
    }
    /// Borrow the already held O_DIRECTORY/O_NOFOLLOW descriptor. The runner
    /// must inherit/duplicate this descriptor, not reopen root() by pathname.
    pub fn directory_fd(&self) -> BorrowedFd<'_> {
        self.source.execution_fd()
    }
    pub fn projection_guards(&self) -> [ProjectionGuard; 3] {
        self.source.execution_guards()
    }
    /// The production dispatcher and workspace service must use the same core
    /// Store object. A separately opened database, including a restored copy,
    /// cannot silently substitute its revision namespace for this live handle.
    pub fn belongs_to_store(&self, store: &Store) -> bool {
        std::ptr::eq(self.source.execution_store(), store)
    }
}

impl<M: HeldWorkspaceMount> PreparedWorkspace<'_, M> {
    pub fn root(&self) -> &Path {
        &self.directory.path
    }
    pub fn snapshot(&self) -> &ManagedWorkspaceSnapshot {
        &self.snapshot
    }
    pub fn execution_binding<'a>(
        &'a self,
        expected: &WorkspaceBinding,
        options: &VolumeOperationOptions,
    ) -> Result<ManagedWorkspaceExecution<'a>> {
        validate_binding(expected)?;
        if &self.snapshot.binding != expected {
            return Err(Error::Permission(
                "Prepared workspace does not belong to the expected project, assignment or kind"
                    .into(),
            ));
        }
        self.verify_execution_binding(options)?;
        Ok(ManagedWorkspaceExecution { source: self })
    }
    /// Identity verification does not claim working bytes remain at the baseline after execution.
    pub fn verify_identity(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.volume.verify(options)?;
        self.verify_directory()
    }
    fn verify_directory(&self) -> Result<()> {
        self.directory.verify()?;
        if self.directory.device != self.volume.root.device {
            return Err(Error::InvalidState(
                "Managed repository moved off its volume".into(),
            ));
        }
        Ok(())
    }
}

impl<M: HeldWorkspaceMount> ExecutionWorkspaceSource for PreparedWorkspace<'_, M> {
    fn verify_execution_binding(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.volume.observe_native(options)?;
        self.verify_execution_current(options)
    }
    fn verify_execution_current(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.volume.verify_current(options)?;
        self.verify_directory()?;
        let current = load::<ManagedWorkspaceSnapshot>(
            self.volume.store,
            &repository_key(self.snapshot.binding.workspace_id),
        )?
        .ok_or_else(|| Error::InvalidState("Managed repository record is missing".into()))?;
        if current.active_command.is_some()
            || current.snapshot.phase != WorkspacePhase::VerifiedBaseline
            || self.snapshot.root_identity.as_ref() != Some(&self.directory.identity)
            || self.snapshot.root != self.directory.path
            || self.snapshot.volume_id != self.volume.snapshot.volume_id
            || self.snapshot.volume_uuid != self.volume.mount.volume_uuid()
            || self.snapshot.repository.is_none()
            || digest(&current.snapshot)? != digest(&self.snapshot)?
        {
            return Err(Error::Permission(
                "Prepared managed repository binding was changed or requires recovery".into(),
            ));
        }
        Ok(())
    }
    fn execution_snapshot(&self) -> &ManagedWorkspaceSnapshot {
        &self.snapshot
    }
    fn execution_guards(&self) -> [ProjectionGuard; 3] {
        let [enrollment, mount] = self.volume.guards();
        [
            enrollment,
            mount,
            ProjectionGuard {
                key: repository_key(self.snapshot.binding.workspace_id),
                expected_revision: self.snapshot.revision,
            },
        ]
    }
    fn execution_fd(&self) -> BorrowedFd<'_> {
        self.directory.file.as_fd()
    }
    fn execution_device(&self) -> u64 {
        self.directory.device
    }
    fn execution_store(&self) -> &Store {
        self.volume.store
    }
    fn execution_volume_root(&self) -> &Path {
        &self.volume.root.path
    }
}
impl<M: HeldWorkspaceMount> ManagedVolume<'_, M> {
    fn guards(&self) -> [ProjectionGuard; 2] {
        [
            enrollment_guard(self.snapshot.volume_id, self.snapshot.enrollment_revision),
            ProjectionGuard {
                key: mount_key(self.snapshot.volume_id),
                expected_revision: self.snapshot.revision,
            },
        ]
    }
    pub fn verify(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.observe_native(options)?;
        self.verify_current(options)
    }
    fn observe_native(&self, options: &VolumeOperationOptions) -> Result<()> {
        validate_options(options)?;
        self.mount.verify(options)
    }
    fn verify_current(&self, options: &VolumeOperationOptions) -> Result<()> {
        validate_options(options)?;
        self.mount.verify_local_identity()?;
        self.root.verify()?;
        let state = load::<MountSnapshot>(self.store, &mount_key(self.snapshot.volume_id))?
            .ok_or_else(|| Error::InvalidState("Mount record is missing".into()))?;
        if state.snapshot != self.snapshot {
            return Err(Error::InvalidState(
                "Mounted workspace handle was superseded".into(),
            ));
        }
        let enrollment = self
            .store
            .load_projection(&format!(
                "workspace.storage.volume.v1:{}",
                self.snapshot.volume_id
            ))
            .map_err(persistence)?
            .ok_or_else(|| Error::InvalidState("Volume enrollment is missing".into()))?;
        check_revision(self.snapshot.enrollment_revision, enrollment.revision)?;
        Ok(())
    }
    pub fn workspace_snapshot(&self, id: Uuid) -> Result<Option<ManagedWorkspaceSnapshot>> {
        load::<ManagedWorkspaceSnapshot>(self.store, &repository_key(id))
            .map(|state| state.map(|state| state.snapshot))
    }
    /// Current-core lifecycle admission excludes every unreleased overlapping writer,
    /// including prepared but unadmitted work, before repository effects or recovery.
    /// Keep the returned handle alive alongside a separately granted execution-authority lease.
    pub fn prepare<'m>(
        &'m self,
        session: &crate::execution::CoreSession,
        command: &PrepareWorkspaceCommand,
        captured: &Snapshot,
        options: &VolumeOperationOptions,
    ) -> Result<PrepareResult<'m, M>> {
        validate(
            &command.command_id,
            command.expected_revision,
            &command.actor,
        )?;
        validate_binding(&command.binding)?;
        validate_options(options)?;
        let _operation_lock = OPERATIONS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let capture_digest = captured.capture_digest().map_err(workspace_error)?;
        let command_digest = digest(&(
            self.snapshot.volume_id,
            &self.snapshot.volume_uuid,
            command,
            &capture_digest,
        ))?;
        if load_receipt::<ManagedWorkspaceSnapshot>(
            self.store,
            &repository_key(command.binding.workspace_id),
            &command.command_id,
            &command_digest,
        )?
        .is_none()
        {
            check_revision(
                command.expected_revision,
                self.workspace_snapshot(command.binding.workspace_id)?
                    .map_or(0, |state| state.revision),
            )?;
        }
        let kind = if command.operation == PrepareOperation::Recover {
            crate::workspace_lifecycle::LifecycleKind::RecoverWorkspace
        } else {
            crate::workspace_lifecycle::LifecycleKind::Prepare
        };
        let permit = crate::workspace_lifecycle::service_permit_for_command_with_target(
            self.store,
            session,
            crate::workspace_lifecycle::LifecycleTarget::Workspace {
                workspace_id: command.binding.workspace_id,
            },
            kind,
            &command.command_id,
            &(
                self.snapshot.volume_id,
                command,
                captured.capture_digest().map_err(workspace_error)?,
            ),
            self.workspace_snapshot(command.binding.workspace_id)?
                .is_some_and(|record| record.phase == WorkspacePhase::MaterializationIntent),
            &crate::workspace_lifecycle::ServiceTargetContext {
                volume_id: self.snapshot.volume_id,
                volume_uuid: self.snapshot.volume_uuid.clone(),
                app_root: self.snapshot.app_owned_root.clone(),
            },
        )?;
        permit.perform(|observation_only| {
            let result = self.prepare_unfenced(command, captured, options, observation_only)?;
            let evidence = digest(&result.snapshot)?;
            Ok((result, true, evidence))
        })
    }

    fn prepare_unfenced<'m>(
        &'m self,
        command: &PrepareWorkspaceCommand,
        captured: &Snapshot,
        options: &VolumeOperationOptions,
        observation_only: bool,
    ) -> Result<PrepareResult<'m, M>> {
        validate(
            &command.command_id,
            command.expected_revision,
            &command.actor,
        )?;
        validate_binding(&command.binding)?;
        captured.verify_integrity().map_err(workspace_error)?;
        self.verify(options)?;
        let capture_digest = digest(captured)?;
        let key = repository_key(command.binding.workspace_id);
        let digest = digest(&(
            self.snapshot.volume_id,
            &self.snapshot.volume_uuid,
            command,
            &capture_digest,
        ))?;
        let destination = self
            .root
            .path
            .join(format!("workspace-{}", command.binding.workspace_id));
        let current = load::<ManagedWorkspaceSnapshot>(self.store, &key)?;
        if let Some(current) = &current {
            if current.snapshot.binding != command.binding
                || current.snapshot.volume_id != self.snapshot.volume_id
                || Some(&current.snapshot.volume_uuid) != self.snapshot.volume_uuid.as_ref()
                || current.snapshot.snapshot_id != captured.id()
                || current.snapshot.capture_digest != capture_digest
                || current.snapshot.root != destination
                || current.snapshot.execution_eligible
            {
                return Err(Error::InvalidState(
                    "Managed workspace binding or captured baseline changed".into(),
                ));
            }
        }
        if let Some(receipt) = load_receipt::<ManagedWorkspaceSnapshot>(
            self.store,
            &key,
            &command.command_id,
            &digest,
        )? {
            if current
                .as_ref()
                .is_none_or(|current| current.snapshot.revision != receipt.snapshot.revision)
            {
                return Err(Error::InvalidState(
                    "Workspace receipt was superseded; use current state".into(),
                ));
            }
            return self.prepare_result(receipt.snapshot, captured, options);
        }
        let admitted = load_receipt::<ManagedWorkspaceSnapshot>(
            self.store,
            &key,
            &intent_id(&command.command_id),
            &digest,
        )?
        .is_some();
        let mut state = if admitted {
            let state = current.ok_or_else(|| {
                Error::Persistence("Materialization intent lost its projection".into())
            })?;
            if state.active_command.as_deref() != Some(&command.command_id)
                || state.digest != digest
            {
                return Err(Error::InvalidState(
                    "Interrupted materialization was superseded".into(),
                ));
            }
            state
        } else {
            check_revision(
                command.expected_revision,
                current.as_ref().map_or(0, |state| state.snapshot.revision),
            )?;
            match (command.operation, &current) {
                (PrepareOperation::Recover, None) => {
                    return Err(Error::InvalidState("No workspace exists to recover".into()))
                }
                (PrepareOperation::Create, Some(state))
                    if state.snapshot.phase != WorkspacePhase::ObservedAbsent =>
                {
                    return Err(Error::InvalidState(
                        "Existing workspace requires recovery; replacement is forbidden".into(),
                    ))
                }
                _ => {}
            }
            if command.operation == PrepareOperation::Create
                && fs::symlink_metadata(&destination).is_ok()
            {
                return Err(Error::InvalidState(
                    "Managed workspace destination is already occupied".into(),
                ));
            }
            let snapshot =
                ManagedWorkspaceSnapshot {
                    revision: command.expected_revision,
                    binding: command.binding.clone(),
                    volume_id: self.snapshot.volume_id,
                    volume_uuid: self.snapshot.volume_uuid.clone().ok_or_else(|| {
                        Error::InvalidState("Missing mounted volume identity".into())
                    })?,
                    snapshot_id: captured.id().into(),
                    capture_digest,
                    root: destination.clone(),
                    phase: WorkspacePhase::MaterializationIntent,
                    repository: current
                        .as_ref()
                        .and_then(|state| state.snapshot.repository.clone()),
                    root_identity: current
                        .as_ref()
                        .and_then(|state| state.snapshot.root_identity.clone()),
                    execution_eligible: false,
                };
            let mut state = Record {
                snapshot,
                digest,
                active_command: Some(command.command_id.clone()),
            };
            commit(
                self.store,
                &key,
                &intent_id(&command.command_id),
                "workspace.repository.intent",
                &mut state,
                &self.guards(),
            )?;
            state
        };
        // Once admission may have reached materialization, replay only observes the published path.
        let repository = if !admitted
            && !observation_only
            && command.operation == PrepareOperation::Create
        {
            self.verify(options)?;
            Some(materialize(captured, &destination).map_err(workspace_error)?)
        } else {
            match fs::symlink_metadata(&destination) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(_) => {
                    return Err(Error::InvalidState(
                        "Managed workspace outcome cannot be observed".into(),
                    ))
                }
                Ok(_) => Some(reopen_baseline(captured, &destination).map_err(workspace_error)?),
            }
        };
        self.verify(options)?;
        if let Some(repository) = repository {
            let directory = DirectoryHold::open(&repository.root)?;
            if directory.device != self.root.device
                || state
                    .snapshot
                    .root_identity
                    .as_ref()
                    .is_some_and(|identity| identity != &directory.identity)
            {
                return Err(Error::InvalidState(
                    "Managed repository physical identity changed".into(),
                ));
            }
            state.snapshot.root_identity = Some(directory.identity);
            state.snapshot.repository = Some(repository);
            state.snapshot.phase = WorkspacePhase::VerifiedBaseline;
        } else {
            if state.snapshot.root_identity.is_some() {
                return Err(Error::InvalidState(
                    "Previously published workspace disappeared; replacement is forbidden".into(),
                ));
            }
            state.snapshot.phase = WorkspacePhase::ObservedAbsent;
        }
        state.active_command = None;
        commit(
            self.store,
            &key,
            &command.command_id,
            "workspace.repository.observed",
            &mut state,
            &self.guards(),
        )?;
        self.prepare_result(state.snapshot, captured, options)
    }
    fn prepare_result<'m>(
        &'m self,
        snapshot: ManagedWorkspaceSnapshot,
        captured: &Snapshot,
        options: &VolumeOperationOptions,
    ) -> Result<PrepareResult<'m, M>> {
        self.verify(options)?;
        let workspace = if snapshot.phase == WorkspacePhase::VerifiedBaseline {
            let repository = reopen_baseline(captured, &snapshot.root).map_err(workspace_error)?;
            let directory = DirectoryHold::open(&repository.root)?;
            if directory.device != self.root.device
                || snapshot.root_identity.as_ref() != Some(&directory.identity)
            {
                return Err(Error::InvalidState(
                    "Managed repository identity changed".into(),
                ));
            }
            Some(PreparedWorkspace {
                volume: self,
                directory,
                snapshot: snapshot.clone(),
            })
        } else if snapshot.phase == WorkspacePhase::ObservedAbsent
            && fs::symlink_metadata(&snapshot.root)
                .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
        {
            None
        } else {
            return Err(Error::InvalidState(
                "Workspace needs observation before use".into(),
            ));
        };
        Ok(PrepareResult {
            snapshot,
            workspace,
        })
    }
}

struct DirectoryHold {
    path: PathBuf,
    file: File,
    identity: DirectoryIdentity,
    device: u64,
}
impl DirectoryHold {
    // Clone the already held original root only; never reopen a materialized path.
    fn from_held(path: &Path, held: BorrowedFd<'_>) -> Result<Self> {
        let file: File = held.try_clone_to_owned().map_err(persistence)?.into();
        let metadata = file.metadata().map_err(persistence)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(Error::InvalidState(
                "Held workspace root is not private".into(),
            ));
        }
        let result = Self {
            path: path.to_owned(),
            identity: directory_identity(&metadata)?,
            device: metadata.dev(),
            file,
        };
        result.verify()?;
        Ok(result)
    }
    fn open(path: &Path) -> Result<Self> {
        let before = fs::symlink_metadata(path).map_err(persistence)?;
        if !before.is_dir()
            || before.file_type().is_symlink()
            || before.permissions().mode() & 0o077 != 0
        {
            return Err(Error::InvalidState(
                "Workspace directory must be real and private".into(),
            ));
        }
        let canonical = path.canonicalize().map_err(persistence)?;
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&canonical)
            .map_err(persistence)?;
        let metadata = file.metadata().map_err(persistence)?;
        if before.ino() != metadata.ino() || before.dev() != metadata.dev() {
            return Err(Error::InvalidState(
                "Workspace directory changed while opening".into(),
            ));
        }
        let result = Self {
            path: canonical,
            identity: directory_identity(&metadata)?,
            device: metadata.dev(),
            file,
        };
        result.verify()?;
        Ok(result)
    }
    fn verify(&self) -> Result<()> {
        let current = fs::symlink_metadata(&self.path).map_err(persistence)?;
        if !current.is_dir()
            || current.file_type().is_symlink()
            || current.permissions().mode() & 0o077 != 0
            || current.dev() != self.device
            || directory_identity(&current)? != self.identity
            || directory_identity(&self.file.metadata().map_err(persistence)?)? != self.identity
        {
            return Err(Error::InvalidState(
                "Held workspace directory identity changed".into(),
            ));
        }
        Ok(())
    }
}
fn directory_identity(metadata: &fs::Metadata) -> Result<DirectoryIdentity> {
    let created = metadata
        .created()
        .map_err(persistence)?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(persistence)?;
    Ok(DirectoryIdentity {
        inode: metadata.ino(),
        created_seconds: created.as_secs(),
        created_nanos: created.subsec_nanos(),
    })
}

#[derive(Clone, Serialize, Deserialize)]
struct Record<T> {
    snapshot: T,
    digest: String,
    active_command: Option<String>,
}
trait Revision {
    fn revision(&self) -> u64;
    fn set_revision(&mut self, revision: u64);
    fn attribution(&self) -> Result<InventoryAttribution>;
}
impl Revision for MountSnapshot {
    fn revision(&self) -> u64 {
        self.revision
    }
    fn set_revision(&mut self, revision: u64) {
        self.revision = revision;
    }
    fn attribution(&self) -> Result<InventoryAttribution> {
        volume_attribution(self.volume_id)
    }
}
impl Revision for ManagedWorkspaceSnapshot {
    fn revision(&self) -> u64 {
        self.revision
    }
    fn set_revision(&mut self, revision: u64) {
        self.revision = revision;
    }
    fn attribution(&self) -> Result<InventoryAttribution> {
        let project = Uuid::parse_str(&self.binding.project_id).map_err(persistence)?;
        if project.is_nil()
            || project.to_string() != self.binding.project_id
            || self.binding.workspace_id.is_nil()
        {
            return Err(Error::InvalidInput(
                "Managed workspace ownership is invalid".into(),
            ));
        }
        let mut attribution = volume_attribution(self.volume_id)?;
        attribution.ownership = InventoryOwnership::project(project.to_string());
        attribution.resources.push(InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: repository_key(self.binding.workspace_id),
            bytes: None,
        });
        Ok(attribution)
    }
}
// These are logical native-record links, not physical reachability or deletion
// evidence. Mounts and volumes are shared application custody.
fn volume_attribution(volume: Uuid) -> Result<InventoryAttribution> {
    if volume.is_nil() {
        return Err(Error::InvalidInput(
            "Managed volume ownership is invalid".into(),
        ));
    }
    Ok(InventoryAttribution {
        ownership: InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: format!("workspace.storage.volume.v1:{volume}"),
            bytes: None,
        }],
    })
}
fn record_inventory(attribution: InventoryAttribution) -> CommitInventory {
    CommitInventory {
        primary: attribution.clone(),
        command: attribution.clone(),
        events: vec![attribution],
        companions: Default::default(),
    }
}
fn load<T: serde::de::DeserializeOwned + Revision>(
    store: &Store,
    key: &str,
) -> Result<Option<Record<T>>> {
    let Some(projection) = store.load_projection(key).map_err(persistence)? else {
        return Ok(None);
    };
    let state: Record<T> = serde_json::from_value(projection.value).map_err(persistence)?;
    if state.snapshot.revision() != projection.revision {
        return Err(Error::Persistence(
            "Workspace revision is inconsistent".into(),
        ));
    }
    Ok(Some(state))
}
fn load_receipt<T: serde::de::DeserializeOwned>(
    store: &Store,
    key: &str,
    command_id: &str,
    digest: &str,
) -> Result<Option<Record<T>>> {
    let Some(value) = store
        .load_command_projection(key, command_id)
        .map_err(persistence)?
    else {
        return Ok(None);
    };
    let state: Record<T> = serde_json::from_value(value).map_err(persistence)?;
    if state.digest != digest {
        return Err(Error::InvalidInput(
            "Workspace command ID was reused for different input".into(),
        ));
    }
    Ok(Some(state))
}
fn commit<T: Serialize + Revision>(
    store: &Store,
    key: &str,
    command_id: &str,
    kind: &str,
    state: &mut Record<T>,
    guards: &[ProjectionGuard],
) -> Result<()> {
    let inventory = record_inventory(state.snapshot.attribution()?);
    let expected = state.snapshot.revision();
    state.snapshot.set_revision(
        expected
            .checked_add(1)
            .ok_or_else(|| Error::InvalidInput("Workspace revision exhausted".into()))?,
    );
    let value = serde_json::to_value(&state).map_err(persistence)?;
    let event = NewEvent::new(
        "application:managed-workspaces",
        kind,
        serde_json::json!({"workspaceRecord":key,"revision":state.snapshot.revision(),"executionEligible":false}),
    );
    if let Err(error) = store.commit_with_inventory(
        key,
        expected,
        command_id,
        &value,
        &[event],
        &[],
        guards,
        &inventory,
    ) {
        state.snapshot.set_revision(expected);
        return Err(match error {
            codeswitch_storage::Error::RevisionConflict { expected, actual } => {
                Error::StaleRevision { expected, actual }
            }
            other => persistence(other),
        });
    }
    Ok(())
}
fn digest(value: &impl Serialize) -> Result<String> {
    struct HashWriter(Sha256);
    impl Write for HashWriter {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.update(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = HashWriter(Sha256::new());
    serde_json::to_writer(&mut writer, value).map_err(persistence)?;
    Ok(format!("{:x}", writer.0.finalize()))
}
fn enrollment_guard(id: Uuid, expected_revision: u64) -> ProjectionGuard {
    ProjectionGuard {
        key: format!("workspace.storage.volume.v1:{id}"),
        expected_revision,
    }
}
fn mount_key(id: Uuid) -> String {
    format!("workspace.managed.mount.v1:{id}")
}
fn repository_key(id: Uuid) -> String {
    format!("workspace.managed.repository.v1:{id}")
}
fn intent_id(command_id: &str) -> String {
    format!(
        "_managed-workspace:{:x}:intent",
        Sha256::digest(command_id.as_bytes())
    )
}
fn validate(id: &str, revision: u64, actor: &Actor) -> Result<()> {
    if id.is_empty()
        || id.len() > 128
        || !id.as_bytes()[0].is_ascii_alphanumeric()
        || !id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':'))
        || revision > i64::MAX as u64 - 4
    {
        return Err(Error::InvalidInput(
            "Managed workspace command ID/revision is invalid".into(),
        ));
    }
    if !matches!(actor, Actor::User) {
        return Err(Error::Permission(
            "Workspace preparation requires local user authority".into(),
        ));
    }
    Ok(())
}
fn validate_binding(binding: &WorkspaceBinding) -> Result<()> {
    if binding.workspace_id.is_nil()
        || binding.project_id.is_empty()
        || binding.project_id.len() > 256
        || binding.project_id.chars().any(char::is_control)
        || binding
            .assignment_id
            .as_ref()
            .is_some_and(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        || (binding.kind == WorkspaceKind::Worker && binding.assignment_id.is_none())
        || (binding.kind == WorkspaceKind::Integration && binding.assignment_id.is_some())
    {
        return Err(Error::InvalidInput(
            "Managed workspace binding is invalid".into(),
        ));
    }
    Ok(())
}
fn validate_options(options: &VolumeOperationOptions) -> Result<()> {
    if options.cancellation.is_cancelled()
        || options.timeout.is_zero()
        || options.timeout > std::time::Duration::from_secs(300)
        || !(1..=16 * 1024 * 1024).contains(&options.max_output_bytes)
    {
        return Err(Error::InvalidInput(
            "Workspace operation is cancelled or has invalid helper limits".into(),
        ));
    }
    Ok(())
}
fn check_revision(expected: u64, actual: u64) -> Result<()> {
    if expected == actual {
        Ok(())
    } else {
        Err(Error::StaleRevision { expected, actual })
    }
}
fn persistence(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}
fn workspace_error(_error: codeswitch_workspace::Error) -> Error {
    Error::InvalidState(
        "Managed workspace verification failed; reconcile existing state before retrying".into(),
    )
}

#[cfg(test)]
#[path = "managed_workspace_execution_tests.rs"]
mod execution_binding_tests;
