//! Closed native repository-history/commit/journal operations. No caller read
//! callback or CLI fallback can earn the original process-free read proof.
use super::*;
use codeswitch_workspace::source_control::{
    CommitDiff, CommitFiles, HistoryCursor, HistoryPage, ManagedWorktree, NativeGitRead,
};
#[derive(Clone, Serialize)]
pub enum ScmRepositoryRequest {
    History {
        scope: ScmScope,
        cursor: Option<HistoryCursor>,
        limit: usize,
    },
    CommitFiles {
        scope: ScmScope,
        commit: String,
        parent: Option<String>,
    },
    CommitDiff {
        scope: ScmScope,
        commit: String,
        parent: Option<String>,
        path: String,
    },
    WorktreeRecords {
        scope: ScmScope,
    },
}
impl ScmRepositoryRequest {
    pub fn scope(&self) -> &ScmScope {
        match self {
            Self::History { scope, .. }
            | Self::CommitFiles { scope, .. }
            | Self::CommitDiff { scope, .. }
            | Self::WorktreeRecords { scope } => scope,
        }
    }
}
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScmScoped<T: Serialize> {
    pub project_id: Uuid,
    pub repository_id: String,
    #[serde(flatten)]
    pub data: T,
}
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScmWorktreeRecords {
    pub records: Vec<ManagedWorktree>,
}
#[derive(Debug, PartialEq, Eq)]
pub enum ScmRepositoryValue {
    History(ScmScoped<HistoryPage>),
    CommitFiles(ScmScoped<CommitFiles>),
    CommitDiff(ScmScoped<CommitDiff>),
    WorktreeRecords(ScmScoped<ScmWorktreeRecords>),
}
pub struct ScmRepositoryRead {
    access: Access,
    launches: GitLaunchObservation,
    request: ScmRepositoryRequest,
    repository: GitRepository,
    selected: codeswitch_workspace::source_control::ScmWorkingCopy,
    value: ScmRepositoryValue,
}
fn selected(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &ScmScope,
) -> Result<(
    GitRepository,
    codeswitch_workspace::source_control::ScmWorkingCopy,
)> {
    let project = catalog::project(service, session, scope)?;
    let (repository, copies) = catalog::resolve(service, session, &NativeGitRead, &project, scope)?;
    let selected = copies
        .into_iter()
        .find(|copy| copy.id == repository.id())
        .ok_or_else(invalid)?;
    if std::path::Path::new(&selected.path) != repository.root() {
        return Err(invalid());
    }
    Ok((repository, selected))
}
fn content(
    request: &ScmRepositoryRequest,
    repository: &GitRepository,
) -> Result<ScmRepositoryValue> {
    let project_id = request.scope().expected_project_id;
    let repository_id = repository.id().to_owned();
    Ok(match request {
        ScmRepositoryRequest::History { cursor, limit, .. } => {
            ScmRepositoryValue::History(ScmScoped {
                project_id,
                repository_id,
                data: NativeGitRead
                    .history_page(repository, cursor.as_ref(), *limit)
                    .map_err(git_error)?,
            })
        }
        ScmRepositoryRequest::CommitFiles { commit, parent, .. } => {
            ScmRepositoryValue::CommitFiles(ScmScoped {
                project_id,
                repository_id,
                data: NativeGitRead
                    .commit_files(repository, commit, parent.as_deref())
                    .map_err(git_error)?,
            })
        }
        ScmRepositoryRequest::CommitDiff {
            commit,
            parent,
            path,
            ..
        } => ScmRepositoryValue::CommitDiff(ScmScoped {
            project_id,
            repository_id,
            data: NativeGitRead
                .commit_diff(repository, commit, parent.as_deref(), path)
                .map_err(git_error)?,
        }),
        ScmRepositoryRequest::WorktreeRecords { .. } => {
            ScmRepositoryValue::WorktreeRecords(ScmScoped {
                project_id,
                repository_id,
                data: ScmWorktreeRecords {
                    records: NativeGitRead
                        .managed_worktrees(repository)
                        .map_err(git_error)?,
                },
            })
        }
    })
}
impl CoordinatorService {
    pub fn observe_source_control_repository(
        &self,
        session: &CoreSession,
        request: &ScmRepositoryRequest,
    ) -> Result<ScmRepositoryRead> {
        let launches = GitLaunchObservation::begin();
        let access = Access::capture(self, session, request.scope())?;
        let (repository, first) = selected(self, session, request.scope())?;
        let value = content(request, &repository)?;
        let (last_repo, last) = selected(self, session, request.scope())?;
        if first != last
            || repository.id() != last_repo.id()
            || repository.root() != last_repo.root()
        {
            return Err(invalid());
        }
        access.revalidate(self, session)?;
        Ok(ScmRepositoryRead {
            access,
            launches,
            request: request.clone(),
            repository,
            selected: first,
            value,
        })
    }
}
impl ScmRepositoryRead {
    /// Only fill the fixed response slot: no wait, executor wake/drop or nested
    /// Store work while the dispatch guard is held.
    pub fn publish_process_free<T>(
        self,
        service: &CoordinatorService,
        session: &CoreSession,
        publish: impl FnOnce(ScmRepositoryValue, ProcessFreeScmRead) -> T,
    ) -> Result<T> {
        let gate = service.store.dispatch_guard().map_err(persist)?;
        self.access
            .revalidate_with_dispatch(service, &gate, session)?;
        let (repository, current) = selected(service, session, self.request.scope())?;
        if current != self.selected
            || repository.id() != self.repository.id()
            || repository.root() != self.repository.root()
        {
            return Err(invalid());
        }
        let exact = match &self.value {
            ScmRepositoryValue::History(value) => {
                NativeGitRead
                    .history_token(&repository)
                    .map_err(git_error)?
                    == value.data.refs_token
            }
            _ => content(&self.request, &repository)? == self.value,
        };
        if !exact {
            return Err(Error::Permission(
                "Git content changed. Refresh this read.".into(),
            ));
        }
        self.access
            .revalidate_with_dispatch(service, &gate, session)?;
        let proof = ProcessFreeScmRead {
            _original_interval: self.launches.finish().ok_or_else(|| {
                Error::InvalidState("Original Git read remains unresolved.".into())
            })?,
        };
        Ok(publish(self.value, proof))
    }
}
