//! One actual history IPC. Immutable page bytes are bound to the selected
//! native copy and current access at their guarded one-use publication.
use super::*;
use crate::working_copy::WorkingCopyBinding;
use codeswitch_workspace::source_control::{HistoryCursor, HistoryPage, NativeGitRead};
#[derive(Clone, Serialize)]
pub struct ScmHistoryRequest {
    pub scope: ScmScope,
    pub working_copy: Option<WorkingCopyBinding>,
    pub cursor: Option<HistoryCursor>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScmHistory {
    pub project_id: Uuid,
    pub working_copy: WorkingCopyBinding,
    pub repository_id: String,
    #[serde(flatten)]
    pub page: HistoryPage,
}
pub struct ScmHistoryRead {
    access: Access,
    launches: GitLaunchObservation,
    request: ScmHistoryRequest,
    repository: GitRepository,
    value: ScmHistory,
}
impl ScmHistoryRequest {
    fn selected(&self) -> ScmWorkingCopiesRequest {
        ScmWorkingCopiesRequest {
            scope: self.scope.clone(),
            working_copy: self.working_copy.clone(),
        }
    }
}
impl ScmHistoryRead {
    /// Fixed response-slot callback only; no wait, reentrant native work or
    /// executor hook invocation/drop while this guard is held.
    pub fn publish_process_free<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmHistory, ProcessFreeScmRead) -> T,
    ) -> Result<T> {
        let gate = service.store.dispatch_guard().map_err(persist)?;
        self.access
            .revalidate_with_dispatch(service, &gate, session)?;
        let selected = working_copies::selected(service, session, &self.request.selected())?;
        if selected.binding != self.value.working_copy
            || selected.root != self.repository.root()
            || NativeGitRead.open(&selected.root).map_err(git_error)?.id() != self.repository.id()
            || NativeGitRead
                .history_token(&self.repository)
                .map_err(git_error)?
                != self.value.page.refs_token
        {
            return Err(Error::Permission(
                "Repository history changed. Refresh the graph before continuing.".into(),
            ));
        }
        self.access
            .revalidate_with_dispatch(service, &gate, session)?;
        let proof=ProcessFreeScmRead {_original_interval:self.launches.finish().ok_or_else(||Error::InvalidState("This history read could not finish safely. Its original work remains available for recovery.".into()))?};
        Ok(publish(self.value, proof))
    }
}
impl CoordinatorService {
    pub fn observe_source_control_history(
        &self,
        session: &CoreSession,
        request: &ScmHistoryRequest,
    ) -> Result<ScmHistoryRead> {
        let launches = GitLaunchObservation::begin();
        let access = Access::capture(self, session, &request.scope)?;
        let first = working_copies::selected(self, session, &request.selected())?;
        let repository = NativeGitRead.open(&first.root).map_err(git_error)?;
        let page = NativeGitRead
            .history_page(&repository, request.cursor.as_ref(), 100)
            .map_err(git_error)?;
        let last = working_copies::selected(self, session, &request.selected())?;
        if first.binding != last.binding || first.root != last.root {
            return Err(Error::Permission(
                "Working copy changed. Refresh history before continuing.".into(),
            ));
        }
        access.revalidate(self, session)?;
        Ok(ScmHistoryRead {
            access,
            launches,
            request: request.clone(),
            value: ScmHistory {
                project_id: request.scope.expected_project_id,
                working_copy: first.binding,
                repository_id: repository.id().to_owned(),
                page,
            },
            repository,
        })
    }
}
