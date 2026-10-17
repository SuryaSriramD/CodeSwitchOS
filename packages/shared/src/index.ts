import type { SimulationCommandsApi } from "./simulation-commands";
export type { SimulationCommandsApi, SimulationCommandView, SimulationOperation, SimulationRequest } from "./simulation-commands";
import type { ProviderCurrentApi } from "./provider-current";
export * from "./provider-current";
export * from "./learning-memory";
import type { GithubIssueTaskApi } from "./github-issue-task";
export type { GithubIssueTaskApi, GithubIssueTaskSelection, GithubIssueTaskView, GithubIssueTaskResult, GithubIssueTaskPage } from "./github-issue-task";
import type { GithubPublicationWorkflowApi } from "./github-publication-workflow";
export * from "./github-publication-workflow";
import type { GithubPublicationConsentApi } from "./github-publication-consent";
export type { GithubPublicationConsentApi, GithubPublicationConsentSelection, GithubPublicationConsentView, GithubPublicationConsentPreview, GithubPublicationRight } from "./github-publication-consent";
import type { GithubPublicationCredentialApi } from "./github-publication-credential";
export type { GithubPublicationCredentialApi, GithubPublicationCredentialView, GithubPublicationCredentialPhase } from "./github-publication-credential";
import type { GithubPublicationApi } from "./github-publication";
export * from "./github-publication";
import type { ExternalHistoryApi } from "./external-history";
export * from "./external-history";
import type { ExternalBrokerApi } from "./external-broker";
export * from "./external-broker";
import type { ExternalConsentApi } from "./external-consent";
export * from "./external-consent";
export * from "./learning-review";
import type { ExternalCredentialSetupApi } from "./external-credentials";
export type { ExternalCredentialSetupApi, ExternalCredentialSetupView, ExternalCredentialSetupPhase } from "./external-credentials";
export * from "./checkpoint-search";
import type { CheckpointSearchApi } from "./checkpoint-search";
export * from "./file-evidence";
export * from "./evidence-search-dates";
import type { FileEvidenceApi } from "./file-evidence";
export * from "./native-process-evidence";
export * from "./native-check-evidence";
import type { NativeCheckEvidenceApi } from "./native-check-evidence";
import type { NativeProcessEvidenceApi } from "./native-process-evidence";
export * from "./chat-export";
import type { ChatExportApi } from "./chat-export";
export * from "./source-control";
export * from "./chat-archive";
import type { ChatArchiveApi } from "./chat-archive";
import type { SourceControlApi } from "./source-control";
export * from "./offline-backup";
import type { OfflineBackupApi } from "./offline-backup";
export * from "./worker-input";
export * from "./worker-tool-scope";
import type { WorkerToolScopeContextRequest, WorkerToolScopeContext, SetWorkerToolScope, WorkerToolScopeReceipt, WorkerToolScopeHistoryRequest, WorkerToolScopeHistoryPage, WorkerToolScopeLookup, WorkerToolScopeStatus } from "./worker-tool-scope";
import type { WorkerInputApi } from "./worker-input";
export * from "./project-conversations";
import type { ProjectConversationsApi } from "./project-conversations";
export * from "./supervisor-dispatch";
import type { SupervisorDispatchApi } from "./supervisor-dispatch";
export * from "./integration-candidates";
import type { IntegrationCandidatesApi } from "./integration-candidates";
export * from "./dependency-inputs";
import type { DependencyInputsApi } from "./dependency-inputs";
export * from "./skills-hub";
import type { SkillsHubApi } from "./skills-hub";
export * from "./native-experiment";
export * from "./project-history";
export * from "./provider-history";
export * from "./project-history-save";
import type { ProjectHistoryApi } from "./project-history";
import type { ProjectHistorySaveApi } from "./project-history-save";
import type { NativeExperimentApi } from "./native-experiment";
export * from "./experiment-signing";
import type { ExperimentSigningPreflight } from "./experiment-signing";
export * from "./project-checks";
import type { ProjectCheckCatalogRequest, ProjectCheckCatalogView, ProjectCheckMutationRequest, ProjectCheckReceiptRequest, ProjectCheckReceipt, ProjectCheckHistoryRequest, ProjectCheckHistoryPage } from "./project-checks";
export * from "./experiment-workspace";
import type { ExperimentWorkspaceView } from "./experiment-workspace";
export * from "./qualification-experiments";
import type { QualificationExperimentView } from "./qualification-experiments";
export * from "./managed-runtime-probe";
import type { StartManagedRuntimeProbeRequest, StopManagedRuntimeProbeRequest, ManagedProbeReadRequest, ManagedRuntimeProbeView } from "./managed-runtime-probe";
export * from "./supervisor-instructions";
import type { SupervisorInstructionsRequest, SupervisorInstructionsPage } from "./supervisor-instructions";
import type { WorkspaceRecoveryRequest, WorkspaceRecoveryPage, CancelUnstartedWorkspaceRequest, WorkspaceRecoveryReceiptView } from "./workspace-recovery";
export * from "./workspace-recovery";
import type { ProjectSelectionApi, ChooseLocalProjectFolderRequest, LocalProjectFolderSelection, ProjectCatalogView, OpenProjectRequest, ProjectOpenReceipt, ProjectEvidenceRequest, ProjectEvidenceView } from "./projects";
export * from "./projects";
import type { ProjectDiffRequest, ProjectFileDiffRequest, ProjectDiffView, ProjectFileDiffView } from "./project-diff";
export * from "./project-diff";
/** IPC contract. These camelCase shapes mirror Rust's serialized DTOs. */
import type { WorkerQualificationRequest, WorkerQualificationPage } from "./qualification";
export * from "./qualification";
import type { ReconcileTeamInboxRequest, TeamInboxIngestionView, TeamInboxRecipients, RecipientInboxQuery, RecipientInboxPage } from "./team-inbox";
import type { TeamContextPreviewRequest, TeamContextPreview, TeamEvidenceReadRequest, TeamEvidenceRead } from "./team-context-preview";
import type { TeamInboxIngestionStatus } from "./team-inbox-ingestion";
export * from "./team-inbox-ingestion";
export * from "./team-context-preview";
export * from "./team-inbox";
export type Provider = "claude" | "codex";
export type EvidenceKind = "declared" | "observed" | "validated" | "system";
export type AgentStatus =
  | "idle"
  | "planning"
  | "working"
  | "blocked"
  | "completed"
  | "stopped";

export interface Project {
  id: string;
  name: string;
  rootPath: string;
  createdAt: string;
}

export interface Agent {
  id: string;
  name: string;
  role: "supervisor" | "worker";
  provider: Provider;
  status: AgentStatus;
  generation: number;
  assignmentId?: string;
  currentTask: string;
  contextWatermark: number;
}

export interface Assignment {
  id: string;
  title: string;
  scope: string[];
  acceptanceChecks: string[];
  dependsOn: string[];
  workerId: string;
}

export interface Plan {
  revision: number;
  status: "draft" | "approved";
  assignments: Assignment[];
}

export interface TeamSession {
  id: string;
  status: "draft" | "running" | "paused" | "completed" | "stopped";
  objective: string;
  supervisor: Agent;
  workers: Agent[];
  plan: Plan;
  simulationStep: number;
}

export interface EvidenceEvent {
  id: string;
  sequence: number;
  timestamp: string;
  actorId: string;
  actorName: string;
  kind: EvidenceKind;
  title: string;
  detail: string;
  simulation: boolean;
  /** Legacy records may lack provenance and cannot enter a current-team context package. */
  teamId?: string | null;
  conversationId?: string | null;
  sourceRevision?: number | null;
  requiredContext?: boolean;
}

export interface PeerUpdateDelivery {
  id: string;
  sourceAgentId: string;
  targetAgentId: string;
  sourceEventId: string;
  watermark: number;
  status: "published" | "queued" | "included" | "acknowledged";
  summary: string;
}

export interface Capability {
  id: string;
  name: string;
  status: "available" | "unavailable" | "unverified";
  detail: string;
}

export interface AppSnapshot {
  revision: number;
  mode: "simulation";
  storage: "memory" | "encrypted";
  project: Project | null;
  team: TeamSession | null;
  events: EvidenceEvent[];
  deliveries: PeerUpdateDelivery[];
  capabilities: Capability[];
}

export interface ProviderReadiness {
  provider: Provider;
  installed: boolean;
  version: string | null;
  authentication: "unchecked" | "authenticated" | "unauthenticated" | "unknown";
  executionEligible: boolean;
  detail: string;
}

export type ConnectionAuthMode = "subscription" | "apiOrCloud" | "unknown";

/** Fresh, read-only native account status. It does not authorize execution. */
export interface ConnectionObservation {
  provider: Provider;
  installed: boolean;
  version: string | null;
  authentication: "authenticated" | "unauthenticated" | "unknown";
  authMode: ConnectionAuthMode;
  accountFingerprint: string | null;
  accountLabel: string | null;
  observedAt: string;
  billingSource: "unknown";
  credentialPrecedenceVerified: boolean;
  executionEligible: false;
  detail: string;
}

export type ReportedSandbox = "readOnly" | "workspaceWrite" | "fullAccess" | "unknown";
export type ReportedApproval = "onRequest" | "onFailure" | "untrusted" | "never" | "granular" | "unknown";
export type ReportedLogin = "chatgpt" | "api" | "unspecified" | "unknown";
export type ReportedModelProvider = "openai" | "other" | "unspecified" | "unknown";
export interface CodexConfigurationSummary {
  sandbox: ReportedSandbox;
  approval: ReportedApproval;
  forcedLogin: ReportedLogin;
  modelProvider: ReportedModelProvider;
  workspaceNetworkAccess: boolean | null;
  customProvidersPresent: boolean | null;
  mcpConfigurationPresent: boolean | null;
  hooksConfigurationPresent: boolean | null;
}
export interface MeasuredExecutable {
  path: string;
  sha256: string;
  sizeBytes: number;
  device: string;
  inode: string;
  fileMode: number;
  modifiedAtNs: string;
  changedAtNs: string;
}
export interface InspectionEnvironment {
  credentialOverridesPresent: boolean;
  providerEndpointOverridesPresent: boolean;
  runtimeHomeOverridePresent: boolean;
}
export type InspectionLimitation = "installationScopeOnly" | "partialConfiguration" | "measuredFileOnly"
  | "accountIdentityIncomplete" | "credentialPrecedenceUnverified" | "chargeExposureUnknown"
  | "containmentUnverified" | "lifecycleUnverified";
/** Historical current-app host facts only; no guest/provider/account qualification. */
export interface ContinuityIsolationObservation {
  scope: "currentProcess";
  platform: "macos" | "unsupported";
  virtualization: "supported" | "unsupported" | "apiUnavailable" | "unknown";
  entitlement: "present" | "absent" | "disabled" | "invalidType" | "unknown";
  provisioning: "nativeGuestOwnerUnavailable";
  execution: "unavailable";
}
/** Installation observations cannot enroll a profile or authorize execution. */
export interface CodexRuntimeInspection {
  provider: Provider;
  observedAt: string;
  executable: MeasuredExecutable;
  runtimeVersion: string;
  inspectionCwd: string;
  environment: InspectionEnvironment;
  configuration: CodexConfigurationSummary;
  connection: ConnectionObservation;
  inspectionDigest: string;
  executionEligible: boolean;
  credentialPrecedenceVerified: boolean;
  limitations: InspectionLimitation[];
  continuityIsolation?: ContinuityIsolationObservation;
}

export interface InspectCodexRuntimeRequest { commandId: string; }
export interface RuntimeInspectionSource {
  commandId: string;
  eventId: string;
  eventSequence: number;
  revision: number;
  kind: string;
}
/** Persisted inspection facts never qualify or enroll a runtime. */
export interface RuntimeInspectionRecord {
  commandId: string;
  sequence: number;
  revision: number;
  coreInstance: string;
  coreGeneration: number;
  startedAt: string;
  completedAt: string | null;
  state: "pending" | "completed" | "failed" | "interrupted";
  report: CodexRuntimeInspection | null;
  issue: "probeFailed" | "ownerLost" | null;
  sources: RuntimeInspectionSource[];
  executionEligible: false;
}
export interface RuntimeInspectionHistoryRequest { beforeSequence: number | null; limit: number; }
export interface RuntimeInspectionHistoryPage { items: RuntimeInspectionRecord[]; nextBeforeSequence: number | null; }

export interface ProviderConnection {
  id: string;
  provider: Provider;
  accountFingerprint: string;
  accountLabel: string | null;
  authMode: ConnectionAuthMode;
  version: string;
  connectedAt: string;
  lastObservedAt: string;
  status: "connected" | "disconnected";
  generation: number;
  executionEligible: false;
  detail: string;
}

/** Registry revisions are independent of project/simulation revisions. */
export interface ConnectionRegistry {
  revision: number;
  connections: ProviderConnection[];
}

export interface ConnectionHistoryPage {
  historical: true;
  entries: { original: string; registry: ConnectionRegistry }[];
  throughRevision: number | null;
  nextRevision: number | null;
  omissions: string[];
}

export interface ConnectProviderInput {
  provider: Provider;
  expectedFingerprint: string;
  expectedRuntimeVersion: string;
}

export interface CreateProjectInput {
  name: string;
  rootPath: string;
}

export interface ProposeDemoPlanInput {
  objective: string;
  supervisorProvider: Provider;
  workerProviders: [Provider, Provider];
}

export interface ContextPreviewRequest {
  recipientId: string;
  expectedRevision: number;
  maxBytes: number;
  excludedEventIds: string[];
}

export type ContextPhase =
  | { type: "draftPlanning"; draftRevision: number }
  | { type: "approvedExecution" }
  | { type: "simulation" }
  | { type: "legacy" };

export interface ContextBinding {
  phase: ContextPhase;
  projectId: string;
  conversationId: string;
  teamId: string;
  recipientId: string;
  assignmentId: string | null;
  supervisorGeneration: number;
  assignmentGeneration: number | null;
  accountBindingId: string | null;
  accountGeneration: number | null;
  workspaceId: string | null;
  workspaceGeneration: number | null;
  policyRevision: number;
  approvedPlanRevision: number;
  sourceRevision: number;
  evidenceWatermark: number;
  simulation: boolean;
}

export interface ContextPackage {
  manifest: {
    schemaVersion: number;
    contentHash: string;
    binding: ContextBinding;
    includedEventIds: string[];
    omissions: {
      eventId: string;
      sequence: number;
      reason: "userExcluded" | "sizeBudget";
    }[];
    maxBytes: number;
    actualBytes: number;
    tokenCount: number | null;
    deliveryStatus: "notDelivered";
  };
  providerInput: string;
}

/** Production records are separate from TeamSession's deterministic simulation. */
export interface ProductionPlanProvenance {
  actor:
    | { type: "user" }
    | { type: "supervisor"; supervisorId: string; generation: number };
  coreInstance: string;
  coreGeneration: number;
  redacted: boolean;
}

export interface ProductionAssignment {
  id: string;
  generation: number;
  workerId: string;
  provider: Provider;
  title: string;
  scope: string[];
  deliverables: string[];
  acceptanceChecks: string[];
  dependsOn: string[];
}

export interface ProductionDraft {
  revision: number;
  contentHash: string;
  assignments: ProductionAssignment[];
  proposedBy: ProductionPlanProvenance;
}

export interface ProductionTeamPlan {
  revision: number;
  teamId: string;
  projectId: string;
  conversationId: string;
  supervisorId: string;
  supervisorProvider: Provider;
  supervisorGeneration: number;
  objectiveRevision: number;
  objective: string;
  draftRevision: number;
  status: "empty" | "draft" | "approved" | "stopped";
  draft: ProductionDraft | null;
  approved: {
    revision: number;
    contentHash: string;
    assignments: ProductionAssignment[];
    approvedBy: ProductionPlanProvenance;
  } | null;
  assignmentHistory: Record<string, ProductionAssignment>;
  lastChange: ProductionPlanProvenance;
}

export interface ProductionSelection {
  revision: number;
  projectId: string;
  conversationId: string;
  teamId: string;
  supervisorId: string;
  supervisorProvider: Provider;
  objective: string;
  redacted: boolean;
  /** Stable user-facing order; draft assignments are separately sorted by UUID. */
  slots: { assignmentId: string; workerId: string }[];
  registrationDigest: string;
}

export interface ProductionPlanView {
  projectId: string | null;
  selection: ProductionSelection | null;
  team: ProductionTeamPlan | null;
  executionEligible: false;
  executionDetail: string;
}

export interface ProductionSelectionRequest {
  expectedProjectId: string;
  expectedSelectionRevision: number;
  expectedTeamId: string;
}

export interface CreateProductionTeamRequest {
  commandId: string;
  expectedProjectId: string;
  expectedSelectionRevision: number;
  objective: string;
  supervisorProvider: Provider;
}

export interface UserAuthoredWorker {
  provider: Provider;
  title: string;
  scope: string[];
  deliverables: string[];
  acceptanceChecks: string[];
  /** Zero-based indexes within this draft; the core resolves persisted IDs. */
  dependsOn: number[];
}

export interface SaveProductionDraftRequest {
  commandId: string;
  selection: ProductionSelectionRequest;
  expectedRevision: number;
  expectedDraftRevision: number;
  workers: UserAuthoredWorker[];
}

export interface ApproveProductionPlanRequest {
  commandId: string;
  selection: ProductionSelectionRequest;
  expectedRevision: number;
  draftRevision: number;
  contentHash: string;
}

export interface PrepareAssignmentWorkspaceRequest {
  commandId: string;
  selection: ProductionSelectionRequest;
  approvedPlanRevision: number;
  approvedPlanHash: string;
  assignmentId: string;
  assignmentGeneration: number;
  expectedCaptureSelectionRevision: number;
  expectedRevision: number;
}
export interface WorkspacePreparationView {
  revision: number;
  jobId: string;
  request: PrepareAssignmentWorkspaceRequest;
  projectId: string;
  teamId: string;
  captureId: string;
  snapshotId: string;
  captureDigest: string;
  workspaceId: string;
  volumeId: string;
  volumeSizeMib: number;
  stage: "journaled" | "authenticatingArchive" | "provisioning" | "mounting" | "preparingRepository" | "registeringAllocation" | "prepared";
  status: "pending" | "preparing" | "prepared" | "ownerEnded" | "reconciliationRequired";
  executionEligible: false;
  originatingCore: string;
  originatingGeneration: number;
}
export interface WorkspaceExecutorView {
  revision: number;
  job: WorkspacePreparationView;
  phase: "preparing" | "ready" | "taskQueued" | "running" | "cancellationRequested" | "ended" | "reconciliationRequired";
  live: boolean;
  cancellationRequested: boolean;
  error: string | null;
}
export interface WorkspaceCancelInput {
  jobId: string;
  expectedRevision: number;
  commandId: string;
}
export interface WorkspaceCancelReceipt {
  request: WorkspaceCancelInput;
  state: "requested" | "alreadyEnded" | "reconciliationRequired";
  cancellationRequested: boolean;
}

/** Read-only startup state; ready means the encrypted store is open, not execution eligibility. */
export interface StartupStatus {
  providerConnections?: { phase: "pending" | "inspecting" | "ready" | "unavailable"; original: string | null; detail: string | null };
  /** Native initialization state only; ready does not authorize inference. */
  admission?: { phase: "pending" | "inspecting" | "ready" | "unavailable"; original: string | null; error: string | null };
  phase: "choice" | "maintenance" | "starting" | "ready" | "failed";
  maintenanceId?: string | null;
  maintenanceBusy?: boolean;
  attempt: number;
  error: string | null;
  progress?: {
    attemptId: string;
    stage: "unlocking" | "inspecting" | "backingUp" | "verifyingBackup" | "openingStore" | "migrating" | "recovering";
    canCancel: boolean;
    cancellationRequested: boolean;
    recoveryPackage: string | null;
  } | null;
}

export type RecoveryIssueCode =
  | "invalidRecord"
  | "missingExecution"
  | "missingContext"
  | "missingJournal"
  | "invalidEvidence"
  | "invalidWorkerHistory"
  | "ineligibleHistory";

/** Historical evidence only; no recovered field grants execution authority. */
export interface StartupRecoveryView {
  revision: number;
  coreInstance: string;
  coreGeneration: number;
  phase: "interruptingApprovals" | "recoveringContext" | "recoveringWorkerHistory" | "complete" | "needsAttention";
  inspectedRecords: number;
  interruptedApprovals: number;
  reconciledDeliveries: number;
  reconciledWorkerHistories: number;
  unresolvedRecords: number;
  current: {
    runId: string | null;
    actionId: string | null;
    dispatchId: string | null;
    scannedObservations: number;
    totalObservations: number;
  } | null;
  issues: {
    code: RecoveryIssueCode;
    runId: string | null;
    actionId: string | null;
    dispatchId: string | null;
  }[];
  issuesTruncated: boolean;
  executionAvailable: false;
}

export interface RecoveryStatus {
  phase: "idle" | "running" | "retryRequired" | "finished";
  recovery: StartupRecoveryView | null;
  error: string | null;
}

/** Saved encrypted snapshot metadata; consumers must authenticate the archive before use. */
export interface ProjectBaselineSummary {
  captureId: string;
  snapshotId: string;
  captureDigest: string;
  fileCount: number;
  rawBytes: number;
  sourceHead: string | null;
  selectedPaths: string[];
}

export interface ProjectBaselineView {
  projectId: string | null;
  selectionRevision: number;
  selected: ProjectBaselineSummary | null;
  /** Native job metadata only. Omitted by core-only historical views. */
  captureStatus?: {
    phase: "idle" | "running" | "retryRequired";
    request: CaptureProjectBaselineRequest | null;
  };
}

export interface CaptureProjectBaselineRequest {
  commandId: string;
  expectedProjectId: string;
  expectedSelectionRevision: number;
  selectedPaths: string[];
}

export interface PrepareAssignmentWorkerRequest {
  commandId: string;
  jobId: string;
  expectedJobRevision: number;
}
export interface WorkerRequestView {
  request: PrepareAssignmentWorkerRequest;
  phase: "queued" | "preparing" | "confirmation" | "ended" | "reconciliationRequired";
  dispatchId: string | null;
  error: string | null;
}
export interface WorkerLaunchView {
  jobId: string;
  expectedJobRevision: number;
  preparationAvailable: boolean;
  reason: string | null;
  request: WorkerRequestView | null;
}

/** Bounded read-only history. Its cursor belongs to the current core and filter. */
export interface WorkerHistoryInput {
  projectId: string | null;
  after: string | null;
  limit: number;
}
export interface AssignmentWorkerView {
  jobId: string;
  projectId: string;
  conversationId: string;
  teamId: string;
  assignmentId: string;
  assignmentGeneration: number;
  assignmentTitle: string;
  assignmentScope: string[];
  approvedPlanRevision: number;
  approvedPlanHash: string;
  workspaceId: string;
  profileId: string;
  provider: Provider;
  runId: string;
  actionId: string;
  dispatchId: string;
  runnerInstance: string;
  clientMessageId: string;
  writerGeneration: number;
  contextHash: string;
  executionAvailable: false;
}
export interface WorkerHistoryOutcome {
  admissionState: string | null;
  inputWritten: boolean;
  providerAccepted: boolean;
  terminalRecorded: boolean;
  effects: string;
}
export interface WorkerHistorySource {
  commandId: string;
  eventId: string;
  eventSequence: number;
  revision: number;
  kind: string;
}
export interface WorkerHistoryItem {
  id: string;
  kind: "request" | "review" | "confirmation";
  projectId: string | null;
  runId: string | null;
  actionId: string | null;
  dispatchId: string | null;
  sourceCoreInstance: string | null;
  sourceCoreGeneration: number | null;
  state: "prepared" | "incomplete" | "acknowledged" | "recordedOutcome" | "reconciliationRequired" | "invalidEvidence";
  request: AssignmentWorkerView | null;
  requestCommandId: string | null;
  review: (WorkerTurnView & { live: false; confirmAvailable: false; stopAvailable: false }) | null;
  confirmation: WorkerTurnConfirmationInput | null;
  acknowledgmentId: string | null;
  acknowledgmentRecorded: boolean;
  outcome: WorkerHistoryOutcome | null;
  sources: WorkerHistorySource[];
  issue: string | null;
  executionAvailable: false;
}
export interface WorkerHistoryPage {
  items: WorkerHistoryItem[];
  nextCursor: string | null;
}

/** Exact retained native turn. These DTOs contain user intent, never runtime authority. */
export interface WorkerTurnConfirmationInput {
  dispatchId: string;
  expectedRevision: number;
  reviewDigest: string;
  commandId: string;
  acknowledgeChargeExposure: boolean;
}
export interface WorkerTurnStopInput {
  dispatchId: string;
  expectedRevision: number;
  commandId: string;
}
export interface WorkerTurnConfirmationReceipt {
  request: WorkerTurnConfirmationInput;
  state: "queued" | "applying" | "acknowledged" | "rejected" | "reconciliationRequired";
  message: string | null;
}
export interface WorkerTurnStopReceipt {
  request: WorkerTurnStopInput;
  state: "requested" | "alreadyEnded" | "reconciliationRequired";
  cancellationRequested: boolean;
}
export interface WorkerTurnView {
  teamId: string;
  assignmentGeneration: number;
  approvedPlanRevision: number;
  approvedPlanHash: string;
  contextManifestHash: string;
  contextInputHash: string;
  nativeSessionId: string;
  inputRedacted: boolean;
  dispatchId: string;
  projectId: string;
  runId: string;
  actionId: string;
  assignmentId: string;
  workspaceId: string;
  title: string;
  provider: Provider;
  accountLabel: string | null;
  runtimeVersion: string;
  revision: number;
  reviewDigest: string;
  frameDigest: string;
  inputPreview: string;
  inputBytes: number;
  inputTruncated: boolean;
  chargeExposure: "subscriptionOnly" | "metered" | "unknown";
  chargeDisclosure: string;
  expiresAtMs: number;
  phase: "waitingConfirmation" | "confirming" | "running" | "stopping" | "finished" | "expired" | "reconciliationRequired";
  live: boolean;
  confirmAvailable: boolean;
  stopAvailable: boolean;
  confirmations: WorkerTurnConfirmationReceipt[];
  stops: WorkerTurnStopReceipt[];
  error: string | null;
}

export type ToolDecision = "approveOnce" | "deny" | "stop";
export interface ToolDecisionInput {
  dispatchId: string;
  approvalId: string;
  expectedRevision: number;
  identityDigest: string;
  commandId: string;
  choice: ToolDecision;
}
export interface ToolDecisionReceipt {
  commandId: string;
  request: ToolDecisionInput;
  state: "queued" | "applying" | "applied" | "rejected" | "retryRequired" | "reconciliationRequired";
  message: string | null;
}
export interface ApprovalRequestView {
  approvalId: string;
  identityDigest: string;
  revision: number;
  review: unknown;
  deadlineMs: number;
  validity: "pending" | "invalidated" | "interrupted";
  decision: ToolDecision | null;
  response: "none" | "intent" | "claimed" | "written" | "uncertain";
  nativeResolved: boolean;
  userDecisionAvailable: boolean;
  approveOnceAvailable: boolean;
  detailsOmitted: boolean;
}
export interface ApprovalTurnView {
  dispatchId: string;
  projectId: string;
  runId: string;
  actionId: string;
  revision: number;
  phase: "running" | "stopping" | "finished" | "retryRequired";
  requests: ApprovalRequestView[];
  commands: ToolDecisionReceipt[];
  error: string | null;
  live: boolean;
}
export interface ApprovalHistoryInput {
  projectId: string | null;
  after: string | null;
  limit: number;
}
export interface ApprovalHistoryPage {
  turns: ApprovalTurnView[];
  nextCursor: string | null;
}

/** No execution fallback: a native command failure must remain visible. */
export interface CoordinatorApi extends Partial<CheckpointSearchApi>, FileEvidenceApi, NativeCheckEvidenceApi, NativeProcessEvidenceApi, ChatExportApi, ChatArchiveApi, SourceControlApi, Partial<OfflineBackupApi>, WorkerInputApi, ProjectConversationsApi, SupervisorDispatchApi, IntegrationCandidatesApi, DependencyInputsApi, NativeExperimentApi, ProjectHistoryApi, ProjectHistorySaveApi, SkillsHubApi {
  simulationCommands?: SimulationCommandsApi;
  getProjectCheckCatalog(request: ProjectCheckCatalogRequest): Promise<ProjectCheckCatalogView>;
  changeProjectCheckCatalog(request: ProjectCheckMutationRequest): Promise<ProjectCheckReceipt>;
  getProjectCheckReceipt(request: ProjectCheckReceiptRequest): Promise<ProjectCheckReceipt | null>;
  getProjectCheckHistory(request: ProjectCheckHistoryRequest): Promise<ProjectCheckHistoryPage>;
  inspectExperimentSigning(): Promise<ExperimentSigningPreflight>;
  getExperimentWorkspace(): Promise<ExperimentWorkspaceView>;
  getQualificationExperiments(): Promise<QualificationExperimentView>;
  startManagedRuntimeProbe(request: StartManagedRuntimeProbeRequest): Promise<ManagedRuntimeProbeView>;
  stopManagedRuntimeProbe(request: StopManagedRuntimeProbeRequest): Promise<ManagedRuntimeProbeView>;
  getManagedRuntimeProbe(request: ManagedProbeReadRequest): Promise<ManagedRuntimeProbeView | null>;
  getSupervisorInstructions(request: SupervisorInstructionsRequest): Promise<SupervisorInstructionsPage>;
  getWorkspaceRecovery(request: WorkspaceRecoveryRequest): Promise<WorkspaceRecoveryPage>;
  getWorkspaceRecoveryReceipt(request: CancelUnstartedWorkspaceRequest): Promise<WorkspaceRecoveryReceiptView>;
  cancelUnstartedWorkspace(request: CancelUnstartedWorkspaceRequest): Promise<WorkspaceRecoveryReceiptView>;
  chooseLocalProjectFolder(request: ChooseLocalProjectFolderRequest): Promise<LocalProjectFolderSelection | null>;
  getProjectCatalog(): Promise<ProjectCatalogView>;
  projectSelection?: ProjectSelectionApi;
  openLocalProject(request: OpenProjectRequest): Promise<ProjectOpenReceipt>;
  getProjectOpenReceipt(request: OpenProjectRequest): Promise<ProjectOpenReceipt | null>;
  getProjectEvidence(request: ProjectEvidenceRequest): Promise<ProjectEvidenceView>;
  getProjectDiff(request: ProjectDiffRequest): Promise<ProjectDiffView>;
  getProjectFileDiff(request: ProjectFileDiffRequest): Promise<ProjectFileDiffView>;
  readonly transport: "native" | "browser-preview";
  getStartupStatus(): Promise<StartupStatus>;
  getSnapshot(): Promise<AppSnapshot>;
  retryStartup(): Promise<StartupStatus>;
  cancelStartup(request: { attempt: number; attemptId: string }): Promise<StartupStatus>;
  getRecoveryStatus(): Promise<RecoveryStatus>;
  getWorkspacePreparations(): Promise<WorkspaceExecutorView[]>;
  prepareAssignmentWorkspace(request: PrepareAssignmentWorkspaceRequest): Promise<WorkspaceExecutorView>;
  cancelWorkspacePreparation(request: WorkspaceCancelInput): Promise<WorkspaceCancelReceipt>;
  getWorkerLaunches(): Promise<WorkerLaunchView[]>;
  getWorkerToolScopeContext(request: WorkerToolScopeContextRequest): Promise<WorkerToolScopeContext>;
  setWorkerToolScope(request: SetWorkerToolScope): Promise<WorkerToolScopeReceipt>;
  getWorkerToolScopeReceipt(request: SetWorkerToolScope): Promise<WorkerToolScopeLookup>;
  getWorkerToolScopeHistory(request: WorkerToolScopeHistoryRequest): Promise<WorkerToolScopeHistoryPage>;
  getWorkerToolScopeStatus(request: SetWorkerToolScope): Promise<WorkerToolScopeStatus>;
  getWorkerQualification(request: WorkerQualificationRequest): Promise<WorkerQualificationPage>;
  prepareWorkerTurn(request: PrepareAssignmentWorkerRequest): Promise<WorkerRequestView>;
  getWorkerTurns(): Promise<WorkerTurnView[]>;
  getWorkerHistory(request: WorkerHistoryInput): Promise<WorkerHistoryPage>;
  confirmWorkerTurn(request: WorkerTurnConfirmationInput): Promise<WorkerTurnConfirmationReceipt>;
  stopWorkerTurn(request: WorkerTurnStopInput): Promise<WorkerTurnStopReceipt>;
  getToolApprovals(): Promise<ApprovalTurnView[]>;
  getToolApprovalHistory(request: ApprovalHistoryInput): Promise<ApprovalHistoryPage>;
  decideToolRequest(request: ToolDecisionInput): Promise<ToolDecisionReceipt>;
  /** Resumes the core owner's retained operation; caller supplies no authority or replacement ID. */
  retryRecovery(): Promise<RecoveryStatus>;
  getProjectBaseline(): Promise<ProjectBaselineView>;
  captureProjectBaseline(
    request: CaptureProjectBaselineRequest,
  ): Promise<ProjectBaselineView>;
  getProductionPlan(): Promise<ProductionPlanView>;
  reconcileTeamInbox(request: ReconcileTeamInboxRequest): Promise<TeamInboxIngestionView>;
  getTeamInboxRecipients(teamId: string): Promise<TeamInboxRecipients>;
  getTeamInbox(request: RecipientInboxQuery): Promise<RecipientInboxPage>;
  previewTeamContext(request: TeamContextPreviewRequest): Promise<TeamContextPreview>;
  readTeamEvidence(request: TeamEvidenceReadRequest): Promise<TeamEvidenceRead>;
  getTeamInboxIngestionStatus(): Promise<TeamInboxIngestionStatus>;
  createProductionTeam(
    request: CreateProductionTeamRequest,
  ): Promise<ProductionPlanView>;
  finishProductionTeam(
    request: ProductionSelectionRequest,
  ): Promise<ProductionPlanView>;
  saveProductionDraft(
    request: SaveProductionDraftRequest,
  ): Promise<ProductionPlanView>;
  approveProductionPlan(
    request: ApproveProductionPlanRequest,
  ): Promise<ProductionPlanView>;
  createProject(
    input: CreateProjectInput,
    expectedRevision: number,
  ): Promise<AppSnapshot>;
  proposeDemoPlan(
    input: ProposeDemoPlanInput,
    expectedRevision: number,
  ): Promise<AppSnapshot>;
  confirmPlan(expectedRevision: number): Promise<AppSnapshot>;
  advanceSimulation(expectedRevision: number): Promise<AppSnapshot>;
  stopTeam(expectedRevision: number): Promise<AppSnapshot>;
  restartSupervisor(expectedRevision: number): Promise<AppSnapshot>;
  searchEvidence(query: string): Promise<EvidenceEvent[]>;
  previewContext(request: ContextPreviewRequest): Promise<ContextPackage>;
  providerReadiness(): Promise<ProviderReadiness[]>;
  externalCredentials: ExternalCredentialSetupApi | null;
  githubPublicationCredentials: GithubPublicationCredentialApi | null;
  githubPublicationConsent: GithubPublicationConsentApi | null;
  externalConsent: ExternalConsentApi | null;
  externalBroker: ExternalBrokerApi | null;
  externalHistory: ExternalHistoryApi | null;
  githubPublication: GithubPublicationApi | null;
  githubIssueTasks: GithubIssueTaskApi | null;
  githubPublicationWorkflow: GithubPublicationWorkflowApi | null;
  providerCurrent?: ProviderCurrentApi;
  getConnections(): Promise<ConnectionRegistry>;
  getConnectionHistory?(request: { afterRevision?: number; throughRevision?: number }): Promise<ConnectionHistoryPage>;
  inspectCodexRuntime(request: InspectCodexRuntimeRequest): Promise<RuntimeInspectionRecord>;
  getRuntimeInspection(request: InspectCodexRuntimeRequest): Promise<RuntimeInspectionRecord | null>;
  getRuntimeInspectionHistory(request: RuntimeInspectionHistoryRequest): Promise<RuntimeInspectionHistoryPage>;
  inspectConnection(provider: Provider): Promise<ConnectionObservation>;
  connectProvider(
    input: ConnectProviderInput,
    expectedRevision: number,
  ): Promise<ConnectionRegistry>;
  disconnectProvider(
    provider: Provider,
    expectedRevision: number,
  ): Promise<ConnectionRegistry>;
}
export type { WorkingCopyBinding, DocumentRef } from "./working-copy";

export * from "./github-publication-checks";
