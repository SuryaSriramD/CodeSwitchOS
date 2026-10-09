//! Original project/Core binding for bounded synchronous filesystem mutations.
//! Neither this gate nor historical context can allocate or adopt a workspace.
use super::*;
use crate::{execution::CoreSession, service::CoordinatorService};
use codeswitch_storage::DispatchGuard;
use codeswitch_workspace::{SnapshotMutationGate, SnapshotMutationGuard, SnapshotMutationKind};

pub(crate) struct ProjectMaterializationGate<'a> {
    coordinator: &'a CoordinatorService,
    core: CoreSession,
    project: Uuid,
    original: ActiveProjectFence,
}
impl<'a> ProjectMaterializationGate<'a> {
    #[cfg(test)]
    pub(crate) fn capture(
        coordinator: &'a CoordinatorService,
        core: &CoreSession,
        project: Uuid,
    ) -> Result<Self> {
        let _gate = coordinator.store.dispatch_guard().map_err(fail)?;
        crate::working_copy::check_session(coordinator, core)?;
        let original = active_project_fence(&coordinator.store, project)?;
        Ok(Self {
            coordinator,
            core: core.clone(),
            project,
            original,
        })
    }
    pub(crate) fn from_original(
        coordinator: &'a CoordinatorService,
        core: &CoreSession,
        project: Uuid,
        original: &ActiveProjectFence,
    ) -> Result<Self> {
        if original.projection_guard.key != project_lifecycle_key(project) {
            return Err(Error::Permission(
                "Materialization lifecycle belongs to another project.".into(),
            ));
        }
        Ok(Self {
            coordinator,
            core: core.clone(),
            project,
            original: original.clone(),
        })
    }
}
struct HeldMutation<'a> {
    _guard: DispatchGuard<'a>,
}
impl SnapshotMutationGuard for HeldMutation<'_> {}
impl SnapshotMutationGate for ProjectMaterializationGate<'_> {
    fn enter(
        &self,
        _kind: SnapshotMutationKind,
    ) -> codeswitch_workspace::Result<Box<dyn SnapshotMutationGuard + '_>> {
        let retained = (|| -> Result<HeldMutation<'_>> {
            let guard = self.coordinator.store.dispatch_guard().map_err(fail)?;
            crate::working_copy::check_session(self.coordinator, &self.core)?;
            let now = active_project_fence(&self.coordinator.store, self.project)?;
            if now.generation != self.original.generation
                || now.projection_guard.expected_revision
                    != self.original.projection_guard.expected_revision
            {
                return Err(Error::Permission(
                    "Project lifecycle changed during materialization.".into(),
                ));
            }
            Ok(HeldMutation { _guard: guard })
        })()
        .map_err(|error| codeswitch_workspace::Error::Unsupported(error.to_string()))?;
        Ok(Box::new(retained))
    }
}
fn fail(error: impl std::fmt::Display) -> Error {
    Error::Persistence(error.to_string())
}

#[cfg(test)]
#[path = "project_lifecycle_materialization_tests.rs"]
mod tests;
