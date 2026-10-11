//! Read-only content, never an operation/lease or permission to replay Git.
//! A native observation retains its original access snapshot. Slow Git runs
//! outside dispatch; final checked publication fills one response slot while
//! dispatch is held. It supplies no filesystem/process quiescence proof.
use super::*;
use crate::project_lifecycle::{active_project_fence, ActiveProjectFence};
use codeswitch_workspace::source_control::{GitLaunchObservation, NoGitLaunches};

/// A fixed native status/diff/working-copy/history call graph completed without entering the Git
/// launcher on this original thread. Not a generic process/descendant proof.
/// No public constructor, Clone, Send or persistence representation.
pub struct ProcessFreeScmRead {
    _original_interval: NoGitLaunches,
}

struct Access {
    service: usize,
    scope: ScmScope,
    core_revision: u64,
    catalog_revision: u64,
    catalog_project_revision: u64,
    selected: serde_json::Value,
    lifecycle: ActiveProjectFence,
}
/// No Clone/Serde/public fields: only the actual source read creates this queued
/// observation. Its original service and current access must still match.
pub struct ScmStatusRead {
    access: Access,
    launches: GitLaunchObservation,
    value: ScmStatus,
}
pub struct ScmDiffRead {
    access: Access,
    launches: GitLaunchObservation,
    value: ScmDiff,
}
impl Access {
    fn capture(
        service: &CoordinatorService,
        session: &CoreSession,
        scope: &ScmScope,
    ) -> Result<Self> {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        Self::capture_with_dispatch(service, &dispatch, session, scope)
    }
    fn capture_with_dispatch(
        service: &CoordinatorService,
        dispatch: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
        scope: &ScmScope,
    ) -> Result<Self> {
        service
            .store
            .validate_dispatch_guard(dispatch)
            .map_err(persist)?;
        let core_revision = crate::working_copy::check_session(service, session)?;
        let selected = catalog::project(service, session, scope)?;
        let catalog = service.project_catalog(session)?;
        if !catalog
            .projects
            .iter()
            .any(|p| p.id == scope.expected_project_id.to_string())
        {
            return Err(Error::Permission(
                "This Git project is no longer available.".into(),
            ));
        }
        Ok(Self {
            service: service as *const CoordinatorService as usize,
            scope: scope.clone(),
            core_revision,
            catalog_revision: catalog.revision,
            catalog_project_revision: catalog.project_revision,
            selected: serde_json::to_value(selected).map_err(persist)?,
            lifecycle: active_project_fence(&service.store, scope.expected_project_id)?,
        })
    }
    fn revalidate(&self, service: &CoordinatorService, session: &CoreSession) -> Result<()> {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        self.revalidate_with_dispatch(service, &dispatch, session)
    }
    fn revalidate_with_dispatch(
        &self,
        service: &CoordinatorService,
        dispatch: &codeswitch_storage::DispatchGuard,
        session: &CoreSession,
    ) -> Result<()> {
        if self.service != service as *const CoordinatorService as usize {
            return Err(invalid());
        }
        let after = Self::capture_with_dispatch(service, dispatch, session, &self.scope)?;
        if self.core_revision != after.core_revision
            || self.catalog_revision != after.catalog_revision
            || self.catalog_project_revision != after.catalog_project_revision
            || self.selected != after.selected
            || self.lifecycle.generation != after.lifecycle.generation
            || self.lifecycle.projection_guard != after.lifecycle.projection_guard
        {
            return Err(Error::Permission(
                "Git content access changed; refresh this read.".into(),
            ));
        }
        Ok(())
    }
}
impl ScmStatusRead {
    pub fn deliver(self, service: &CoordinatorService, session: &CoreSession) -> Result<ScmStatus> {
        self.publish(service, session, |value| value)
    }
    /// Fixed native response publication only. The callback must only fill its
    /// one-use response slot: no executor wake/drop, wait, filesystem work, or
    /// nested Store call. The worker releases this guard before notifying IPC.
    pub fn publish<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmStatus) -> T,
    ) -> Result<T> {
        self.publish_process_free(service, session, |value, _proof| publish(value))
    }
    /// Same fixed response-slot contract; the proof covers actual resolution,
    /// content read and final access checks on this original worker thread.
    pub fn publish_process_free<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmStatus, ProcessFreeScmRead) -> T,
    ) -> Result<T> {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        self.access
            .revalidate_with_dispatch(service, &dispatch, session)?;
        let proof = ProcessFreeScmRead {
            _original_interval: self.launches.finish().ok_or_else(|| {
                Error::InvalidState(
                    "This Git read could not finish safely. Its original work remains available for recovery.".into(),
                )
            })?,
        };
        Ok(publish(self.value, proof))
    }
}
impl ScmDiffRead {
    pub fn deliver(self, service: &CoordinatorService, session: &CoreSession) -> Result<ScmDiff> {
        self.publish(service, session, |value| value)
    }
    /// Same one-use response publication contract as ScmStatusRead::publish.
    pub fn publish<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmDiff) -> T,
    ) -> Result<T> {
        self.publish_process_free(service, session, |value, _proof| publish(value))
    }
    /// Same fixed response-slot contract; the proof covers actual resolution,
    /// content read and final access checks on this original worker thread.
    pub fn publish_process_free<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmDiff, ProcessFreeScmRead) -> T,
    ) -> Result<T> {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        self.access
            .revalidate_with_dispatch(service, &dispatch, session)?;
        let proof = ProcessFreeScmRead {
            _original_interval: self.launches.finish().ok_or_else(|| {
                Error::InvalidState(
                    "This Git read could not finish safely. Its original work remains available for recovery.".into(),
                )
            })?,
        };
        Ok(publish(self.value, proof))
    }
}
impl CoordinatorService {
    pub fn observe_source_control_status(
        &self,
        session: &CoreSession,
        scope: &ScmScope,
    ) -> Result<ScmStatusRead> {
        let launches = GitLaunchObservation::begin();
        self.recover_status_originals(session, scope)?;
        let access = Access::capture(self, session, scope)?;
        let value = self.source_control_status_content(session, scope)?;
        access.revalidate(self, session)?;
        Ok(ScmStatusRead {
            access,
            launches,
            value,
        })
    }
    /// Existing historical recovery is a distinct pre-content step. Resolve
    /// the selected repository under current access, then hold dispatch through
    /// the final Core/catalog/lifecycle check and exact original recovery.
    /// Only after those owned writes finish does the read capture its snapshot.
    fn recover_status_originals(&self, session: &CoreSession, scope: &ScmScope) -> Result<()> {
        let access = Access::capture(self, session, scope)?;
        // Ordinary status without restarted originals needs no extra Git pass.
        if !current(&self.store, session)?
            .scm_runs
            .values()
            .any(|owner| {
                !owner.finished && owner.unknown && owner.project_id == scope.expected_project_id
            })
        {
            return Ok(());
        }
        let project = catalog::project(self, session, scope)?;
        let engine = codeswitch_workspace::source_control::NativeGitRead;
        let (repository, _) = catalog::resolve(self, session, &engine, &project, scope)?;
        let gate = self.store.dispatch_guard().map_err(persist)?;
        access.revalidate_with_dispatch(self, &gate, session)?;
        let execution = current(&self.store, session)?;
        for owner in execution.scm_runs.values().filter(|owner| {
            !owner.finished && owner.unknown && owner.project_id == scope.expected_project_id
        }) {
            let record = load(&self.store, owner.id)?.ok_or_else(invalid)?;
            if record.view.repository_id == repository.id() {
                self.source_control_operation_with_dispatch(
                    &gate,
                    session,
                    &ScmOperationLookup {
                        scope: ScmScope {
                            repository_id: repository.id().to_owned(),
                            ..scope.clone()
                        },
                        request_id: owner.id,
                    },
                )?
                .ok_or_else(invalid)?;
            }
        }
        Ok(())
    }
    pub fn observe_source_control_diff(
        &self,
        session: &CoreSession,
        request: &ScmDiffRequest,
    ) -> Result<ScmDiffRead> {
        let launches = GitLaunchObservation::begin();
        let access = Access::capture(self, session, &request.scope)?;
        let value = self.source_control_diff_content(session, request)?;
        access.revalidate(self, session)?;
        Ok(ScmDiffRead {
            access,
            launches,
            value,
        })
    }
}

#[path = "../source_control_worktree_read.rs"]
mod working_copies;
pub use working_copies::{ScmWorkingCopies, ScmWorkingCopiesRead, ScmWorkingCopiesRequest};

#[path = "../source_control_history_read.rs"]
mod history;
pub use history::{ScmHistory, ScmHistoryRead, ScmHistoryRequest};

#[path = "../source_control_repository_read.rs"]
mod repository;
pub use repository::{
    ScmRepositoryRead, ScmRepositoryRequest, ScmRepositoryValue, ScmScoped, ScmWorktreeRecords,
};
