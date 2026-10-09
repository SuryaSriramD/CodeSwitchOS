//! Exact dependency Snapshot data in a fresh independent worker repository.
//! This does not grant allocation, writer, provider or execution authority.
use super::*;

/// Original retained parent/root and one attempt. There is no deserialization,
/// path-based adoption, replacement, cleanup, or conversion of failed effects.
pub struct RetainedDependencySnapshotMaterializer {
    inner: RetainedSnapshotMaterializer,
}
impl RetainedDependencySnapshotMaterializer {
    pub fn from_held_parent(
        path: &Path,
        parent_fd: BorrowedFd<'_>,
        workspace_id: Uuid,
        policy: SnapshotMaterializationPolicy,
    ) -> Result<Self> {
        let mut inner =
            RetainedSnapshotMaterializer::from_held_parent(path, parent_fd, workspace_id, policy)?;
        inner.child = format!("worker-input-{workspace_id}");
        Ok(Self { inner })
    }
    pub fn materialize(
        &mut self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
    ) -> Result<&SnapshotMaterializationObservation> {
        self.inner.materialize(snapshot, options)
    }
    pub fn materialize_with_gate(
        &mut self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
        gate: &dyn SnapshotMutationGate,
    ) -> Result<&SnapshotMaterializationObservation> {
        self.inner.materialize_with_gate(snapshot, options, gate)
    }
    pub fn verify(&self, snapshot: &Snapshot, options: &VolumeOperationOptions) -> Result<()> {
        self.inner.verify(snapshot, options)
    }
    pub fn observation(&self) -> Option<&SnapshotMaterializationObservation> {
        self.inner.observation()
    }
    pub fn retention(&self) -> SnapshotMaterializationRetention {
        self.inner.retention()
    }
    /// Borrow the exact original descriptor after full successful verification.
    /// This is only filesystem access. The caller must independently retain and
    /// authenticate its volume, lifecycle, allocation and native writer owner.
    /// Failed/partial or expired operations cannot expose a prepared descriptor.
    pub fn verified_directory_fd(
        &self,
        snapshot: &Snapshot,
        options: &VolumeOperationOptions,
    ) -> Result<BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.verify(snapshot, options)?;
        Ok(self
            .inner
            .root
            .as_ref()
            .ok_or(Error::Integrity)?
            .directory
            .as_fd())
    }
}

#[cfg(test)]
#[path = "snapshot_dependency_materialization_tests.rs"]
mod tests;
