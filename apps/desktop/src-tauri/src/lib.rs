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
    connections::{ConnectionCommand, ConnectionOperation, ConnectionRegistry},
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
use codeswitch_storage::{app_key, BlobStore, Store};
use fs2::FileExt;
use serde::Serialize;
use std::sync::{atomic::AtomicBool, Arc, Mutex};
use tauri::{Manager, State};
use zeroize::Zeroizing;

mod conversations;
mod experiment_broker;
mod experiment_controls;
mod integration_candidates;
mod learning_hub;
mod native_export_save;
mod offline_backup;
mod project_diff;
mod project_history;
mod projects;
mod provider_history;
mod signing_setup;
mod skills_hub;
mod startup;
mod workspace_recovery;
use startup::{Startup, StartupStatus};
mod project_capture;
mod supervisor_instructions;
mod supervisor_review_selection;
use project_capture::{CaptureState, ProjectCaptureJob, ProjectCaptureStatus};
mod recovery;
use recovery::{RecoveryJob, RecoveryStatus};
mod inbox_ingestion;
use inbox_ingestion::{InboxIngestion, InboxIngestionOwner, InboxIngestionStatus};
mod managed_runtime_probe;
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
    let workspaces = Arc::clone(&state.workspaces);
    let turns = Arc::clone(&state.worker_turns);
    let approvals = Arc::clone(&state.approvals);
    tauri::async_runtime::spawn_blocking(move || {
        dispatch.prepare(runtime, &workspaces, turns, approvals, request)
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
    _application_lock: std::fs::File,
}

struct DesktopState {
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
    let runtime = state.startup.runtime()?;
    let job = ProjectCaptureJob::prepare(Arc::clone(&runtime), request)?;
    // The job owns the capture gate and runtime/application lock until the
    // blocking work ends, even if the renderer abandons its response future.
    let baseline = tauri::async_runtime::spawn_blocking(move || job.run())
        .await
        .map_err(|_| {
            "Project snapshot was interrupted. Refresh its saved selection before retrying."
                .to_string()
        })??;
    Ok(DesktopBaselineView {
        baseline,
        capture_status: ProjectCaptureJob::status(&runtime)?,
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
    _application_lock: std::fs::File,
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
    tauri::async_runtime::spawn_blocking(move || {
        let (job, service, session, application_lock) = {
            let runtime = runtime.lock().map_err(|_| "Recovery is unavailable")?;
            (
                Arc::clone(&runtime.recovery),
                Arc::clone(&runtime.service),
                Arc::clone(&runtime.execution_session),
                runtime
                    ._application_lock
                    .try_clone()
                    .map_err(|_| "Application ownership could not be retained")?,
            )
        };
        job.start(service, session, application_lock)
    })
    .await
    .map_err(|_| "Recovery could not start. Refresh its saved status.".to_string())?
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
        .start(move || open_service(&app, recovery, ingestion))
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
fn propose_demo_plan(
    state: State<'_, DesktopState>,
    objective: String,
    supervisor_provider: Provider,
    worker_providers: [Provider; 2],
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(
        &state,
        expected_revision,
        command_id,
        Operation::ProposeDemoPlan {
            objective,
            supervisor_provider,
            worker_providers,
        },
    )
}

#[tauri::command]
fn confirm_plan(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(
        &state,
        expected_revision,
        command_id,
        Operation::ConfirmPlan,
    )
}

#[tauri::command]
fn advance_simulation(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(
        &state,
        expected_revision,
        command_id,
        Operation::AdvanceSimulation,
    )
}

#[tauri::command]
fn stop_team(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(&state, expected_revision, command_id, Operation::StopTeam)
}

#[tauri::command]
fn restart_supervisor(
    state: State<'_, DesktopState>,
    expected_revision: u64,
    command_id: String,
) -> Result<AppSnapshot, String> {
    mutate(
        &state,
        expected_revision,
        command_id,
        Operation::RestartSupervisor,
    )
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
    let (service, session) = runtime_inspection_context(&state)?;
    let broker = Arc::clone(&state.runtime_inspection);
    tauri::async_runtime::spawn_blocking(move || broker.inspect(&service, &session, &request))
        .await
        .map_err(|_| {
            "Runtime inspection reply was interrupted. Check this exact request.".to_string()
        })?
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
) -> Result<DesktopRuntime, String> {
    let directory = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?;
    std::fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    // Acquire cross-process ownership before either creating the key or opening the database.
    let application_lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("application.lock"))
        .map_err(|error| error.to_string())?;
    application_lock.try_lock_exclusive().map_err(|_| {
        "CodeSwitchOS is already using this application store. Close the other instance first."
            .to_string()
    })?;
    let database = directory.join("projects.db");
    let key = Zeroizing::new(
        app_key(
            "dev.codeswitchos.desktop",
            "database-v1",
            may_create_application_key(&directory)?,
        )
        .map_err(|error| format!("Encrypted storage could not unlock: {error}"))?,
    );
    let service = Store::open(&database, &key)
        .map(CoordinatorService::new)
        .map_err(|error| format!("Encrypted storage could not open: {error}"))?;
    // BlobStore derives a distinct key; neither key leaves the core. Open it
    // while the same application lock and database key are still held.
    let blobs = BlobStore::open(directory.join("blobs"), &key)
        .map_err(|error| format!("Encrypted snapshots could not open: {error}"))?;
    let execution_session = service
        .begin_execution_lifecycle()
        .map_err(|error| format!("Execution recovery could not initialize: {error}"))?;
    let capture_state = CaptureState::restore(&service, &execution_session)?;
    let service = Arc::new(service);
    let execution_session = Arc::new(execution_session);
    recovery.start(
        Arc::clone(&service),
        Arc::clone(&execution_session),
        application_lock
            .try_clone()
            .map_err(|_| "Application ownership could not be retained")?,
    )?;
    let inbox_owner = ingestion.start(
        Arc::clone(&service),
        Arc::clone(&execution_session),
        application_lock
            .try_clone()
            .map_err(|_| "Shared evidence ownership could not be retained")?,
    )?;
    Ok(DesktopRuntime {
        service,
        execution_session,
        blobs: Arc::new(blobs),
        capture_busy: Arc::new(AtomicBool::new(false)),
        capture_state: Arc::new(Mutex::new(capture_state)),
        recovery,
        _inbox_owner: Some(inbox_owner),
        application_directory: directory.clone(),
        workspace_root: directory.join("workspaces"),
        _application_lock: application_lock,
    })
}

fn may_create_application_key(directory: &std::path::Path) -> Result<bool, String> {
    // Existing encrypted blobs are storage too. A missing database must not
    // permit a replacement key that would strand a surviving capture archive.
    for name in ["projects.db", "blobs"] {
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
    tauri::Builder::default()
        .setup(|app| {
            let startup = Arc::new(Startup::new());
            let recovery = RecoveryJob::new();
            let ingestion = InboxIngestion::new();
            app.manage(DesktopState {
                offline_backup: Arc::new(offline_backup::OfflineBackupBroker::default()),
                history: Arc::new(project_history::HistoryBroker::default()),
                provider_history: Arc::new(provider_history::ProviderHistoryBroker::default()),
                skills: Arc::new(skills_hub::SkillsBroker::default()),
                candidates: Arc::new(integration_candidates::CandidateBroker::default()),
                experiment: experiment_broker::DesktopExperimentBroker::new(),
                managed_probes: Arc::new(managed_runtime_probe::ManagedRuntimeProbeBroker::default()),
                inbox_ingestion: ingestion.clone(),
                runtime_inspection: Arc::new(runtime_inspection::RuntimeInspectionBroker::default()),
                worker_turns: Arc::new(WorkerTurnRegistry::default()),
                worker_dispatch: Arc::new(WorkerDispatch::default()),
                worker_tool_scope: Arc::new(worker_tool_scope::WorkerToolScopeBroker::default()),
                supervisor_dispatch: Arc::new(supervisor_dispatch::SupervisorDispatch::default()),
                workspaces: WorkspaceExecutor::new(),
                approvals: Arc::new(ApprovalRegistry::default()),
                startup: Arc::clone(&startup),
                recovery: Arc::clone(&recovery),
            });
            // The explicit launch choice precedes Keychain, Store and provider
            // work. retry_startup is also the initial Open workspace action.
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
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
            projects::get_project_catalog,
            projects::open_local_project,
            projects::get_project_open_receipt,
            projects::get_project_evidence,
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
        .build(tauri::generate_context!())
        .expect("CodeSwitchOS could not start its desktop runtime")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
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
