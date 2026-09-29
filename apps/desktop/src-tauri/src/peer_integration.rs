//! Native adapters keep integration destinations private and hold the app lock
//! for the complete operation, including a detached renderer reply.
use super::DesktopState;
use codeswitch_orchestrator::{
    execution::CoreSession,
    peer_integration::{PeerIntegrationFile, PeerIntegrationView},
    service::CoordinatorService,
};
use codeswitch_storage::BlobStore;
use serde::Deserialize;
use std::{path::Path, sync::Arc};
use tauri::State;
use uuid::Uuid;
#[path = "peer_integration_checks.rs"]
mod checks;
pub use checks::*;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectRequest {
    project_id: Uuid,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PrepareRequest {
    project_id: Uuid,
    run_ids: Vec<Uuid>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileRequest {
    project_id: Uuid,
    id: Uuid,
    path: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApplyRequest {
    project_id: Uuid,
    id: Uuid,
    expected_digest: String,
}

async fn run<T: Send + 'static>(
    state: State<'_, DesktopState>,
    action: impl FnOnce(
            &CoordinatorService,
            &CoreSession,
            &BlobStore,
            &Path,
        ) -> Result<T, codeswitch_orchestrator::Error>
        + Send
        + 'static,
) -> Result<T, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (service, session, blobs, parent, _lock) = {
            let runtime = runtime
                .lock()
                .map_err(|_| "Integration runtime is unavailable.")?;
            (
                Arc::clone(&runtime.service),
                Arc::clone(&runtime.execution_session),
                Arc::clone(&runtime.blobs),
                runtime.workspace_root.join("peer-integrations"),
                runtime
                    ._application_lock
                    .try_clone()
                    .map_err(|e| e.to_string())?,
            )
        };
        action(&service, &session, &blobs, &parent).map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| {
        "Integration reply was interrupted. Refresh saved reviews before continuing.".to_string()
    })?
}
#[tauri::command]
pub async fn get_peer_integrations(
    state: State<'_, DesktopState>,
    request: ProjectRequest,
) -> Result<Vec<PeerIntegrationView>, String> {
    run(state, move |service, session, _, _| {
        checks::reconcile_interrupted(service, session, request.project_id)?;
        service.peer_integrations(session, request.project_id)
    })
    .await
}
#[tauri::command]
pub async fn prepare_peer_integration(
    state: State<'_, DesktopState>,
    request: PrepareRequest,
) -> Result<PeerIntegrationView, String> {
    run(state, move |service, session, blobs, parent| {
        service.prepare_peer_integration(
            session,
            blobs,
            request.project_id,
            &request.run_ids,
            parent,
        )
    })
    .await
}
#[tauri::command]
pub async fn get_peer_integration_file(
    state: State<'_, DesktopState>,
    request: FileRequest,
) -> Result<PeerIntegrationFile, String> {
    run(state, move |service, session, blobs, _| {
        service.peer_integration_file(
            session,
            blobs,
            request.project_id,
            request.id,
            &request.path,
        )
    })
    .await
}
#[tauri::command]
pub async fn apply_peer_integration(
    state: State<'_, DesktopState>,
    request: ApplyRequest,
) -> Result<PeerIntegrationView, String> {
    run(state, move |service, session, blobs, _| {
        service.apply_peer_integration(
            session,
            blobs,
            request.project_id,
            request.id,
            &request.expected_digest,
        )
    })
    .await
}
