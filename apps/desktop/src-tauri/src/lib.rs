mod application_lock;
mod native_activity;
mod startup_resources;
use codeswitch_orchestrator::team_context_preview::{
    TeamContextPreview, TeamContextPreviewRequest, TeamEvidenceRead, TeamEvidenceReadRequest,
};
use codeswitch_orchestrator::team_inbox::{
    RecipientInboxPage, RecipientInboxQuery, ReconcileTeamInboxRequest, TeamInboxIngestionView,
    TeamInboxRecipients,
};
use codeswitch_orchestrator::{
    approval_desktop::{
        ApprovalHistoryInput, ApprovalHistoryPage, ApprovalRegistry, ApprovalTurnView,
        ToolDecisionInput, ToolDecisionReceipt,
    },
    capture_desktop::{CaptureProjectBaselineRequest, ProjectBaselineView},
    connections::{
        ConnectionCommand, ConnectionHistoryPage, ConnectionHistoryRequest, ConnectionOperation,
        ConnectionRegistry,
    },
    context::ContextPackage,
    context_preview::ContextPreviewRequest,
    execution::CoreSession,
    plan_desktop::{
        ApproveProductionPlanRequest, CreateProductionTeamRequest, ProductionPlanView,
        ProductionSelectionRequest, SaveProductionDraftRequest,
    },
    runtime_evidence::{
        InspectCodexRuntimeRequest, RuntimeInspectionHistoryInput, RuntimeInspectionHistoryPage,
        RuntimeInspectionRecord,
    },
    service::CoordinatorService,
    worker_history::{WorkerHistoryInput, WorkerHistoryPage},
    worker_input::{WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputTurnView},
    worker_request::PrepareAssignmentWorkerRequest,
    worker_turn_desktop::{
        WorkerTurnConfirmationInput, WorkerTurnConfirmationReceipt, WorkerTurnRegistry,
        WorkerTurnStopInput, WorkerTurnStopReceipt, WorkerTurnView,
    },
    Actor, AppSnapshot, Command, EvidenceEvent, Operation, Provider,
};
use codeswitch_providers::{ConnectionObservation, ProviderKind};
use codeswitch_storage::BlobStore;
use serde::Serialize;
use std::sync::{atomic::AtomicBool, Arc, Mutex};
use tauri::{Emitter, Manager, State};
use uuid::Uuid;

mod application_profile;
mod chat_export;
mod codex_demo;
mod conversations;
mod development;
mod direct_chat;
mod direct_chat_archive;
mod editor_lifecycle;
mod editor_recovery;
mod experiment_broker;
mod experiment_controls;
mod extensions;
mod external_connections;
mod external_credential_entry;
mod file_evidence_query;
mod git_workspaces;
mod github_publication_credential_entry;
mod ide_workspace;
mod integration_candidates;
mod learning_evaluation;
mod learning_hub;
mod learning_memory;
mod learning_review;
mod native_check_evidence_query;
mod native_export_save;
mod native_process_evidence_query;
mod offline_backup;
mod offline_recovery;
mod peer_integration;
mod project_diff;
mod project_history;
mod projects;
mod projects_folder;
mod provider_connections_inspection;
mod provider_history;
#[cfg(test)]
mod runtime_policy_fixture;
mod signing_setup;
mod simulation_commands;
mod skills_hub;
mod source_control;
mod startup;
mod support_bundle;
mod workspace_recovery;
use startup::{Startup, StartupControl, StartupStage, StartupStatus};
mod project_capture;
mod supervisor_instructions;
mod supervisor_review_selection;
use project_capture::{CaptureState, ProjectCaptureJob, ProjectCaptureStatus};
mod recovery;
use recovery::{RecoveryJob, RecoveryStatus};
mod inbox_ingestion;
use inbox_ingestion::{InboxIngestion, InboxIngestionOwner, InboxIngestionStatus};
mod managed_runtime_probe;
mod release_update_broker;
mod runtime_inspection;
mod supervisor_dispatch;
mod worker_dispatch;
mod worker_tool_scope;
use worker_dispatch::{WorkerDispatch, WorkerLaunchView, WorkerRequestView};
mod workspace_executor;
use workspace_executor::{
    WorkspaceCancelInput, WorkspaceCancelReceipt, WorkspaceExecutor, WorkspaceExecutorView,
};

#[tauri::command]
async fn get_workspace_preparations(
    state: State<'_, DesktopState>,
) -> Result<Vec<WorkspaceExecutorView>, String> {
    let runtime = state.startup.runtime()?;
    let executor = Arc::clone(&state.workspaces);
    tauri::async_runtime::spawn_blocking(move || executor.restore(runtime))
        .await
        .map_err(|_| "Workspace status could not be refreshed".to_string())?
}

#[tauri::command]
async fn prepare_assignment_workspace(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::workspace_jobs::PrepareAssignmentWorkspaceRequest,
) -> Result<WorkspaceExecutorView, String> {
    let runtime = state.startup.runtime()?;
    let executor = Arc::clone(&state.workspaces);
    tauri::async_runtime::spawn_blocking(move || executor.start(runtime, request))
        .await
        .map_err(|_| {
            "Workspace preparation reply was interrupted. Refresh its recorded job before retrying."
                .to_string()
        })?
}

#[tauri::command]
fn cancel_workspace_preparation(
    state: State<'_, DesktopState>,
    request: WorkspaceCancelInput,
) -> Result<WorkspaceCancelReceipt, String> {
    state.workspaces.cancel(request)
}

#[tauri::command]
fn get_worker_turns(state: State<'_, DesktopState>) -> Result<Vec<WorkerTurnView>, String> {
    state
        .worker_turns
        .views()
        .map_err(|_| "Worker turns could not be refreshed.".into())
}

#[tauri::command]
fn confirm_worker_turn(
    state: State<'_, DesktopState>,
    request: WorkerTurnConfirmationInput,
) -> Result<WorkerTurnConfirmationReceipt, String> {
    state.worker_turns.confirm(request).map_err(|_| {
        "This exact turn cannot be confirmed. Refresh its current input and status.".into()
    })
}

#[tauri::command]
fn stop_worker_turn(
    state: State<'_, DesktopState>,
    request: WorkerTurnStopInput,
) -> Result<WorkerTurnStopReceipt, String> {
    state.worker_turns.stop(request).map_err(|_| {
        "The Stop reply is unavailable. Retry the same request after refreshing status.".into()
    })
}

#[tauri::command]
fn get_worker_launches(state: State<'_, DesktopState>) -> Result<Vec<WorkerLaunchView>, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Native worker availability is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    state
        .worker_dispatch
        .views(&state.workspaces, &service, &session)
}

#[tauri::command]
async fn get_worker_qualification(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::qualification_desktop::WorkerQualificationRequest,
) -> Result<codeswitch_orchestrator::qualification_desktop::WorkerQualificationPage, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Qualification history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || service.worker_qualification_history(&session, &request))
        .await.map_err(|_| "Qualification history could not be read. Refresh the selected workspace.")?
        .map_err(|_| "Qualification history is unavailable for this current worker selection. Refresh the workspace and try again.".into())
}

#[tauri::command]
async fn prepare_worker_turn(
    state: State<'_, DesktopState>,
    request: PrepareAssignmentWorkerRequest,
) -> Result<WorkerRequestView, String> {
    let runtime = state.startup.runtime()?;
    let dispatch = Arc::clone(&state.worker_dispatch);
    let original = match dispatch.original(&runtime, request)? {
        worker_dispatch::Preparation::Existing(view) => return Ok(view),
        worker_dispatch::Preparation::Original(original) => original,
    };
    let workspaces = Arc::clone(&state.workspaces);
    let turns = Arc::clone(&state.worker_turns);
    let approvals = Arc::clone(&state.approvals);
    tauri::async_runtime::spawn_blocking(move || {
        dispatch.prepare(original, &workspaces, turns, approvals)
    })
    .await
    .map_err(|_| {
        "The worker preparation reply is uncertain. Refresh or retry its exact request.".to_string()
    })?
}

struct DesktopRuntime {
    service: Arc<CoordinatorService>,
    execution_session: Arc<CoreSession>,
    blobs: Arc<BlobStore>,
    capture_busy: Arc<AtomicBool>,
    capture_state: Arc<Mutex<CaptureState>>,
    recovery: Arc<RecoveryJob>,
    _inbox_owner: Option<InboxIngestionOwner>,
    application_directory: std::path::PathBuf,
    workspace_root: std::path::PathBuf,
    _application_ownership: Option<application_lock::ApplicationOwnership>,
    _application_lock: crate::application_lock::ApplicationLockLease,
}

struct DesktopState {
    release_updates: release_update_broker::ReleaseUpdateBroker,
    native_activity: Arc<native_activity::NativeActivity>,
    chat_exports: chat_export::ChatExportBroker,
    offline_backup: Arc<offline_backup::OfflineBackupBroker>,
    history: Arc<project_history::HistoryBroker>,
    provider_history: Arc<provider_history::ProviderHistoryBroker>,
    skills: Arc<skills_hub::SkillsBroker>,
    candidates: Arc<integration_candidates::CandidateBroker>,
    experiment: Arc<experiment_broker::DesktopExperimentBroker>,
    managed_probes: Arc<managed_runtime_probe::ManagedRuntimeProbeBroker>,
    inbox_ingestion: InboxIngestion,
    runtime_inspection: Arc<runtime_inspection::RuntimeInspectionBroker>,
    worker_turns: Arc<WorkerTurnRegistry>,
    worker_dispatch: Arc<WorkerDispatch>,
    worker_tool_scope: Arc<worker_tool_scope::WorkerToolScopeBroker>,
    supervisor_dispatch: Arc<supervisor_dispatch::SupervisorDispatch>,
    workspaces: Arc<WorkspaceExecutor>,
    approvals: Arc<ApprovalRegistry>,
    startup: Arc<Startup<DesktopRuntime>>,
    // Readable without the runtime mutex used by foreground database commands.
    recovery: Arc<RecoveryJob>,
}

impl DesktopState {
    fn recovery_status(&self) -> Result<RecoveryStatus, String> {
        self.recovery.status()
    }
}

#[tauri::command]
async fn get_team_inbox_ingestion_status(
    state: State<'_, DesktopState>,
) -> Result<InboxIngestionStatus, String> {
    state.inbox_ingestion.status()
}

fn with_service<T>(
    state: &State<'_, DesktopState>,
    operation: impl FnOnce(&CoordinatorService) -> codeswitch_orchestrator::Result<T>,
) -> Result<T, String> {
    let runtime = state.startup.runtime()?;
    let guard = runtime
        .lock()
        .map_err(|_| "Application state is unavailable; reopen the app to recover".to_string())?;
    operation(&guard.service).map_err(|error| error.to_string())
}

fn mutate(
    state: &State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
    operation: Operation,
) -> Result<AppSnapshot, String> {
    // User identity is assigned by the local UI broker, never accepted from provider text.
    with_service(state, |service| {
        service.execute(Command {
            command_id,
            expected_revision,
            actor: Actor::User,
            operation,
        })
    })
}

#[tauri::command]
fn get_snapshot(state: State<'_, DesktopState>) -> Result<AppSnapshot, String> {
    with_service(&state, CoordinatorService::snapshot)
}

#[tauri::command]
fn get_project_baseline(state: State<'_, DesktopState>) -> Result<DesktopBaselineView, String> {
    let baseline = with_service(&state, CoordinatorService::project_baseline_view)
        .map_err(|error| project_capture::safe_error(&error))?;
    Ok(DesktopBaselineView {
        baseline,
        capture_status: ProjectCaptureJob::status(&state.startup.runtime()?)?,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DesktopBaselineView {
    #[serde(flatten)]
    baseline: ProjectBaselineView,
    capture_status: ProjectCaptureStatus,
}

#[tauri::command]
async fn capture_project_baseline(
    state: State<'_, DesktopState>,
    request: CaptureProjectBaselineRequest,
) -> Result<DesktopBaselineView, String> {
    let baseline =
        native_activity::project_capture::capture(&state.native_activity, request, || {
            state.startup.runtime()
        })
        .await?;
    Ok(DesktopBaselineView {
        baseline,
        capture_status: project_capture::ProjectCaptureJob::status(&state.startup.runtime()?)?,
    })
}

fn with_plan_runtime(
    state: &State<'_, DesktopState>,
    operation: impl FnOnce(
        &CoordinatorService,
        &CoreSession,
    ) -> codeswitch_orchestrator::Result<ProductionPlanView>,
) -> Result<ProductionPlanView, String> {
    let runtime = state.startup.runtime()?;
    let guard = runtime
        .lock()
        .map_err(|_| "Application state is unavailable; reopen the app to recover".to_string())?;
    operation(&guard.service, &guard.execution_session).map_err(|error| error.to_string())
}

#[tauri::command]
fn get_production_plan(state: State<'_, DesktopState>) -> Result<ProductionPlanView, String> {
    with_service(&state, CoordinatorService::production_plan_snapshot)
}

#[tauri::command]
fn create_production_team(
    state: State<'_, DesktopState>,
    request: CreateProductionTeamRequest,
) -> Result<ProductionPlanView, String> {
    with_plan_runtime(&state, |service, session| {
        service.create_production_team(session, &request)
    })
}

#[tauri::command]
fn finish_production_team(
    state: State<'_, DesktopState>,
    request: ProductionSelectionRequest,
) -> Result<ProductionPlanView, String> {
    with_plan_runtime(&state, |service, session| {
        service.finish_production_team(session, &request)
    })
}

#[tauri::command]
fn save_production_draft(
    state: State<'_, DesktopState>,
    request: SaveProductionDraftRequest,
) -> Result<ProductionPlanView, String> {
    with_plan_runtime(&state, |service, session| {
        service.save_production_draft(session, &request)
    })
}

#[tauri::command]
fn approve_production_plan(
    state: State<'_, DesktopState>,
    request: ApproveProductionPlanRequest,
) -> Result<ProductionPlanView, String> {
    with_plan_runtime(&state, |service, session| {
        service.approve_production_plan(session, &request)
    })
}

#[tauri::command]
fn get_startup_status(state: State<'_, DesktopState>) -> Result<StartupStatus, String> {
    state.startup.status()
}

#[tauri::command]
fn cancel_startup(
    state: State<'_, DesktopState>,
    attempt: u64,
    attempt_id: Uuid,
) -> Result<StartupStatus, String> {
    state.startup.cancel(attempt, attempt_id)
}

#[tauri::command]
async fn get_tool_approvals(
    state: State<'_, DesktopState>,
) -> Result<Vec<ApprovalTurnView>, String> {
    state
        .approvals
        .views()
        .map_err(|_| "Tool request status is unavailable. Refresh to try again.".to_string())
}

#[tauri::command]
async fn get_worker_input_requests(
    state: State<'_, DesktopState>,
) -> Result<Vec<WorkerInputTurnView>, String> {
    state
        .approvals
        .worker_inputs()
        .map_err(|_| "Worker input status is unavailable. Refresh to try again.".to_string())
}

// Drop service/session handles before releasing the original application lock,
// including when the background job unwinds after its IPC waiter disappears.
struct WorkerInputAnswerJob {
    service: Arc<CoordinatorService>,
    session: Arc<CoreSession>,
    _application_lock: crate::application_lock::ApplicationLockLease,
}

#[tauri::command]
async fn answer_worker_input(
    state: State<'_, DesktopState>,
    request: WorkerInputAnswerInput,
) -> Result<WorkerInputAnswerReceipt, String> {
    codeswitch_orchestrator::worker_input::validate_answer_shape(&request)
        .map_err(|_| "The worker answer is invalid or exceeds its limits".to_string())?;
    let runtime = state.startup.runtime()?;
    let registry = Arc::clone(&state.approvals);
    tauri::async_runtime::spawn_blocking(move || {
        let job = {
            let runtime = runtime.lock().map_err(|_| "Worker input is unavailable")?;
            WorkerInputAnswerJob {
                service: Arc::clone(&runtime.service),
                session: Arc::clone(&runtime.execution_session),
                _application_lock: runtime
                    ._application_lock
                    .try_clone()
                    .map_err(|_| "Worker input is unavailable")?,
            }
        };
        // The background job retains the original application lock even if its
        // IPC waiter disappears. Core first authenticates an exact saved answer;
        // only the existing retained worker owner can send a new response.
        registry
            .answer_worker_input(&job.service, &job.session, request)
            .map_err(|_| {
                "This answer could not be confirmed. Refresh status or recover the same answer."
                    .to_string()
            })
    })
    .await
    .map_err(|_| {
        "This answer could not be confirmed. Refresh status or recover the same answer.".to_string()
    })?
}

#[tauri::command]
async fn decide_tool_request(
    state: State<'_, DesktopState>,
    request: ToolDecisionInput,
) -> Result<ToolDecisionReceipt, String> {
    // Only queue typed User intent. No renderer-supplied actor, policy or native
    // callback enters this boundary; the scoped live owner commits the decision.
    state.approvals.decide(request).map_err(|_| {
        "This decision could not be queued. Refresh or retry the same decision.".to_string()
    })
}

#[tauri::command]
async fn get_tool_approval_history(
    state: State<'_, DesktopState>,
    request: ApprovalHistoryInput,
) -> Result<ApprovalHistoryPage, String> {
    let runtime = state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(move || {
        let (service, session) = {
            let runtime = runtime
                .lock()
                .map_err(|_| "Application state is unavailable")?;
            (
                Arc::clone(&runtime.service),
                Arc::clone(&runtime.execution_session),
            )
        };
        service
            .tool_approval_history(&session, &request)
            .map_err(|_| "Saved tool requests could not be read. Refresh to try again.".to_string())
    })
    .await
    .map_err(|_| "Saved tool requests could not be read. Refresh to try again.".to_string())?
}

#[tauri::command]
async fn get_recovery_status(state: State<'_, DesktopState>) -> Result<RecoveryStatus, String> {
    state.recovery_status()
}

#[tauri::command]
async fn retry_recovery(state: State<'_, DesktopState>) -> Result<RecoveryStatus, String> {
    let current = state.recovery_status()?;
    if matches!(
        current.phase,
        recovery::RecoveryJobPhase::Running | recovery::RecoveryJobPhase::Finished
    ) {
        return Ok(current);
    }
    let runtime = state.startup.runtime()?;
    let runtime = runtime.lock().map_err(|_| "Recovery is unavailable")?;
    runtime.recovery.start(
        &runtime.service,
        &runtime.execution_session,
        &runtime.blobs,
        &runtime._application_lock,
    )
}

#[tauri::command]
fn retry_startup(
    app: tauri::AppHandle,
    state: State<'_, DesktopState>,
) -> Result<StartupStatus, String> {
    let recovery = Arc::clone(&state.recovery);
    let ingestion = state.inbox_ingestion.clone();
    state
        .startup
        .start_tracked(&state.native_activity, move |control| {
            open_service(&app, recovery, ingestion, control)
        })
}

#[tauri::command]
fn create_project(
    state: State<'_, DesktopState>,
    name: String,
    root_path: String,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(
        &state,
        expected_revision,
        command_id,
        Operation::CreateProject { name, root_path },
    )
}

#[tauri::command]
async fn propose_demo_plan(
    state: State<'_, DesktopState>,
    objective: String,
    supervisor_provider: Provider,
    worker_providers: [Provider; 2],
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    simulation_commands::legacy(
        &state,
        command_id,
        expected_revision,
        codeswitch_orchestrator::simulation_commands::SimulationOperation::ProposeDemoPlan {
            objective,
            supervisor_provider,
            worker_providers,
        },
    )
    .await
}
#[tauri::command]
async fn confirm_plan(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    simulation_commands::legacy(
        &state,
        command_id,
        expected_revision,
        codeswitch_orchestrator::simulation_commands::SimulationOperation::ConfirmPlan,
    )
    .await
}
#[tauri::command]
async fn advance_simulation(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    simulation_commands::legacy(
        &state,
        command_id,
        expected_revision,
        codeswitch_orchestrator::simulation_commands::SimulationOperation::AdvanceSimulation,
    )
    .await
}
#[tauri::command]
async fn stop_team(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    simulation_commands::legacy(
        &state,
        command_id,
        expected_revision,
        codeswitch_orchestrator::simulation_commands::SimulationOperation::StopTeam,
    )
    .await
}
#[tauri::command]
async fn restart_supervisor(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    simulation_commands::legacy(
        &state,
        command_id,
        expected_revision,
        codeswitch_orchestrator::simulation_commands::SimulationOperation::RestartSupervisor,
    )
    .await
}

#[tauri::command]
fn search_evidence(
    state: State<'_, DesktopState>,
    query: String,
) -> Result<Vec<EvidenceEvent>, String> {
    with_service(&state, |service| service.search(&query))
}

#[tauri::command]
fn preview_context(
    state: State<'_, DesktopState>,
    request: ContextPreviewRequest,
) -> Result<ContextPackage, String> {
    with_service(&state, |service| service.preview_context(&request))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderReadiness {
    provider: codeswitch_providers::ProviderKind,
    installed: bool,
    version: Option<String>,
    authentication: String,
    execution_eligible: bool,
    detail: String,
}

#[tauri::command]
async fn provider_readiness(
    state: State<'_, DesktopState>,
) -> Result<Vec<ProviderReadiness>, String> {
    // Discovery starts actual CLI probes, so cold maintenance must exclude it.
    state.startup.runtime()?;
    tauri::async_runtime::spawn_blocking(|| {
        codeswitch_providers::discover_runtimes().into_iter().map(|probe| ProviderReadiness {
            provider: probe.provider, installed: probe.installed, version: probe.version,
            authentication: "unchecked".into(), execution_eligible: false,
            detail: probe.diagnostic.unwrap_or_else(|| "Version discovered without inference. Account, billing, sandbox and topology qualification remain pending.".into()),
        }).collect()
    }).await.map_err(|error| error.to_string())
}

#[tauri::command]
fn get_connections(state: State<'_, DesktopState>) -> Result<ConnectionRegistry, String> {
    with_service(&state, CoordinatorService::connections)
}

#[tauri::command]
fn get_connection_history(
    state: State<'_, DesktopState>,
    request: ConnectionHistoryRequest,
) -> Result<ConnectionHistoryPage, String> {
    with_service(&state, |service| service.connection_history(request))
}

async fn observe_account(provider: ProviderKind) -> Result<ConnectionObservation, String> {
    tauri::async_runtime::spawn_blocking(move || codeswitch_providers::observe_connection(provider))
        .await
        .map_err(|_| "Account status task could not complete".to_string())?
        .map_err(|error| error.to_string())
}

#[tauri::command]
async fn inspect_connection(
    state: State<'_, DesktopState>,
    provider: ProviderKind,
) -> Result<ConnectionObservation, String> {
    // An explicit account check requires an unlocked application, and never starts inference.
    with_service(&state, CoordinatorService::connections)?;
    observe_account(provider).await
}

#[tauri::command]
async fn inspect_codex_runtime(
    state: State<'_, DesktopState>,
    request: InspectCodexRuntimeRequest,
) -> Result<RuntimeInspectionRecord, String> {
    native_activity::runtime_inspection::inspect(
        &state.native_activity,
        &state.runtime_inspection,
        &request,
        || state.startup.runtime(),
    )
    .await
}

fn runtime_inspection_context(
    state: &DesktopState,
) -> Result<(Arc<CoordinatorService>, Arc<CoreSession>), String> {
    let runtime = state.startup.runtime()?;
    let runtime = runtime
        .lock()
        .map_err(|_| "Runtime inspection is unavailable.")?;
    Ok((
        Arc::clone(&runtime.service),
        Arc::clone(&runtime.execution_session),
    ))
}

#[tauri::command]
async fn get_runtime_inspection(
    state: State<'_, DesktopState>,
    request: InspectCodexRuntimeRequest,
) -> Result<Option<RuntimeInspectionRecord>, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.runtime_evidence().get(&session, &request))
        .await
        .map_err(|_| "Runtime inspection history is unavailable.".to_string())?
        .map_err(|_| "Runtime inspection evidence could not be verified.".to_string())
}

#[tauri::command]
async fn get_qualification_experiments(
    state: State<'_, DesktopState>,
) -> Result<
    codeswitch_orchestrator::qualification_experiment_desktop::QualificationExperimentView,
    String,
> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.qualification_experiment_view(&session))
        .await
        .map_err(|_| "Experiment reservation status is unavailable.".to_string())?
        .map_err(|_| "Experiment reservation evidence could not be verified.".to_string())
}

#[tauri::command]
async fn get_experiment_workspace(
    state: State<'_, DesktopState>,
) -> Result<codeswitch_orchestrator::experiment_workspace::desktop::ExperimentWorkspaceView, String>
{
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.experiment_workspace_view(&session))
        .await
        .map_err(|_| "Experiment workspace history is unavailable.".to_string())?
        .map_err(|_| "Experiment workspace evidence could not be verified.".to_string())
}

#[tauri::command]
async fn get_project_check_catalog(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_checks::ProjectCheckCatalogRequest,
) -> Result<codeswitch_orchestrator::project_checks::ProjectCheckCatalogView, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.project_check_catalog(&session, &request))
        .await
        .map_err(|_| "Project check catalog is unavailable.".to_string())?
        .map_err(|_| {
            "Project checks could not be verified. Refresh the selected project.".to_string()
        })
}

#[tauri::command]
async fn change_project_check_catalog(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_checks::ProjectCheckMutationRequest,
) -> Result<codeswitch_orchestrator::project_checks::ProjectCheckReceipt, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        service.change_project_check_catalog(&session, &request)
    })
    .await
    .map_err(|_| {
        "The check change has no confirmed reply. Read its original receipt before retrying."
            .to_string()
    })?
    .map_err(|_| {
        "The check change could not be confirmed. Read its receipt and refresh the current catalog."
            .to_string()
    })
}

#[tauri::command]
async fn get_project_check_receipt(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_checks::ProjectCheckReceiptRequest,
) -> Result<Option<codeswitch_orchestrator::project_checks::ProjectCheckReceipt>, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.project_check_receipt(&session, &request))
        .await
        .map_err(|_| "The original check receipt is unavailable.".to_string())?
        .map_err(|_| "The original check receipt could not be verified.".to_string())
}

#[tauri::command]
async fn get_project_check_history(
    state: State<'_, DesktopState>,
    request: codeswitch_orchestrator::project_checks::ProjectCheckHistoryRequest,
) -> Result<codeswitch_orchestrator::project_checks::ProjectCheckHistoryPage, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.project_check_history(&session, &request))
        .await
        .map_err(|_| "Project check history is unavailable.".to_string())?
        .map_err(|_| "Project check history could not be verified.".to_string())
}

#[tauri::command]
async fn get_runtime_inspection_history(
    state: State<'_, DesktopState>,
    request: RuntimeInspectionHistoryInput,
) -> Result<RuntimeInspectionHistoryPage, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || {
        service.runtime_evidence().history(&session, &request)
    })
    .await
    .map_err(|_| "Runtime inspection history is unavailable.".to_string())?
    .map_err(|_| "Runtime inspection history could not be verified.".to_string())
}

#[tauri::command]
async fn reconcile_team_inbox(
    state: State<'_, DesktopState>,
    request: ReconcileTeamInboxRequest,
) -> Result<TeamInboxIngestionView, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.reconcile_team_inbox(&session, &request))
        .await
        .map_err(|_| {
            "Shared evidence refresh was interrupted. Refresh again to continue.".to_string()
        })?
        .map_err(|_| {
            "Shared evidence could not be reconciled. Its existing records are preserved."
                .to_string()
        })
}

#[tauri::command]
async fn get_team_inbox_recipients(
    state: State<'_, DesktopState>,
    team_id: uuid::Uuid,
) -> Result<TeamInboxRecipients, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.team_inbox_recipients(&session, team_id))
        .await
        .map_err(|_| "Agent inboxes are unavailable.".to_string())?
        .map_err(|_| "Current agent inbox identities could not be verified.".to_string())
}

#[tauri::command]
async fn get_team_inbox(
    state: State<'_, DesktopState>,
    request: RecipientInboxQuery,
) -> Result<RecipientInboxPage, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.team_inbox(&session, &request))
        .await
        .map_err(|_| "Agent inbox history is unavailable.".to_string())?
        .map_err(|_| "Agent inbox evidence could not be verified.".to_string())
}

#[tauri::command]
async fn preview_team_context(
    state: State<'_, DesktopState>,
    request: TeamContextPreviewRequest,
) -> Result<TeamContextPreview, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.preview_team_context(&session, &request))
        .await
        .map_err(|_| "Production context preview is unavailable.".to_string())?
        .map_err(|_| "Production context could not be verified. Refresh the selected plan and check the preview options.".to_string())
}

#[tauri::command]
async fn read_team_evidence(
    state: State<'_, DesktopState>,
    request: TeamEvidenceReadRequest,
) -> Result<TeamEvidenceRead, String> {
    let (service, session) = runtime_inspection_context(&state)?;
    tauri::async_runtime::spawn_blocking(move || service.read_team_evidence(&session, &request))
        .await
        .map_err(|_| "Production evidence is unavailable.".to_string())?
        .map_err(|_| "This evidence could not be verified for the selected recipient.".to_string())
}

#[tauri::command]
async fn get_worker_history(
    state: State<'_, DesktopState>,
    request: WorkerHistoryInput,
) -> Result<WorkerHistoryPage, String> {
    let runtime = state.startup.runtime()?;
    let (service, session) = {
        let runtime = runtime
            .lock()
            .map_err(|_| "Worker history is unavailable.")?;
        (
            Arc::clone(&runtime.service),
            Arc::clone(&runtime.execution_session),
        )
    };
    tauri::async_runtime::spawn_blocking(move || service.worker_history(&session, &request))
        .await
        .map_err(|_| "Worker history could not be read.".to_string())?
        .map_err(|_| {
            "Worker history could not be verified. Inspect Recovery for details.".to_string()
        })
}

#[tauri::command]
async fn connect_provider(
    state: State<'_, DesktopState>,
    provider: ProviderKind,
    expected_fingerprint: String,
    expected_runtime_version: String,
    expected_revision: u64,
    command_id: String,
) -> Result<ConnectionRegistry, String> {
    let command = ConnectionCommand {
        command_id,
        expected_revision,
        actor: Actor::User,
        operation: ConnectionOperation::Connect {
            provider,
            expected_fingerprint,
            expected_runtime_version,
        },
    };
    if let Some(previous) = with_service(&state, |service| service.preflight_connection(&command))?
    {
        return Ok(previous);
    }
    // Do not hold the database/UI mutex while an official runtime answers status.
    let observation = observe_account(provider).await?;
    with_service(&state, |service| {
        service.update_connection(&command, Some(&observation))
    })
}

#[tauri::command]
fn disconnect_provider(
    state: State<'_, DesktopState>,
    provider: ProviderKind,
    expected_revision: u64,
    command_id: String,
) -> Result<ConnectionRegistry, String> {
    let command = ConnectionCommand {
        command_id,
        expected_revision,
        actor: Actor::User,
        operation: ConnectionOperation::Disconnect { provider },
    };
    with_service(&state, |service| service.update_connection(&command, None))
}

fn open_service(
    app: &tauri::AppHandle,
    recovery: Arc<RecoveryJob>,
    ingestion: InboxIngestion,
    startup: StartupControl,
) -> Result<DesktopRuntime, String> {
    let ownership_directory = application_profile::ownership_directory(app)?;
    let directory = ownership_directory.clone();
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    // Acquire cross-process ownership before either creating the key or opening the database.
    let base_lock = codeswitch_storage::RetainedApplicationLock::acquire(&directory)
        .map_err(|error| format!("Application ownership could not be acquired: {error}"))?;
    // Hold the base lock before resolving the authenticated active-store pointer.
    // All detached jobs clone this lock, so recovery cannot swap stores beneath them.
    let key = application_profile::key(app, may_create_application_key(&directory)?)
        .map_err(|error| format!("Encrypted storage could not unlock: {error}"))?;
    let directory = application_profile::resolve_directory(&ownership_directory, &key)?;
    let selected_lock = if directory != ownership_directory {
        Some(
            codeswitch_storage::RetainedApplicationLock::acquire(&directory).map_err(|error| {
                format!("The selected restored store could not be retained: {error}")
            })?,
        )
    } else {
        None
    };
    let application_ownership = application_lock::ApplicationOwnership {
        selected: selected_lock,
        base: base_lock,
    };
    let application_lock = application_ownership
        .lease()
        .map_err(|_| "Application ownership could not be retained")?;
    // Inspect the old schema read-only and authenticate a full recovery package
    // before Store::open can migrate. Keep backup generations outside both the
    // base store and any selected restored generation.
    let base_name = ownership_directory
        .file_name()
        .ok_or("Application store path is invalid")?;
    let mut backup_name = base_name.to_os_string();
    backup_name.push("-upgrade-backups");
    let backup_parent = ownership_directory
        .parent()
        .ok_or("Application store parent is invalid")?
        .join(backup_name);
    let (store, upgrade_backup) = application_ownership.selected.as_ref()
        .unwrap_or(&application_ownership.base).open_with_upgrade_backup_observed(
        &backup_parent,
        &key,
        Uuid::new_v4(),
        codeswitch_storage::BackupOptions { stop: startup.stop_token(), ..Default::default() },
        |stage| {
            use codeswitch_storage::UpgradeStage;
            let stage = match stage {
                UpgradeStage::Inspecting => StartupStage::Inspecting,
                UpgradeStage::BackingUp => StartupStage::BackingUp,
                UpgradeStage::VerifyingBackup => StartupStage::VerifyingBackup,
                UpgradeStage::OpeningStore => StartupStage::OpeningStore,
                UpgradeStage::Migrating => StartupStage::Migrating,
            };
            startup.stage(stage).map_err(|_| codeswitch_storage::BackupError::Interrupted)
        },
    ).map_err(|error| format!("Encrypted storage could not open safely: {error}. Any completed pre-upgrade recovery package is retained in {}.", backup_parent.display()))?;
    if let Some(backup) = upgrade_backup {
        startup.recovery_package(&backup.package)?;
    }
    startup.stage(StartupStage::Recovering)?;
    // BlobStore derives a distinct key; neither key leaves the core. Open the
    // actual application directory before consuming current creation custody.
    let blobs = BlobStore::open(directory.join("blobs"), &key)
        .map_err(|error| format!("Encrypted snapshots could not open: {error}"))?;
    // Preserve closed archive preparation without persisting its unqualified
    // consumer freeze. Retain the separate actual-creation provider metadata
    // derivative through this same unpublished startup and exact first Core.
    let provider_creation =
        startup.retain_release_cohort_and_prepare_provider(&store, &application_lock, &blobs);
    let service = CoordinatorService::new_for_application(store, directory.join("workspaces"))
        .map_err(|error| format!("Application working-copy binding could not open: {error}"))?
        .with_checkpoint_evidence_codec(direct_chat::checkpoint_evidence::export::learning_codec());
    let service = service
        .with_ordinary_output_codec(direct_chat::native_ordinary_output_codec())
        .map_err(|error| {
            format!("Native conversation output codec could not initialize: {error}")
        })?;
    let execution_session = service
        .begin_execution_lifecycle()
        .map_err(|error| format!("Execution recovery could not initialize: {error}"))?;
    // Keep startup work on the original unpublished resources. This boundary
    // alone does not certify settlement of retained work from an older process.
    let mut unpublished = startup_resources::UnpublishedStartupResources::new(
        service,
        blobs,
        execution_session,
        application_ownership,
    );
    let existing_provider_store = provider_creation.is_none();
    unpublished.with_unpublished(|resources| {
        startup.initialize_provider_connections(
            resources.service(),
            resources.session(),
            &application_lock,
            provider_creation,
        );
        if existing_provider_store {
            startup.initialize_existing_provider_metadata(&resources, &backup_parent);
        }
        startup.initialize_admission(resources.service(), resources.session());
    });
    let capture_state = unpublished.with_unpublished(|resources| {
        CaptureState::restore(resources.service(), resources.session())
    })?;
    let startup_resources::PublishedStartupResources {
        service,
        blobs,
        session: execution_session,
        ownership: application_ownership,
    } = unpublished.publish();
    startup.retain_published(&service, &execution_session, &blobs, &application_lock)?;
    recovery.start(&service, &execution_session, &blobs, &application_lock)?;
    let inbox_owner = ingestion.start(&service, &execution_session, &blobs, &application_lock)?;
    Ok(DesktopRuntime {
        service,
        execution_session,
        blobs,
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(capture_state)),
        recovery,
        _inbox_owner: Some(inbox_owner),
        application_directory: directory.clone(),
        workspace_root: directory.join("workspaces"),
        _application_ownership: Some(application_ownership),
        _application_lock: application_lock,
    })
}

fn may_create_application_key(directory: &std::path::Path) -> Result<bool, String> {
    // Existing encrypted blobs are storage too. A missing database must not
    // permit a replacement key that would strand a surviving capture archive.
    for name in [
        "projects.db",
        "blobs",
        "active-store.enc",
        "restored-stores",
    ] {
        match std::fs::symlink_metadata(directory.join(name)) {
            Ok(_) => return Ok(false),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => {
                return Err(
                    "Existing encrypted storage could not be inspected; its key was not replaced."
                        .into(),
                )
            }
        }
    }
    Ok(true)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let mut context = tauri::generate_context!();
    let recovery_launch =
        application_profile::configure_launch(context.config_mut(), std::env::args())
            .expect("CodeSwitchOS launch options are invalid");
    // The extension host has its own local-only CSP. Its trusted bootstrap may
    // evaluate pinned browser entries in workers; the application document may not.
    let main_window = context
        .config()
        .app
        .windows
        .first()
        .cloned()
        .expect("Main window configuration missing");
    context.config_mut().app.windows[0].create = false;
    tauri::Builder::default()
        .setup(move |app| {
            tauri::WebviewWindowBuilder::from_config(app, &main_window)?
                .on_web_resource_request(|request, response| {
                    if request.uri().path() == "/editor-extension-host.html" {
                        *response.body_mut() = std::borrow::Cow::Borrowed(include_bytes!("../../public/editor-extension-host.html"));
                        response.headers_mut().insert("Content-Security-Policy", tauri::http::HeaderValue::from_static(include_str!("../../public/editor-extension-host.csp")));
                        response.headers_mut().insert("Content-Type", tauri::http::HeaderValue::from_static("text/html; charset=utf-8"));
                    }
                }).build()?;
            if let Some(profile)=application_profile::name().map_err(std::io::Error::other)? {
                if let Some(window)=app.get_webview_window("main") {window.set_title(&format!("CodeSwitchOS — Verification ({profile})"))?;}
            }
            let offline_backup = Arc::new(offline_backup::OfflineBackupBroker::default());
            let startup = application_profile::startup_for_launch(recovery_launch, &offline_backup)
                .map_err(std::io::Error::other)?;
            let native_activity = native_activity::NativeActivity::new();
            let recovery = RecoveryJob::with_activity(Arc::clone(&native_activity));
            let ingestion = InboxIngestion::with_activity(Arc::clone(&native_activity));
            app.manage(Arc::new(codex_demo::DemoBroker::default()));
            app.manage(Arc::new(direct_chat::DirectChatBroker::with_activity(Arc::clone(&native_activity))));
            app.manage(Arc::new(direct_chat::ClaudeLoginBroker::with_activity(Arc::clone(&native_activity))));
            app.manage(Arc::new(direct_chat::CodexLoginBroker::with_activity(Arc::clone(&native_activity))));
            app.manage(Arc::new(ide_workspace::IdeWorkspaceBroker::with_activity(Arc::clone(&native_activity))));
            app.manage(Arc::new(ide_workspace::IdeServiceBroker::with_activity(&native_activity)));
            app.manage(editor_lifecycle::EditorLifecycle::default());
            app.manage(support_bundle::SupportBroker::default());
            app.manage(DesktopState {
                release_updates: release_update_broker::ReleaseUpdateBroker::new(Arc::clone(&native_activity)),
                native_activity: Arc::clone(&native_activity),
                chat_exports: chat_export::ChatExportBroker::default(),
                offline_backup,
                history: Arc::new(project_history::HistoryBroker::default()),
                provider_history: Arc::new(provider_history::ProviderHistoryBroker::default()),
                skills: Arc::new(skills_hub::SkillsBroker::with_activity(&native_activity)),
                candidates: Arc::new(integration_candidates::CandidateBroker::default()),
                experiment: experiment_broker::DesktopExperimentBroker::new(),
                managed_probes: Arc::new(managed_runtime_probe::ManagedRuntimeProbeBroker::default()),
                inbox_ingestion: ingestion.clone(),
                runtime_inspection: Arc::new(runtime_inspection::RuntimeInspectionBroker::default()),
                worker_turns: Arc::new(WorkerTurnRegistry::default()),
                worker_dispatch: Arc::new(WorkerDispatch::with_activity(Arc::clone(&native_activity))),
                worker_tool_scope: Arc::new(worker_tool_scope::WorkerToolScopeBroker::default()),
                supervisor_dispatch: Arc::new(supervisor_dispatch::SupervisorDispatch::with_activity(Arc::clone(&native_activity))),
                workspaces: WorkspaceExecutor::with_activity(&native_activity),
                approvals: Arc::new(ApprovalRegistry::default()),
                startup: Arc::clone(&startup),
                recovery: Arc::clone(&recovery),
            });
            // The explicit launch choice precedes Keychain, Store and provider
            // work. retry_startup is also the initial Open workspace action.
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            release_update_broker::begin_release_identity_verification,
            release_update_broker::get_release_identity_verification,
            release_update_broker::planning::get_release_update_plan,
            release_update_broker::stop_release_identity_verification,
            release_update_broker::download::begin_release_candidate_download,
            release_update_broker::download::get_release_candidate_download,
            release_update_broker::download::stop_release_candidate_download,
            release_update_broker::download::recover_release_candidate_download,
            release_update_broker::download::preparation::prepare_release_candidate_bundle,
            support_bundle::preview_support_bundle,
            support_bundle::inspect_support_bundle,
            support_bundle::save_support_bundle,
            editor_lifecycle::register_editor_lifecycle,
            editor_lifecycle::set_editor_dirty,
            editor_lifecycle::confirm_editor_exit,
            ide_workspace::ide_resolve_working_copy,
            ide_workspace::ide_list_directory,
            ide_workspace::ide_read_file,
            ide_workspace::ide_save_file,
            ide_workspace::ide_change_entry,
            ide_workspace::ide_inspect_entry_change,
            ide_workspace::ide_entry_change_recovery,
            ide_workspace::ide_watch_start,
            ide_workspace::ide_watch_read,
            ide_workspace::ide_watch_stop,
            editor_recovery::editor_recovery_open,
            editor_recovery::editor_recovery_checkpoint,
            external_connections::prepare_github_publication_credential,
            external_connections::submit_github_publication_credential,
            external_connections::github_publication_credential_status,
            external_connections::get_github_publication_credentials,
            external_connections::cancel_github_publication_credential,
            external_connections::prepare_github_connection,
            external_connections::submit_github_connection_setup,
            external_connections::github_connection_setup_status,
            external_connections::cancel_github_connection_setup,
            external_connections::get_github_connection_setups,
            external_connections::preview_github_publication_consent,
            external_connections::approve_github_publication_consent,
            external_connections::inspect_github_publication_consent,
            external_connections::cancel_github_publication_consent,
            external_connections::github_publication_consent_status,
            external_connections::get_github_publication_consents,
            external_connections::revoke_github_publication_consent,
            external_connections::preview_github_project_consent,
            external_connections::approve_github_project_consent,
            external_connections::github_project_consent_status,
            external_connections::inspect_github_project_consent,
            external_connections::get_github_project_consents,
            external_connections::cancel_github_project_consent,
            external_connections::prepare_github_issue_task,
            external_connections::submit_github_issue_task,
            external_connections::github_issue_task_status,
            external_connections::get_github_issue_tasks,
            external_connections::cancel_github_issue_task,
            external_connections::prepare_github_publication_workflow,
            external_connections::github_publication_workflow_status,
            external_connections::get_github_publication_workflows,
            external_connections::approve_github_publication_content,
            external_connections::activate_github_publication_workflow,
            external_connections::cancel_github_publication_workflow,
            external_connections::prepare_github_publication_action,
            external_connections::submit_github_publication_action,
            external_connections::prepare_github_publication_preview,
            external_connections::capture_github_publication_preview,
            external_connections::github_publication_preview_status,
            external_connections::get_github_publication_previews,
            external_connections::cancel_github_publication_preview,
            external_connections::prepare_github_history_read,
            external_connections::read_github_history,
            external_connections::github_history_read_status,
            external_connections::get_github_history_reads,
            external_connections::cancel_github_history_read,
            external_connections::prepare_github_broker,
            external_connections::start_github_broker,
            external_connections::github_broker_status,
            external_connections::get_github_brokers,
            external_connections::cancel_github_broker,
            external_connections::prepare_github_read,
            external_connections::submit_github_read,
            external_connections::cancel_github_read,
            git_workspaces::get_git_history,
            git_workspaces::get_git_commit_files,
            git_workspaces::get_git_commit_diff,
            git_workspaces::get_git_worktree_records,
            ide_workspace::ide_search,
            ide_workspace::ide_git_history,
            ide_workspace::ide_worktrees,
            ide_workspace::ide_terminal_history,
            ide_workspace::ide_terminal_evidence_page,
            ide_workspace::ide_task_start,
            ide_workspace::ide_terminal_start,
            ide_workspace::ide_terminal_request_inspect,
            ide_workspace::ide_terminal_request_recover,
            ide_workspace::ide_terminal_request_stop,
            ide_workspace::ide_terminal_read,
            ide_workspace::ide_terminal_write,
            ide_workspace::ide_terminal_resize,
            ide_workspace::ide_terminal_stop,
            ide_workspace::ide_service_start,
            ide_workspace::ide_service_request,
            ide_workspace::ide_service_stop,
            ide_workspace::review_enqueue::ide_review_enqueue_list,
            ide_workspace::review_enqueue::ide_review_enqueue_project,
            ide_workspace::review_enqueue::ide_review_enqueue_stop,
            ide_workspace::review_enqueue::ide_review_enqueue_acknowledge,
            peer_integration::get_peer_integrations,
            peer_integration::prepare_peer_integration,
            peer_integration::get_peer_integration_file,
            peer_integration::apply_peer_integration,
            development::get_development_graph,
            development::update_development_graph,
            development::get_development_context,
            development::get_project_activity,
            development::set_project_concurrency,
            direct_chat::get_direct_chat_status,
            direct_chat::history_page::read_direct_chat_history_page,
            direct_chat::auth::start_claude_login,
            direct_chat::auth::get_claude_login_status,
            direct_chat::auth::cancel_claude_login,
            direct_chat::auth::open_claude_login_browser,
            direct_chat::auth::submit_claude_login_code,
            direct_chat::codex_auth::start_codex_login,
            direct_chat::codex_auth::get_codex_login_status,
            direct_chat::codex_auth::cancel_codex_login,
            direct_chat::codex_auth::open_codex_login_browser,
            direct_chat::get_direct_chat_models,
            direct_chat::get_direct_chat_catalogue,
            direct_chat::send_direct_chat_message,
            direct_chat::prepare_direct_chat_message,
            direct_chat::get_direct_chat_preparation_session,
            direct_chat::submit_direct_chat_preparation,
            direct_chat::get_direct_chat_preparation,
            direct_chat::list_direct_chat_preparations,
            direct_chat::stop_direct_chat_preparation,
            direct_chat::acknowledge_direct_chat_preparation,
            direct_chat::stop_direct_chat_turn,
            direct_chat::reply_direct_chat_request,
            codex_demo::get_codex_demo_status,
            codex_demo::start_codex_demo,
            codex_demo::stop_codex_demo,
            learning_evaluation::prepare_learning_evaluation,
            learning_evaluation::submit_learning_evaluation_preparation,
            learning_evaluation::learning_evaluation_preparation_status,
            learning_evaluation::learning_evaluation_preparation_tasks,
            learning_evaluation::stop_learning_evaluation_preparation,
            learning_evaluation::get_learning_evaluations,
            learning_evaluation::run_learning_evaluation,
            learning_evaluation::stop_learning_evaluation,
            learning_evaluation::run_learning_evaluation_checks,
            learning_evaluation::promote_learning_evaluation,
            learning_evaluation::rollback_learning_evaluation,
            offline_recovery::start_offline_recovery_operation,
            offline_recovery::get_offline_recovery_status,
            offline_recovery::list_restored_directory,
            offline_recovery::read_restored_file,
            offline_backup::enter_offline_backup,
            offline_backup::leave_offline_backup,
            offline_backup::start_offline_backup_operation,
            offline_backup::get_offline_backup_status,
            offline_backup::stop_offline_backup_operation,
            supervisor_dispatch::prepare_supervisor_turn,
            supervisor_dispatch::get_supervisor_requests,
            supervisor_dispatch::get_supervisor_turns,
            supervisor_dispatch::confirm_supervisor_turn,
            supervisor_dispatch::stop_supervisor_request,
            integration_candidates::read_integration_check_selection_context,
            integration_candidates::select_required_integration_checks,
            integration_candidates::get_integration_check_selection_lookup,
            integration_candidates::inspect_integration_check_selection,
            integration_candidates::get_integration_check_selection_read_status,
            integration_candidates::get_integration_candidate_inputs,
            integration_candidates::get_integration_candidate_artifacts,
            integration_candidates::create_integration_candidate,
            integration_candidates::get_integration_candidate_receipt,
            integration_candidates::retry_integration_candidate,
            integration_candidates::stop_integration_candidate,
            integration_candidates::get_integration_candidate_history,
            integration_candidates::inspect_integration_candidate,
            integration_candidates::get_integration_inspection_page,
            integration_candidates::get_integration_inspection_file,
            integration_candidates::observe_integration_destination,
            integration_candidates::get_integration_destination_summary,
            integration_candidates::get_integration_destination_page,
            integration_candidates::stop_integration_destination,
            integration_candidates::prepare_application_review,
            integration_candidates::get_application_review_status,
            integration_candidates::retry_application_review,
            integration_candidates::stop_application_review,
            integration_candidates::get_application_review_lookup,
            integration_candidates::inspect_application_review,
            integration_candidates::open_application_review,
            integration_candidates::classify_application_review,
            integration_candidates::get_application_review_read_status,
            integration_candidates::stop_application_review_read,
            integration_candidates::get_application_review_page,
            integration_candidates::get_application_review_classification_page,
            integration_candidates::list_application_reviews,
            integration_candidates::read_application_run_history,
            integration_candidates::read_application_run_steps,
            integration_candidates::inspect_application_run,
            integration_candidates::classify_application_run,
            integration_candidates::get_application_run_step_page,
            integration_candidates::get_application_run_classification_page,
            skills_hub::preview_skill_bundle,
            skills_hub::directory::choose_skill_directory,
            skills_hub::directory::preview_skill_directory,
            simulation_commands::submit_simulation_command,
            simulation_commands::simulation_command_status,
            simulation_commands::simulation_command_tasks,
            simulation_commands::stop_simulation_command,
            simulation_commands::acknowledge_simulation_command,
            provider_connections_inspection::submit_provider_connection_inspection,
            provider_connections_inspection::provider_connection_inspection_status,
            provider_connections_inspection::provider_connection_inspection_tasks,
            provider_connections_inspection::stop_provider_connection_inspection,
            provider_connections_inspection::acknowledge_provider_connection_inspection,
            learning_memory::submit_learning_memory_metadata,
            learning_memory::learning_memory_metadata_status,
            learning_memory::learning_memory_metadata_tasks,
            learning_memory::stop_learning_memory_metadata,
            learning_memory::acknowledge_learning_memory_metadata,
            learning_review::submit_learning_review_metadata,
            learning_review::learning_review_metadata_status,
            learning_review::learning_review_metadata_tasks,
            learning_review::stop_learning_review_metadata,
            learning_review::acknowledge_learning_review_metadata,
            learning_hub::reserve_learning_read,
            learning_hub::get_learning_read_reservation,
            learning_hub::preview_learning_bundle,
            learning_hub::prepare_learning_proposal,
            learning_hub::stage_learning_proposal,
            learning_hub::get_learning_stage_status,
            learning_hub::get_learning_stage_lookup,
            learning_hub::read_learning_data,
            learning_hub::get_learning_read_status,
            skills_hub::import_skill_bundle,
            skills_hub::get_skills,
            skills_hub::inspect_skill,
            skills_hub::change_skill_scope,
            skills_hub::get_skill_receipt,
            skills_hub::save_skill_bundle,
            skills_hub::inspect_skill_bundle_save,
            skills_hub::get_skill_save_history,
            skills_hub::inspect_skill_save_history,
            provider_history::discover_provider_history,
            provider_history::preview_provider_history,
            project_history::preview_project_history,
            project_history::import_project_history,
            project_history::get_project_history_receipt,
            project_history::get_project_history,
            project_history::read_project_history,
            project_history::search_project_history,
            project_history::select_project_history_context,
            project_history::preview_project_history_context,
            project_history::export_project_history,
            project_history::save_project_history_export,
            managed_runtime_probe::start_managed_runtime_probe,
            managed_runtime_probe::get_managed_runtime_probe,
            managed_runtime_probe::stop_managed_runtime_probe,
            workspace_recovery::get_workspace_recovery,
            workspace_recovery::get_workspace_recovery_receipt,
            workspace_recovery::cancel_unstarted_workspace,
            conversations::get_conversation_catalog,
            conversations::change_conversation,
            conversations::get_conversation_receipt,
            projects_folder::choose_local_project_folder,
            projects::get_project_catalog,
            projects::open_local_project,
            projects::submit_project_selection,
            projects::get_project_selection,
            projects::list_project_selections,
            projects::stop_project_selection,
            projects::acknowledge_project_selection,
            projects::get_project_open_receipt,
            projects::get_project_evidence,
            source_control::get_source_control_status,
            extensions::inspect_local_extension,
            extensions::install_local_extension,
            extensions::list_local_extensions,
            extensions::change_local_extension,
            extensions::get_extension_runtime,
            extensions::read_extension_asset,
            extensions::choose_local_extension,
            direct_chat::preview_direct_chat_continuation,
            direct_chat::read_direct_chat_continuation_receipt,
            direct_chat::checkpoint_evidence::read_direct_chat_checkpoint_evidence,
            direct_chat::checkpoint_evidence::search::search_direct_chat_checkpoints,
            direct_chat::checkpoint_evidence::search::read_searched_direct_chat_checkpoint,
            direct_chat::create_direct_chat_continuation,
            direct_chat::verify_direct_chat_continuation,
            direct_chat::cancel_direct_chat_continuation,
            direct_chat::set_direct_chat_failover_policy,
            direct_chat::get_direct_chat_skills,
            chat_export::get_chat_export_context,
            chat_export::list_chat_export_operations,
            chat_export::preview_chat_export,
            chat_export::checkpoints::preview_checkpoint_export,
            chat_export::memory::preview_memory_export,
            chat_export::save_chat_export,
            chat_export::inspect_chat_export,
            chat_export::cancel_chat_export,
            direct_chat_archive::read_direct_chat_archive_page,
            direct_chat::async_questions::read_direct_chat_async_question,
            direct_chat::async_questions::read_direct_chat_async_question_page,
            direct_chat_archive::search_chat_evidence,
            native_check_evidence_query::search_native_check_evidence,
            native_check_evidence_query::read_native_check_evidence,
            file_evidence_query::search_file_evidence,
            file_evidence_query::read_file_evidence,
            native_process_evidence_query::search_native_process_evidence,
            native_process_evidence_query::read_native_process_evidence_batch,
            direct_chat_archive::read_chat_evidence_event,
            direct_chat_archive::read_direct_chat_archive_raw,
            direct_chat_archive::get_direct_chat_archive_backfill,
            direct_chat_archive::advance_direct_chat_archive_backfill,
            peer_integration::run_peer_integration_checks,
            peer_integration::stop_peer_integration_checks,
            source_control::get_source_control_diff,
            source_control::start_source_control_operation,
            source_control::get_source_control_operation,
            project_diff::get_project_diff,
            project_diff::get_project_file_diff,
            get_snapshot,
            get_worker_turns,
            confirm_worker_turn,
            stop_worker_turn,
            get_worker_launches,
            get_worker_qualification,
            worker_tool_scope::get_worker_tool_scope_context,
            worker_tool_scope::set_worker_tool_scope,
            worker_tool_scope::get_worker_tool_scope_receipt,
            worker_tool_scope::get_worker_tool_scope_history,
            worker_tool_scope::get_worker_tool_scope_status,
            supervisor_instructions::get_supervisor_instructions,
            supervisor_review_selection::get_supervisor_review_selection,
            prepare_worker_turn,
            get_workspace_preparations,
            prepare_assignment_workspace,
            workspace_executor::dependencies::get_dependency_inputs,
            workspace_executor::dependencies::get_dependency_artifacts,
            workspace_executor::dependencies::change_dependency_input,
            workspace_executor::dependencies::get_dependency_input_receipt,
            workspace_executor::dependencies::prepare_dependency_workspace,
            workspace_executor::dependencies::get_dependency_workspace_owners,
            workspace_executor::dependencies::retry_dependency_workspace_ack,
            cancel_workspace_preparation,
            get_project_baseline,
            capture_project_baseline,
            get_startup_status,
            cancel_startup,
            get_recovery_status,
            get_team_inbox_ingestion_status,
            get_tool_approvals,
            get_worker_input_requests,
            answer_worker_input,
            get_tool_approval_history,
            decide_tool_request,
            retry_recovery,
            get_production_plan,
            create_production_team,
            finish_production_team,
            save_production_draft,
            approve_production_plan,
            retry_startup,
            create_project,
            propose_demo_plan,
            confirm_plan,
            advance_simulation,
            stop_team,
            restart_supervisor,
            search_evidence,
            preview_context,
            provider_readiness,
            get_connections,
            get_connection_history,
            inspect_connection,
            inspect_codex_runtime,
            get_runtime_inspection,
            get_runtime_inspection_history,
            signing_setup::inspect_experiment_signing,
            experiment_controls::prepare_native_experiment,
            experiment_controls::run_experiment_positive_control,
            experiment_controls::run_experiment_restricted_canary,
            experiment_controls::get_native_experiment_status,
            experiment_controls::get_native_experiment_history,
            experiment_controls::stop_native_experiment,
            get_qualification_experiments,
            get_experiment_workspace,
            get_project_check_catalog,
            change_project_check_catalog,
            get_project_check_receipt,
            get_project_check_history,
            reconcile_team_inbox,
            get_team_inbox_recipients,
            get_team_inbox,
            preview_team_context,
            read_team_evidence,
            get_worker_history,
            connect_provider,
            disconnect_provider
        ])
        .build(context)
        .expect("CodeSwitchOS could not start its desktop runtime")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, .. } = &event {
                if app.state::<editor_lifecycle::EditorLifecycle>().should_prevent_exit() {
                    api.prevent_exit();
                    let _ = app.emit("codeswitch-editor-close-requested", ());
                }
            }
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<Arc<codex_demo::DemoBroker>>().shutdown();
                app.state::<Arc<direct_chat::DirectChatBroker>>().shutdown();
                app.state::<Arc<direct_chat::ClaudeLoginBroker>>().shutdown();
                app.state::<Arc<direct_chat::CodexLoginBroker>>().shutdown();
                learning_evaluation::stop_all_learning_checks();
                native_activity::direct_chat_preparation::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::project_selection::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::learning_evaluation_prepare::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::simulation_command::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::provider_connections::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::learning_memory::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::learning_review::stop_all(&app.state::<DesktopState>().native_activity);
                native_activity::learning_reviewer::stop_all(&app.state::<DesktopState>().native_activity);
                peer_integration::stop_all_checks();
                app.state::<Arc<ide_workspace::IdeWorkspaceBroker>>().shutdown();
                app.state::<Arc<ide_workspace::IdeServiceBroker>>().shutdown();
                app.state::<DesktopState>().experiment.shutdown();
                app.state::<DesktopState>().candidates.shutdown();
                app.state::<DesktopState>().worker_tool_scope.shutdown();
                app.state::<DesktopState>().skills.learning.shutdown();
                app.state::<DesktopState>().inbox_ingestion.stop();
                app.state::<DesktopState>().managed_probes.shutdown();
                app.state::<DesktopState>().workspaces.cancel_all();
                app.state::<DesktopState>().supervisor_dispatch.shutdown();
            }
        });
}
