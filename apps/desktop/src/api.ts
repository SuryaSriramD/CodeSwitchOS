import { createSimulationCommandsApi } from "./simulation-command-api";
import { simulationOwner } from "./simulation-command-owner";
import { createProviderCurrentApi } from "./provider-current-api";
import { createGithubIssueTaskApi } from "./github-issue-task-api";
import { createGithubPublicationWorkflowApi } from "./github-publication-workflow-api";
import { createGithubPublicationConsentApi } from "./github-publication-consent-api";
import { createGithubPublicationCredentialApi } from "./github-publication-credential-api";
import { createGithubPublicationApi } from "./github-publication-api";
import { createExternalHistoryApi } from "./external-history-api";
import { createExternalBrokerApi } from "./external-broker-api";
import { createExternalConsentApi } from "./external-consent-api";
import { createExternalCredentialSetupApi } from "./external-credentials-api";
import { createFileEvidenceApi } from "./file-evidence-api";
import { createChatExportApi } from "./chat-export-api";
import { createSourceControlApi } from "./source-control-api";
import { createOfflineBackupApi } from "./offline-backup-api";
import { createWorkerInputApi } from "./worker-input-api";
import { createProjectConversationsApi } from "./project-conversations-api";
import { createSupervisorDispatchApi } from "./supervisor-dispatch-api";
import { createIntegrationCandidatesApi } from "./integration-candidates-api";
import { createDependencyInputsApi } from "./dependency-inputs-api";
import { createSkillsHubApi } from "./skills-hub-api";
import { createNativeExperimentApi } from "./native-experiment-api";
import { createProjectHistoryApi } from "./project-history-api";
import { createChatArchiveApi } from "./chat-archive-api";
import { createNativeProcessEvidenceApi } from "./native-process-evidence-api";
import { createNativeCheckEvidenceApi } from "./native-check-evidence-api";
import { invoke, isTauri } from "@tauri-apps/api/core";
import type {
  AppSnapshot,
  ProjectCheckCatalogView,
  ProjectCheckReceipt,
  ProjectCheckHistoryPage,
  QualificationExperimentView,
  ExperimentWorkspaceView,
  ExperimentSigningPreflight,
  ManagedRuntimeProbeView,
  WorkspaceRecoveryPage,
  WorkspaceRecoveryReceiptView,
  LocalProjectFolderSelection,
  ProjectCatalogView,
  ProjectOpenReceipt,
  ProjectSelectionView,
  ProjectEvidenceView,
  ProjectDiffView,
  ProjectFileDiffView,
  ConnectionObservation,
  RuntimeInspectionRecord,
  RuntimeInspectionHistoryPage,
  ConnectionRegistry,
  ConnectionHistoryPage,
  ContextPackage,
  CoordinatorApi,
  ApprovalTurnView,
  WorkerTurnView,
  WorkerLaunchView,
  WorkerToolScopeContext,
  WorkerToolScopeReceipt,
  WorkerToolScopeLookup,
  WorkerToolScopeHistoryPage,
  WorkerToolScopeStatus,
  WorkerQualificationPage,
  SupervisorInstructionsPage,
  WorkerRequestView,
  WorkerHistoryPage,
  WorkerTurnConfirmationReceipt,
  WorkerTurnStopReceipt,
  ApprovalHistoryPage,
  ToolDecisionReceipt,
  WorkspaceExecutorView,
  WorkspaceCancelReceipt,
  EvidenceEvent,
  ProviderReadiness,
  ProductionPlanView,
  StartupStatus,
  RecoveryStatus,
  ProjectBaselineView,
  TeamInboxIngestionView,
  TeamInboxRecipients,
  RecipientInboxPage,
  TeamContextPreview,
  TeamEvidenceRead,
  TeamInboxIngestionStatus,
} from "@codeswitchos/shared";
import { createDemoApi } from "./demo";

export function createCoordinatorApi(): CoordinatorApi {
  if (!isTauri()) return createDemoApi();
  const mutation = <T = AppSnapshot>(
    command: string,
    expectedRevision: number,
    input = {},
  ) =>
    invoke<T>(command, {
      ...input,
      expectedRevision,
      commandId: crypto.randomUUID(),
    });
  const api: CoordinatorApi = {
    simulationCommands: createSimulationCommandsApi(invoke),
    transport: "native",
    externalCredentials: createExternalCredentialSetupApi(invoke),
    githubPublicationCredentials: createGithubPublicationCredentialApi(invoke),
    githubPublicationConsent: createGithubPublicationConsentApi(invoke),
    externalConsent: createExternalConsentApi(invoke),
    externalBroker: createExternalBrokerApi(invoke),
    externalHistory: createExternalHistoryApi(invoke),
    githubPublication: createGithubPublicationApi(invoke),
    githubIssueTasks: createGithubIssueTaskApi(invoke),
    githubPublicationWorkflow: createGithubPublicationWorkflowApi(invoke),
    ...createSourceControlApi(invoke),
    ...createOfflineBackupApi(invoke),
    ...createNativeExperimentApi(invoke),
    ...createProjectHistoryApi(invoke),
    ...createChatArchiveApi(invoke),
    ...createNativeProcessEvidenceApi(invoke),
    ...createNativeCheckEvidenceApi(invoke),
    ...createFileEvidenceApi(invoke),
    ...createChatExportApi(invoke),
    ...createSkillsHubApi(invoke),
    ...createDependencyInputsApi(invoke),
    ...createIntegrationCandidatesApi(invoke),
    ...createWorkerInputApi(invoke),
    ...createProjectConversationsApi(invoke),
    ...createSupervisorDispatchApi(invoke),
    getProjectCheckCatalog: request => invoke<ProjectCheckCatalogView>("get_project_check_catalog", { request }),
    changeProjectCheckCatalog: request => invoke<ProjectCheckReceipt>("change_project_check_catalog", { request }),
    getProjectCheckReceipt: request => invoke<ProjectCheckReceipt | null>("get_project_check_receipt", { request }),
    getProjectCheckHistory: request => invoke<ProjectCheckHistoryPage>("get_project_check_history", { request }),
    inspectExperimentSigning: () => invoke<ExperimentSigningPreflight>("inspect_experiment_signing"),
    getExperimentWorkspace: () => invoke<ExperimentWorkspaceView>("get_experiment_workspace"),
    getQualificationExperiments: () => invoke<QualificationExperimentView>("get_qualification_experiments"),
    startManagedRuntimeProbe: (request) => invoke<ManagedRuntimeProbeView>("start_managed_runtime_probe", { request }),
    stopManagedRuntimeProbe: (request) => invoke<ManagedRuntimeProbeView>("stop_managed_runtime_probe", { request }),
    getManagedRuntimeProbe: (request) => invoke<ManagedRuntimeProbeView | null>("get_managed_runtime_probe", { request }),
    getWorkspaceRecovery: (request) => invoke<WorkspaceRecoveryPage>("get_workspace_recovery", { request }),
    getWorkspaceRecoveryReceipt: (request) => invoke<WorkspaceRecoveryReceiptView>("get_workspace_recovery_receipt", { request }),
    cancelUnstartedWorkspace: (request) => invoke<WorkspaceRecoveryReceiptView>("cancel_unstarted_workspace", { request }),
    chooseLocalProjectFolder: request => invoke<LocalProjectFolderSelection | null>("choose_local_project_folder", { request }),
    getProjectCatalog: () => invoke<ProjectCatalogView>("get_project_catalog"),
    projectSelection: {
      submit: request => invoke<ProjectSelectionView>("submit_project_selection", { request }),
      status: request => invoke<ProjectSelectionView>("get_project_selection", { request }),
      list: () => invoke<ProjectSelectionView[]>("list_project_selections"),
      stop: request => invoke<ProjectSelectionView>("stop_project_selection", { request }),
      acknowledge: request => invoke<void>("acknowledge_project_selection", { request }),
    },
    openLocalProject: (request) => invoke<ProjectOpenReceipt>("open_local_project", { request }),
    getProjectOpenReceipt: (request) => invoke<ProjectOpenReceipt | null>("get_project_open_receipt", { request }),
    getProjectEvidence: (request) => invoke<ProjectEvidenceView>("get_project_evidence", { request }),
    getProjectDiff: (request) => invoke<ProjectDiffView>("get_project_diff", { request }),
    getProjectFileDiff: (request) => invoke<ProjectFileDiffView>("get_project_file_diff", { request }),
    getStartupStatus: () => invoke<StartupStatus>("get_startup_status"),
    getSnapshot: () => invoke<AppSnapshot>("get_snapshot"),
    retryStartup: () => invoke<StartupStatus>("retry_startup"),
    cancelStartup: (request) => invoke<StartupStatus>("cancel_startup", request),
    getWorkerLaunches: () => invoke<WorkerLaunchView[]>("get_worker_launches"),
    getWorkerToolScopeContext: request => invoke<WorkerToolScopeContext>("get_worker_tool_scope_context", { request }),
    setWorkerToolScope: request => invoke<WorkerToolScopeReceipt>("set_worker_tool_scope", { request }),
    getWorkerToolScopeReceipt: request => invoke<WorkerToolScopeLookup>("get_worker_tool_scope_receipt", { request }),
    getWorkerToolScopeHistory: request => invoke<WorkerToolScopeHistoryPage>("get_worker_tool_scope_history", { request }),
    getWorkerToolScopeStatus: request => invoke<WorkerToolScopeStatus>("get_worker_tool_scope_status", { request }),
    getSupervisorInstructions: (request) => invoke<SupervisorInstructionsPage>("get_supervisor_instructions", { request }),
    getWorkerQualification: (request) => invoke<WorkerQualificationPage>("get_worker_qualification", { request }),
    reconcileTeamInbox: (request) => invoke<TeamInboxIngestionView>("reconcile_team_inbox", { request }),
    getTeamInboxRecipients: (teamId) => invoke<TeamInboxRecipients>("get_team_inbox_recipients", { teamId }),
    getTeamInbox: (request) => invoke<RecipientInboxPage>("get_team_inbox", { request }),
    previewTeamContext: (request) => invoke<TeamContextPreview>("preview_team_context", { request }),
    readTeamEvidence: (request) => invoke<TeamEvidenceRead>("read_team_evidence", { request }),
    getTeamInboxIngestionStatus: () => invoke<TeamInboxIngestionStatus>("get_team_inbox_ingestion_status"),
    prepareWorkerTurn: (request) => invoke<WorkerRequestView>("prepare_worker_turn", { request }),
    getWorkerTurns: () => invoke<WorkerTurnView[]>("get_worker_turns"),
    getWorkerHistory: (request) => invoke<WorkerHistoryPage>("get_worker_history", { request }),
    confirmWorkerTurn: (request) => invoke<WorkerTurnConfirmationReceipt>("confirm_worker_turn", { request }),
    stopWorkerTurn: (request) => invoke<WorkerTurnStopReceipt>("stop_worker_turn", { request }),
    getToolApprovals: () => invoke<ApprovalTurnView[]>("get_tool_approvals"),
    getToolApprovalHistory: (request) => invoke<ApprovalHistoryPage>("get_tool_approval_history", { request }),
    decideToolRequest: (request) => invoke<ToolDecisionReceipt>("decide_tool_request", { request }),
    getRecoveryStatus: () => invoke<RecoveryStatus>("get_recovery_status"),
    getWorkspacePreparations: () => invoke<WorkspaceExecutorView[]>("get_workspace_preparations"),
    prepareAssignmentWorkspace: (request) => invoke<WorkspaceExecutorView>("prepare_assignment_workspace", { request }),
    cancelWorkspacePreparation: (request) => invoke<WorkspaceCancelReceipt>("cancel_workspace_preparation", { request }),
    retryRecovery: () => invoke<RecoveryStatus>("retry_recovery"),
    getProjectBaseline: () =>
      invoke<ProjectBaselineView>("get_project_baseline"),
    captureProjectBaseline: (request) =>
      invoke<ProjectBaselineView>("capture_project_baseline", { request }),
    getProductionPlan: () => invoke<ProductionPlanView>("get_production_plan"),
    createProductionTeam: (request) =>
      invoke<ProductionPlanView>("create_production_team", { request }),
    finishProductionTeam: (request) =>
      invoke<ProductionPlanView>("finish_production_team", { request }),
    saveProductionDraft: (request) =>
      invoke<ProductionPlanView>("save_production_draft", { request }),
    approveProductionPlan: (request) =>
      invoke<ProductionPlanView>("approve_production_plan", { request }),
    createProject: (input, revision) =>
      mutation("create_project", revision, input),
    proposeDemoPlan: (input, revision) =>
      simulationOwner(api).run({ type: "proposeDemoPlan", ...input }, revision),
    confirmPlan: (revision) => simulationOwner(api).run({ type: "confirmPlan" }, revision),
    advanceSimulation: (revision) => simulationOwner(api).run({ type: "advanceSimulation" }, revision),
    stopTeam: (revision) => simulationOwner(api).run({ type: "stopTeam" }, revision),
    restartSupervisor: (revision) => simulationOwner(api).run({ type: "restartSupervisor" }, revision),
    searchEvidence: (query) =>
      invoke<EvidenceEvent[]>("search_evidence", { query }),
    previewContext: (request) =>
      invoke<ContextPackage>("preview_context", { request }),
    providerReadiness: () => invoke<ProviderReadiness[]>("provider_readiness"),
    providerCurrent: createProviderCurrentApi(invoke),
    getConnections: () => invoke<ConnectionRegistry>("get_connections"),
    getConnectionHistory: (request) => invoke<ConnectionHistoryPage>("get_connection_history", { request }),
    inspectCodexRuntime: (request) => invoke<RuntimeInspectionRecord>("inspect_codex_runtime", { request }),
    getRuntimeInspection: (request) => invoke<RuntimeInspectionRecord | null>("get_runtime_inspection", { request }),
    getRuntimeInspectionHistory: (request) => invoke<RuntimeInspectionHistoryPage>("get_runtime_inspection_history", { request }),
    inspectConnection: (provider) =>
      invoke<ConnectionObservation>("inspect_connection", { provider }),
    connectProvider: (input, revision) =>
      mutation<ConnectionRegistry>("connect_provider", revision, input),
    disconnectProvider: (provider, revision) =>
      mutation<ConnectionRegistry>("disconnect_provider", revision, {
        provider,
      }),
  };
  return api;
}
