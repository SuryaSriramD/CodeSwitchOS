//! Fixed current working-copy list. Its actual original interval covers every
//! selected-copy, catalog and final publication read; no CLI fallback exists.
use super::*;
use crate::working_copy::{ResolvedWorkingCopy, WorkingCopyBinding};
use codeswitch_workspace::source_control::{NativeGitRead, ScmWorkingCopy};

#[derive(Clone, Serialize)]
pub struct ScmWorkingCopiesRequest {
    pub scope: ScmScope,
    pub working_copy: Option<WorkingCopyBinding>,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScmWorkingCopies {
    pub project_id: Uuid,
    pub working_copies: Vec<ScmWorkingCopy>,
}
pub struct ScmWorkingCopiesRead {
    access: Access,
    launches: GitLaunchObservation,
    request: ScmWorkingCopiesRequest,
    selected: ResolvedWorkingCopy,
    value: ScmWorkingCopies,
}
fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &ScmWorkingCopiesRequest,
) -> Result<ResolvedWorkingCopy> {
    if request.scope.repository_id != "original"
        || request
            .working_copy
            .as_ref()
            .is_some_and(|copy| copy.project_id != request.scope.expected_project_id)
    {
        return Err(Error::Permission(
            "The selected working copy changed. Refresh the workspace.".into(),
        ));
    }
    let value = service.resolve_working_copy_process_free(
        session,
        request.scope.expected_project_id,
        request
            .working_copy
            .as_ref()
            .map_or("original", |copy| copy.working_copy_id.as_str()),
    )?;
    if request
        .working_copy
        .as_ref()
        .is_some_and(|copy| copy != &value.binding)
    {
        return Err(Error::Permission(
            "The selected working copy changed. Refresh the workspace.".into(),
        ));
    }
    Ok(value)
}
impl ScmWorkingCopiesRead {
    /// Fixed one-use slot publication only; never wake/drop executor hooks,
    /// invoke nested Store work, or retain this proof for a later IPC.
    pub fn publish_process_free<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmWorkingCopies, ProcessFreeScmRead) -> T,
    ) -> Result<T> {
        let dispatch = service.store.dispatch_guard().map_err(persist)?;
        self.access
            .revalidate_with_dispatch(service, &dispatch, session)?;
        let current = selected(service, session, &self.request)?;
        if current.binding != self.selected.binding
            || current.root != self.selected.root
            || service.working_copies_content(session, &self.request.scope, &NativeGitRead)?
                != self.value.working_copies
        {
            return Err(Error::Permission(
                "Working copies changed. Refresh the workspace.".into(),
            ));
        }
        self.access
            .revalidate_with_dispatch(service, &dispatch, session)?;
        let proof = ProcessFreeScmRead { _original_interval: self.launches.finish().ok_or_else(|| Error::InvalidState(
            "This working-copy read could not finish safely. Its original work remains available for recovery.".into()))? };
        Ok(publish(self.value, proof))
    }
}
impl CoordinatorService {
    pub fn observe_source_control_working_copies(
        &self,
        session: &CoreSession,
        request: &ScmWorkingCopiesRequest,
    ) -> Result<ScmWorkingCopiesRead> {
        let launches = GitLaunchObservation::begin();
        let access = Access::capture(self, session, &request.scope)?;
        let first = selected(self, session, request)?;
        let working_copies =
            self.working_copies_content(session, &request.scope, &NativeGitRead)?;
        let last = selected(self, session, request)?;
        if first.binding != last.binding || first.root != last.root {
            return Err(Error::Permission(
                "Working copies changed. Refresh the workspace.".into(),
            ));
        }
        access.revalidate(self, session)?;
        Ok(ScmWorkingCopiesRead {
            access,
            launches,
            request: request.clone(),
            selected: first,
            value: ScmWorkingCopies {
                project_id: request.scope.expected_project_id,
                working_copies,
            },
        })
    }
}
