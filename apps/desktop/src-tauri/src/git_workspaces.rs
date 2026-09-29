//! Project-scoped commit history. Mutating workspace operations use the existing
//! source-control operation journal rather than a second execution route.
use super::DesktopState;
use codeswitch_orchestrator::{
    execution::CoreSession, service::CoordinatorService, source_control::ScmScope,
};
use codeswitch_workspace::source_control::{
    CommitDiff, CommitFiles, GitEngine, GitRepository, HistoryCursor, HistoryPage,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::State;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryRequest {
    #[serde(flatten)]
    scope: ScmScope,
    cursor: Option<HistoryCursor>,
    limit: usize,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitRequest {
    #[serde(flatten)]
    scope: ScmScope,
    commit: String,
    parent: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffRequest {
    #[serde(flatten)]
    scope: ScmScope,
    commit: String,
    parent: Option<String>,
    path: String,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scoped<T: Serialize> {
    project_id: uuid::Uuid,
    repository_id: String,
    #[serde(flatten)]
    data: T,
}
fn repository(
    service: &CoordinatorService,
    session: &CoreSession,
    scope: &ScmScope,
) -> Result<(GitEngine, GitRepository), String> {
    let status = service
        .source_control_status(session, scope)
        .map_err(|e| e.to_string())?;
    let engine = GitEngine::discover().map_err(|e| e.to_string())?;
    let repo = engine
        .open(std::path::Path::new(&status.git.root_path))
        .map_err(|e| e.to_string())?;
    if repo.id() != status.repository_id {
        return Err("Working copy changed. Refresh its history.".into());
    }
    Ok((engine, repo))
}
async fn inspect<T: Serialize + Send + 'static>(
    state: State<'_, DesktopState>,
    scope: ScmScope,
    read: impl FnOnce(&GitEngine, &GitRepository) -> Result<T, String> + Send + 'static,
) -> Result<Scoped<T>, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (service, session, _application_lock) = {
            let held = runtime
                .lock()
                .map_err(|_| "Project history is unavailable")?;
            (
                Arc::clone(&held.service),
                Arc::clone(&held.execution_session),
                held._application_lock
                    .try_clone()
                    .map_err(|e| e.to_string())?,
            )
        };
        let (engine, repo) = repository(&service, &session, &scope)?;
        let data = read(&engine, &repo)?;
        let (_, current) = repository(&service, &session, &scope)?;
        if current.id() != repo.id() {
            return Err("Working copy changed while reading history".into());
        }
        Ok(Scoped {
            project_id: scope.expected_project_id,
            repository_id: repo.id().into(),
            data,
        })
    })
    .await
    .map_err(|_| "Git history inspection was interrupted".to_string())?
}
#[tauri::command]
pub async fn get_git_history(
    state: State<'_, DesktopState>,
    request: HistoryRequest,
) -> Result<Scoped<HistoryPage>, String> {
    inspect(state, request.scope, move |engine, repo| {
        engine
            .history_page(repo, request.cursor.as_ref(), request.limit)
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
pub async fn get_git_commit_files(
    state: State<'_, DesktopState>,
    request: CommitRequest,
) -> Result<Scoped<CommitFiles>, String> {
    inspect(state, request.scope, move |engine, repo| {
        engine
            .commit_files(repo, &request.commit, request.parent.as_deref())
            .map_err(|e| e.to_string())
    })
    .await
}
#[tauri::command]
pub async fn get_git_commit_diff(
    state: State<'_, DesktopState>,
    request: DiffRequest,
) -> Result<Scoped<CommitDiff>, String> {
    inspect(state, request.scope, move |engine, repo| {
        engine
            .commit_diff(
                repo,
                &request.commit,
                request.parent.as_deref(),
                &request.path,
            )
            .map_err(|e| e.to_string())
    })
    .await
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRecords {
    records: Vec<codeswitch_workspace::source_control::ManagedWorktree>,
}
#[tauri::command]
pub async fn get_git_worktree_records(
    state: State<'_, DesktopState>,
    request: ScmScope,
) -> Result<Scoped<WorktreeRecords>, String> {
    inspect(state, request, |engine, repo| {
        engine
            .managed_worktrees(repo)
            .map(|records| WorktreeRecords { records })
            .map_err(|e| e.to_string())
    })
    .await
}
