//! Desktop access to the existing project's durable task and shared-context records.
//! The renderer can propose tasks and user notes, but cannot mint scheduling claims,
//! report worker completion, or gain filesystem/runtime authority through this API.
use super::{DesktopRuntime, DesktopState};
use codeswitch_orchestrator::{
    development_orchestration::{
        DevelopmentCommand, DevelopmentContextPage, DevelopmentGraph, DevelopmentScope,
    },
    execution::CoreSession,
    service::CoordinatorService,
};
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use tauri::State;
use uuid::Uuid;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphRequest {
    project_id: Uuid,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ContextRequest {
    scope: DevelopmentScope,
    after_sequence: u64,
    limit: usize,
}

struct Backend {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    // Retain the application's single store owner until the blocking operation ends,
    // including when its renderer goes away before receiving a reply.
    _application_lock: crate::application_lock::ApplicationLockLease,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConcurrencyRequest {
    limit: usize,
}

#[tauri::command]
pub async fn get_project_activity(
    state: State<'_, DesktopState>,
    request: GraphRequest,
) -> Result<codeswitch_orchestrator::project_activity::ProjectActivityView, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        owner
            .service
            .project_activity(&owner.session, request.project_id)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Project activity could not be read".to_string())?
}

#[tauri::command]
pub async fn set_project_concurrency(
    state: State<'_, DesktopState>,
    request: ConcurrencyRequest,
) -> Result<(), String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        owner
            .service
            .set_project_concurrency_limit(&owner.session, request.limit)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Concurrency preference could not be saved".to_string())?
}

fn backend(runtime: &Arc<Mutex<DesktopRuntime>>) -> Result<Backend, String> {
    let runtime = runtime
        .lock()
        .map_err(|_| "Project tasks are unavailable")?;
    Ok(Backend {
        service: Arc::clone(&runtime.service),
        session: Arc::clone(&runtime.execution_session),
        _application_lock: runtime
            ._application_lock
            .try_clone()
            .map_err(|_| "Application ownership could not be retained")?,
    })
}

fn graph(
    service: &CoordinatorService,
    session: &CoreSession,
    request: GraphRequest,
) -> Result<DevelopmentGraph, String> {
    let catalog = service
        .project_catalog(session)
        .map_err(|e| e.to_string())?;
    if catalog.selected_project_id != Some(request.project_id) {
        return Err("The selected project changed. Reopen its tasks to continue.".into());
    }
    service
        .development_graph(
            session,
            &DevelopmentScope {
                expected_project_id: request.project_id,
                expected_project_revision: catalog.project_revision,
            },
        )
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_development_graph(
    state: State<'_, DesktopState>,
    request: GraphRequest,
) -> Result<DevelopmentGraph, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        graph(&owner.service, &owner.session, request)
    })
    .await
    .map_err(|_| "Project tasks could not be read".to_string())?
}

#[tauri::command]
pub async fn update_development_graph(
    state: State<'_, DesktopState>,
    request: DevelopmentCommand,
) -> Result<DevelopmentGraph, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        let graph=owner
            .service
            .update_development_graph(&owner.session, &request)
            .map_err(|e| e.to_string())?;
        if let codeswitch_orchestrator::development_orchestration::DevelopmentOperation::AppendContext {text,..}=&request.operation {
            owner.service.publish_project_decision_once(&owner.session,request.scope.expected_project_id,&request.command_id,text).map_err(|e|e.to_string())?;
        }
        Ok(graph)
    })
    .await
    .map_err(|_| {
        "The task update reply was interrupted. Refresh before making another change.".to_string()
    })?
}

#[tauri::command]
pub async fn get_development_context(
    state: State<'_, DesktopState>,
    request: ContextRequest,
) -> Result<DevelopmentContextPage, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let owner = backend(&runtime)?;
        owner
            .service
            .development_context(
                &owner.session,
                &request.scope,
                request.after_sequence,
                request.limit,
            )
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|_| "Shared context could not be read".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use codeswitch_orchestrator::{
        development_orchestration::{DevelopmentOperation, DevelopmentProvenance},
        Actor, Command, Operation,
    };
    use codeswitch_storage::Store;

    #[test]
    fn desktop_graph_is_bound_to_selected_project_and_current_revision() {
        let dir = tempfile::tempdir().unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[97; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let state = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Desktop task fixture".into(),
                    root_path: dir.path().to_string_lossy().into_owned(),
                },
            })
            .unwrap();
        let project_id = state.project.unwrap().id.parse().unwrap();
        let view = graph(&service, &session, GraphRequest { project_id }).unwrap();
        assert_eq!(view.scope.expected_project_revision, state.revision);
        assert!(!view.execution_available);
        assert!(graph(
            &service,
            &session,
            GraphRequest {
                project_id: Uuid::new_v4()
            }
        )
        .is_err());
        let saved = service
            .update_development_graph(
                &session,
                &DevelopmentCommand {
                    command_id: Uuid::new_v4().to_string(),
                    scope: view.scope.clone(),
                    expected_revision: view.revision,
                    operation: DevelopmentOperation::AppendContext {
                        task_id: None,
                        text: "Use the existing app shell.".into(),
                    },
                },
            )
            .unwrap();
        assert_eq!(saved.context[0].provenance, DevelopmentProvenance::User);
        assert_eq!(
            graph(&service, &session, GraphRequest { project_id })
                .unwrap()
                .context[0]
                .text,
            "Use the existing app shell."
        );
    }

    #[test]
    fn renderer_cannot_submit_worker_claims_reports_or_forge_note_provenance() {
        let scope = serde_json::json!({ "expectedProjectId": Uuid::new_v4(), "expectedProjectRevision": 1 });
        for operation in [
            serde_json::json!({ "kind": "reserveTasks", "limit": 2 }),
            serde_json::json!({ "kind": "reportTask", "status": "completed" }),
            serde_json::json!({ "kind": "appendContext", "taskId": null, "text": "Spoofed", "provenance": { "kind": "scheduler" } }),
        ] {
            let command = serde_json::json!({ "commandId": "fixture", "scope": scope, "expectedRevision": 0, "operation": operation });
            assert!(serde_json::from_value::<DevelopmentCommand>(command).is_err());
        }
    }
}
