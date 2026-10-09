//! Original one-use copy construction using the bounded retained writer.
use super::*;
use crate::{
    RetainedDependencySnapshotMaterializer, SnapshotMaterializationPolicy,
    SnapshotMaterializationRetention, SnapshotMutationGate, VolumeOperationOptions,
};
use uuid::Uuid;

/// Keeps the actual parent, partial files and completed root through failure.
/// Historical copy records cannot construct this owner or retrieve a fresh copy.
pub struct RetainedAgentCopy {
    inner: RetainedDependencySnapshotMaterializer,
    destination: PathBuf,
    prepared_taken: bool,
}
impl RetainedAgentCopy {
    pub fn from_held_parent(
        parent: &Path,
        directory: BorrowedFd<'_>,
        original: Uuid,
    ) -> Result<Self> {
        let inner = RetainedDependencySnapshotMaterializer::from_held_parent(
            parent,
            directory,
            original,
            SnapshotMaterializationPolicy::default(),
        )?;
        Ok(Self {
            inner,
            destination: parent.join(format!("worker-input-{original}")),
            prepared_taken: false,
        })
    }
    pub fn destination(&self) -> &Path {
        &self.destination
    }
    pub fn retention(&self) -> SnapshotMaterializationRetention {
        self.inner.retention()
    }
    pub fn materialize(
        &mut self,
        baseline: &AgentBaseline,
        options: &VolumeOperationOptions,
        gate: &dyn SnapshotMutationGate,
    ) -> Result<()> {
        self.inner
            .materialize_with_gate(baseline.snapshot(), options, gate)?;
        Ok(())
    }
    /// Consumes the only fresh registration result before verification. The
    /// original owner remains retained; lost results cannot issue another one.
    pub fn take_prepared(
        &mut self,
        baseline: &AgentBaseline,
        options: &VolumeOperationOptions,
    ) -> Result<NewAgentCopy> {
        if self.prepared_taken {
            return Err(Error::ReconciliationRequired);
        }
        self.prepared_taken = true;
        let directory = File::from(
            self.inner
                .verified_directory_fd(baseline.snapshot(), options)?
                .try_clone_to_owned()?,
        );
        let repository = self
            .inner
            .observation()
            .ok_or(Error::Integrity)?
            .repository
            .clone();
        if repository.root != self.destination {
            return Err(Error::Integrity);
        }
        Ok(NewAgentCopy {
            repository,
            directory,
        })
    }
}

#[cfg(test)]
#[path = "agent_copy_retained_tests.rs"]
mod tests;
