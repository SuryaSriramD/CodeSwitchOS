//! Metadata-only IPC. Credential entry belongs exclusively to native AppKit.
use crate::{native_activity::external_credential as native, DesktopState};
use codeswitch_orchestrator::external_connections::github::GithubReadConfiguration;
use serde::Deserialize;
use tauri::State;
use uuid::Uuid;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RepositoryInput {
    owner: String,
    repository: String,
}
#[tauri::command]
pub(crate) fn prepare_github_connection(
    state: State<'_, DesktopState>,
    request: RepositoryInput,
) -> Result<native::View, String> {
    let configuration =
        GithubReadConfiguration::for_repository(&request.owner, &request.repository)
            .map_err(|_| "Choose a valid GitHub owner and repository.".to_string())?;
    native::prepare(&state.native_activity, configuration, || {
        state.startup.runtime()
    })
}
#[tauri::command]
pub(crate) fn submit_github_connection_setup(
    state: State<'_, DesktopState>,
    app: tauri::AppHandle,
    original: Uuid,
) -> Result<native::View, String> {
    native::submit(&state.native_activity, original, app)
}
#[tauri::command]
pub(crate) fn github_connection_setup_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<native::View, String> {
    native::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_connection_setups(
    state: State<'_, DesktopState>,
) -> Result<Vec<native::View>, String> {
    native::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_connection_setup(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    native::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn preview_github_project_consent(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::external_connections::grant::GrantSelection,
) -> Result<crate::native_activity::external_grant::View, String> {
    crate::native_activity::external_grant::prepare(&state.native_activity, request)
}
#[tauri::command]
pub(crate) fn approve_github_project_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
    digest: String,
) -> Result<crate::native_activity::external_grant::View, String> {
    crate::native_activity::external_grant::approve(&state.native_activity, original, &digest)
}
#[tauri::command]
pub(crate) fn github_project_consent_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_grant::View, String> {
    crate::native_activity::external_grant::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_project_consents(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::external_grant::View>, String> {
    crate::native_activity::external_grant::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_project_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::external_grant::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn inspect_github_project_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_grant::View, String> {
    crate::native_activity::external_grant::inspect(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn prepare_github_broker(
    state: State<'_, DesktopState>,
    approval_original: Uuid,
) -> Result<crate::native_activity::external_broker::View, String> {
    crate::native_activity::external_broker::prepare(&state.native_activity, approval_original)
}
#[tauri::command]
pub(crate) fn start_github_broker(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_broker::View, String> {
    crate::native_activity::external_broker::start(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn github_broker_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_broker::View, String> {
    crate::native_activity::external_broker::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_brokers(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::external_broker::View>, String> {
    crate::native_activity::external_broker::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_broker(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::external_broker::stop(&state.native_activity, original)
}
#[tauri::command]
pub(crate) async fn prepare_github_read(
    state: State<'_, DesktopState>,
    original: Uuid,
    request: codeswitch_orchestrator::external_connections::broker::ReadToolRequest,
) -> Result<codeswitch_orchestrator::external_connections::broker::ActionStatus, String> {
    crate::native_activity::external_broker::prepare_read(&state.native_activity, original, request)
        .await
}
#[tauri::command]
pub(crate) async fn submit_github_read(
    state: State<'_, DesktopState>,
    original: Uuid,
    action: Uuid,
) -> Result<codeswitch_orchestrator::external_connections::broker::ActionStatus, String> {
    crate::native_activity::external_broker::submit(&state.native_activity, original, action).await
}
#[tauri::command]
pub(crate) fn cancel_github_read(
    state: State<'_, DesktopState>,
    original: Uuid,
    action: Uuid,
) -> Result<(), String> {
    crate::native_activity::external_broker::cancel_action(&state.native_activity, original, action)
}

#[tauri::command]
pub(crate) fn prepare_github_history_read(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::external_connections::history::HistoryRequest,
) -> Result<crate::native_activity::external_history::View, String> {
    let runtime = state.startup.runtime()?;
    crate::native_activity::external_history::prepare(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) async fn read_github_history(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<codeswitch_orchestrator::external_connections::history::HistoryValue, String> {
    crate::native_activity::external_history::read(&state.native_activity, original).await
}
#[tauri::command]
pub(crate) fn github_history_read_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_history::View, String> {
    crate::native_activity::external_history::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn cancel_github_history_read(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::external_history::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn get_github_history_reads(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::external_history::View>, String> {
    crate::native_activity::external_history::list(&state.native_activity)
}

#[tauri::command]
pub(crate) fn prepare_github_publication_preview(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::external_connections::publication::PublicationSelection,
) -> Result<crate::native_activity::external_publication::View, String> {
    let runtime = state.startup.runtime()?;
    crate::native_activity::external_publication::prepare(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) async fn capture_github_publication_preview(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<codeswitch_orchestrator::external_connections::publication::PublicationPreview, String>
{
    crate::native_activity::external_publication::capture(&state.native_activity, original).await
}
#[tauri::command]
pub(crate) fn github_publication_preview_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::external_publication::View, String> {
    crate::native_activity::external_publication::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_publication_previews(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::external_publication::View>, String> {
    crate::native_activity::external_publication::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_publication_preview(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::external_publication::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn prepare_github_publication_credential(
    state: State<'_, DesktopState>,
    request: RepositoryInput,
) -> Result<crate::native_activity::github_publication_credential::View, String> {
    let configuration =
        codeswitch_orchestrator::external_connections::publication_profile::GithubPublicationConfiguration::for_repository(&request.owner, &request.repository)
            .map_err(|_| "Choose a valid GitHub owner and repository.".to_string())?;
    crate::native_activity::github_publication_credential::prepare(
        &state.native_activity,
        configuration,
        || state.startup.runtime(),
    )
}
#[tauri::command]
pub(crate) fn submit_github_publication_credential(
    state: State<'_, DesktopState>,
    app: tauri::AppHandle,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_credential::View, String> {
    crate::native_activity::github_publication_credential::submit(
        &state.native_activity,
        original,
        app,
    )
}
#[tauri::command]
pub(crate) fn github_publication_credential_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_credential::View, String> {
    crate::native_activity::github_publication_credential::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_publication_credentials(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::github_publication_credential::View>, String> {
    crate::native_activity::github_publication_credential::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_publication_credential(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::github_publication_credential::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn preview_github_publication_consent(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::external_connections::publication_grant::GrantSelection,
) -> Result<crate::native_activity::github_publication_grant::View, String> {
    crate::native_activity::github_publication_grant::prepare(&state.native_activity, request)
}
#[tauri::command]
pub(crate) fn approve_github_publication_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
    digest: String,
) -> Result<crate::native_activity::github_publication_grant::View, String> {
    crate::native_activity::github_publication_grant::approve(
        &state.native_activity,
        original,
        &digest,
    )
}
#[tauri::command]
pub(crate) fn github_publication_consent_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_grant::View, String> {
    crate::native_activity::github_publication_grant::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_publication_consents(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::github_publication_grant::View>, String> {
    crate::native_activity::github_publication_grant::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_publication_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::github_publication_grant::stop(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn inspect_github_publication_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_grant::View, String> {
    crate::native_activity::github_publication_grant::inspect(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn revoke_github_publication_consent(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_grant::View, String> {
    crate::native_activity::github_publication_grant::revoke(&state.native_activity, original)
}

#[tauri::command]
pub(crate) fn prepare_github_publication_workflow(
    state: State<'_, DesktopState>,
    request: crate::native_activity::github_publication_workflow::Selection,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::prepare(&state.native_activity, request)
}
#[tauri::command]
pub(crate) fn github_publication_workflow_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_publication_workflows(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::github_publication_workflow::View>, String> {
    crate::native_activity::github_publication_workflow::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn approve_github_publication_content(
    state: State<'_, DesktopState>,
    original: Uuid,
    digest: String,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::approve(
        &state.native_activity,
        original,
        digest,
    )
}
#[tauri::command]
pub(crate) fn activate_github_publication_workflow(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::activate(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn cancel_github_publication_workflow(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::github_publication_workflow::stop(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn prepare_github_publication_action(
    state: State<'_, DesktopState>,
    original: Uuid,
    after: Option<Uuid>,
    reconciliation: bool,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::prepare_action(
        &state.native_activity,
        original,
        after,
        reconciliation,
    )
}
#[tauri::command]
pub(crate) fn submit_github_publication_action(
    state: State<'_, DesktopState>,
    original: Uuid,
    action: Uuid,
) -> Result<crate::native_activity::github_publication_workflow::View, String> {
    crate::native_activity::github_publication_workflow::submit_action(
        &state.native_activity,
        original,
        action,
    )
}

#[tauri::command]
pub(crate) fn prepare_github_issue_task(
    state: State<'_, DesktopState>,
    request: crate::native_activity::github_issue_task::Selection,
) -> Result<crate::native_activity::github_issue_task::View, String> {
    let runtime = state.startup.runtime()?;
    crate::native_activity::github_issue_task::prepare(&state.native_activity, &runtime, request)
}
#[tauri::command]
pub(crate) fn submit_github_issue_task(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_issue_task::View, String> {
    crate::native_activity::github_issue_task::submit(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn github_issue_task_status(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<crate::native_activity::github_issue_task::View, String> {
    crate::native_activity::github_issue_task::status(&state.native_activity, original)
}
#[tauri::command]
pub(crate) fn get_github_issue_tasks(
    state: State<'_, DesktopState>,
) -> Result<Vec<crate::native_activity::github_issue_task::View>, String> {
    crate::native_activity::github_issue_task::list(&state.native_activity)
}
#[tauri::command]
pub(crate) fn cancel_github_issue_task(
    state: State<'_, DesktopState>,
    original: Uuid,
) -> Result<(), String> {
    crate::native_activity::github_issue_task::stop(&state.native_activity, original)
}
