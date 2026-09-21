//! Read-only recovery handles for a previously prepared repository. These can
//! inspect legitimate edits after the original execution handle has gone away;
//! they cannot be passed to admission or turned into a prepared workspace.
use super::*;

mod sealed {
    pub trait Sealed {}
}

/// Only held managed execution and inspection handles implement this interface.
/// A path or deserialized observation cannot implement it or grant a writer.
pub trait WorkspaceObservationAccess: sealed::Sealed {
    fn snapshot(&self) -> &ManagedWorkspaceSnapshot;
    fn projection_guards(&self) -> [ProjectionGuard; 3];
    fn directory_fd(&self) -> BorrowedFd<'_>;
    fn volume_root(&self) -> &Path;
    fn belongs_to_store(&self, store: &Store) -> bool;
    fn device(&self) -> u64;
    /// Native metadata observers only, called before acquiring the dispatch gate.
    fn verify_observation(&self, options: &VolumeOperationOptions) -> Result<()>;
    /// Held descriptors and durable records only; no native helper or SQL gate.
    fn verify_observation_current(&self, options: &VolumeOperationOptions) -> Result<()>;

    fn binding(&self) -> &WorkspaceBinding {
        &self.snapshot().binding
    }
    fn root(&self) -> &Path {
        &self.snapshot().root
    }
    fn volume_id(&self) -> Uuid {
        self.snapshot().volume_id
    }
    fn volume_uuid(&self) -> &str {
        &self.snapshot().volume_uuid
    }
    fn snapshot_id(&self) -> &str {
        &self.snapshot().snapshot_id
    }
    fn capture_digest(&self) -> &str {
        &self.snapshot().capture_digest
    }
}

impl sealed::Sealed for ManagedWorkspaceExecution<'_> {}
impl WorkspaceObservationAccess for ManagedWorkspaceExecution<'_> {
    fn snapshot(&self) -> &ManagedWorkspaceSnapshot {
        self.snapshot()
    }
    fn projection_guards(&self) -> [ProjectionGuard; 3] {
        self.projection_guards()
    }
    fn directory_fd(&self) -> BorrowedFd<'_> {
        self.directory_fd()
    }
    fn volume_root(&self) -> &Path {
        self.volume_root()
    }
    fn belongs_to_store(&self, store: &Store) -> bool {
        self.belongs_to_store(store)
    }
    fn device(&self) -> u64 {
        self.device()
    }
    fn verify_observation(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.verify(options)
    }
    fn verify_observation_current(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.source.verify_execution_current(options)
    }
}

/// A descriptor and live volume borrow for evidence collection only. No Clone,
/// Deserialize, execution-binding method or conversion to PreparedWorkspace.
///
/// ```compile_fail
/// use codeswitch_orchestrator::managed_workspace::{
///     HeldWorkspaceMount, ManagedWorkspaceExecution, ManagedWorkspaceInspection,
/// };
/// fn cannot_execute<'a, M: HeldWorkspaceMount>(
///     inspection: &'a ManagedWorkspaceInspection<'a, M>,
/// ) -> ManagedWorkspaceExecution<'a> {
///     inspection.reborrow()
/// }
/// ```
pub struct ManagedWorkspaceInspection<'m, M: HeldWorkspaceMount> {
    volume: &'m ManagedVolume<'m, M>,
    directory: DirectoryHold,
    snapshot: ManagedWorkspaceSnapshot,
}

impl<M: HeldWorkspaceMount> ManagedVolume<'_, M> {
    /// Reopen only held directory/volume identity and settled preparation metadata.
    /// This does not read repository content, reset edits or prove quiescence.
    /// WorkspaceObservationService takes the writer-excluding read fence before
    /// authenticating and inspecting repository contents through this handle.
    pub fn inspection_handle<'m>(
        &'m self,
        binding: &WorkspaceBinding,
        options: &VolumeOperationOptions,
    ) -> Result<ManagedWorkspaceInspection<'m, M>> {
        validate_binding(binding)?;
        self.verify(options)?;
        let current =
            load::<ManagedWorkspaceSnapshot>(self.store, &repository_key(binding.workspace_id))?
                .ok_or_else(|| {
                    Error::InvalidState("No prepared workspace exists to inspect".into())
                })?;
        let snapshot = current.snapshot;
        let expected_root =
            if crate::workspace_jobs::dependency_input(self.store, binding.workspace_id)?.is_some()
            {
                let (consumption, _, _) =
                    super::consumption::authenticate(self.store, binding.workspace_id)?;
                if consumption
                    .repository
                    .as_ref()
                    .is_none_or(|r| value(r).ok() != value(&snapshot).ok())
                {
                    return Err(Error::InvalidState(
                        "Consumed repository identity differs from its original receipt".into(),
                    ));
                }
                self.root
                    .path
                    .join(format!("worker-input-{}", binding.workspace_id))
            } else {
                self.root
                    .path
                    .join(format!("workspace-{}", binding.workspace_id))
            };
        if current.active_command.is_some()
            || snapshot.binding != *binding
            || snapshot.phase != WorkspacePhase::VerifiedBaseline
            || snapshot.volume_id != self.snapshot.volume_id
            || snapshot.volume_uuid != self.mount.volume_uuid()
            || snapshot.root != expected_root
            || snapshot.execution_eligible
            || snapshot
                .repository
                .as_ref()
                .is_none_or(|r| r.root != expected_root)
        {
            return Err(Error::Permission(
                "Workspace requires lifecycle reconciliation before inspection".into(),
            ));
        }
        let inspection = ManagedWorkspaceInspection {
            directory: DirectoryHold::open(&snapshot.root)?,
            volume: self,
            snapshot,
        };
        inspection.verify_observation_current(options)?;
        Ok(inspection)
    }
}

impl<M: HeldWorkspaceMount> sealed::Sealed for ManagedWorkspaceInspection<'_, M> {}
impl<M: HeldWorkspaceMount> WorkspaceObservationAccess for ManagedWorkspaceInspection<'_, M> {
    fn snapshot(&self) -> &ManagedWorkspaceSnapshot {
        &self.snapshot
    }
    fn projection_guards(&self) -> [ProjectionGuard; 3] {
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
    fn directory_fd(&self) -> BorrowedFd<'_> {
        self.directory.file.as_fd()
    }
    fn volume_root(&self) -> &Path {
        &self.volume.root.path
    }
    fn belongs_to_store(&self, store: &Store) -> bool {
        std::ptr::eq(self.volume.store, store)
    }
    fn device(&self) -> u64 {
        self.directory.device
    }
    fn verify_observation(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.volume.observe_native(options)?;
        self.verify_observation_current(options)
    }
    fn verify_observation_current(&self, options: &VolumeOperationOptions) -> Result<()> {
        self.volume.verify_current(options)?;
        self.directory.verify()?;
        let current = load::<ManagedWorkspaceSnapshot>(
            self.volume.store,
            &repository_key(self.snapshot.binding.workspace_id),
        )?
        .ok_or_else(|| Error::InvalidState("Workspace preparation record is missing".into()))?;
        if current.active_command.is_some()
            || self.directory.device != self.volume.root.device
            || self.snapshot.root_identity.as_ref() != Some(&self.directory.identity)
            || self.snapshot.root != self.directory.path
            || digest(&current.snapshot)? != digest(&self.snapshot)?
        {
            return Err(Error::Permission(
                "Workspace inspection identity or preparation record changed".into(),
            ));
        }
        Ok(())
    }
}

pub(crate) struct ObservationPreflight<'a> {
    source: &'a dyn WorkspaceObservationAccess,
    guards: [ProjectionGuard; 3],
}

pub(crate) fn observation_preflight<'a>(
    workspace: &'a dyn WorkspaceObservationAccess,
    options: &VolumeOperationOptions,
) -> Result<ObservationPreflight<'a>> {
    workspace.verify_observation(options)?;
    Ok(ObservationPreflight {
        source: workspace,
        guards: workspace.projection_guards(),
    })
}

pub(crate) fn verify_observation_scope_current(
    workspace: &dyn WorkspaceObservationAccess,
    preflight: &ObservationPreflight<'_>,
    store: &Store,
    expected: &WorkspaceBinding,
    scope: &crate::execution::PhysicalScope,
    options: &VolumeOperationOptions,
) -> Result<()> {
    if !std::ptr::eq(workspace, preflight.source)
        || workspace.projection_guards() != preflight.guards
        || !workspace.belongs_to_store(store)
        || workspace.binding() != expected
    {
        return Err(Error::Permission(
            "Observation handle or namespace changed".into(),
        ));
    }
    workspace.verify_observation_current(options)?;
    let current = crate::execution::PhysicalScope::observe(workspace.root())?;
    let identity = workspace.snapshot().root_identity.as_ref().ok_or_else(|| {
        Error::Permission("Observation has no recorded repository identity".into())
    })?;
    let created_ns = identity
        .created_seconds
        .checked_mul(1_000_000_000)
        .and_then(|seconds| seconds.checked_add(u64::from(identity.created_nanos)))
        .ok_or_else(|| Error::Permission("Unsupported repository creation identity".into()))?;
    if &current != scope
        || current.identity.device != workspace.device()
        || current.identity.inode != identity.inode
        || current.identity.created_ns != created_ns
    {
        return Err(Error::Permission(
            "Observation descriptor or physical scope changed".into(),
        ));
    }
    Ok(())
}

fn value(value: &impl Serialize) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(persistence)
}
