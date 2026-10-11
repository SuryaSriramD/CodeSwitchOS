//! Fixed native repository reads share the retained original SCM worker.
use super::DesktopState;
use codeswitch_orchestrator::source_control::{
    ScmRepositoryRequest, ScmRepositoryValue, ScmScope, ScmScoped, ScmWorktreeRecords,
};
use codeswitch_workspace::source_control::{CommitDiff, CommitFiles, HistoryCursor, HistoryPage};
use serde::Deserialize;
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
async fn read(
    state: State<'_, DesktopState>,
    request: ScmRepositoryRequest,
) -> Result<ScmRepositoryValue, String> {
    let (original, runtime) = crate::source_control::prepare_read(
        &state,
        &crate::native_activity::scm_read::Request::Repository(request.clone()),
    )?;
    crate::native_activity::scm_read::repository(original, &runtime, request).await
}
#[tauri::command]
pub async fn get_git_history(
    state: State<'_, DesktopState>,
    request: HistoryRequest,
) -> Result<ScmScoped<HistoryPage>, String> {
    match read(
        state,
        ScmRepositoryRequest::History {
            scope: request.scope,
            cursor: request.cursor,
            limit: request.limit,
        },
    )
    .await?
    {
        ScmRepositoryValue::History(value) => Ok(value),
        _ => Err("Original Git history read remains unresolved".into()),
    }
}
#[tauri::command]
pub async fn get_git_commit_files(
    state: State<'_, DesktopState>,
    request: CommitRequest,
) -> Result<ScmScoped<CommitFiles>, String> {
    match read(
        state,
        ScmRepositoryRequest::CommitFiles {
            scope: request.scope,
            commit: request.commit,
            parent: request.parent,
        },
    )
    .await?
    {
        ScmRepositoryValue::CommitFiles(value) => Ok(value),
        _ => Err("Original Git commit read remains unresolved".into()),
    }
}
#[tauri::command]
pub async fn get_git_commit_diff(
    state: State<'_, DesktopState>,
    request: DiffRequest,
) -> Result<ScmScoped<CommitDiff>, String> {
    match read(
        state,
        ScmRepositoryRequest::CommitDiff {
            scope: request.scope,
            commit: request.commit,
            parent: request.parent,
            path: request.path,
        },
    )
    .await?
    {
        ScmRepositoryValue::CommitDiff(value) => Ok(value),
        _ => Err("Original Git commit read remains unresolved".into()),
    }
}
#[tauri::command]
pub async fn get_git_worktree_records(
    state: State<'_, DesktopState>,
    request: ScmScope,
) -> Result<ScmScoped<ScmWorktreeRecords>, String> {
    match read(
        state,
        ScmRepositoryRequest::WorktreeRecords { scope: request },
    )
    .await?
    {
        ScmRepositoryValue::WorktreeRecords(value) => Ok(value),
        _ => Err("Original Git worktree read remains unresolved".into()),
    }
}
