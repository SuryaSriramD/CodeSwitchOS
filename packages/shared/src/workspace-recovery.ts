export interface WorkspaceRecoveryScope {
  projectId: string; projectRevision: number; selectionRevision: number;
  teamId: string; teamRevision: number; supervisorGeneration: number;
  approvedPlanRevision: number; approvedPlanHash: string;
  coreInstance: string; coreGeneration: number;
}
export interface WorkspaceRecoveryCursor {
  coreInstance: string; coreGeneration: number; scopeDigest: string;
  indexRevision: number; position: number;
}
export interface WorkspaceRecoveryRequest {
  expectedProjectId: string; expectedProjectRevision: number;
  cursor: WorkspaceRecoveryCursor | null;
}
export type WorkspaceRecoveryState = "originalUnstartedIntent" | "ownerActive" | "alreadySettled" | "requiresQuiescence" | "observationRecoveryRequired" | "legacyQuarantined";
export interface WorkspaceRecoveryCancellation {
  commandId: string; operationId: string; originalRevision: number; settledRevision: number;
  lifecycleRevision: number; coreInstance: string; coreGeneration: number;
  originDigest: string; executionAvailable: false;
}
export interface WorkspaceRecoveryItem {
  jobId: string; jobRevision: number; assignmentId: string; assignmentGeneration: number;
  assignmentTitle: string; operationId: string;
  kind: "provision" | "mount" | "prepare" | "recoverStorage" | "recoverMount" | "recoverWorkspace";
  operationRevision: number; lifecycleRevision: number;
  originatingCore: string; originatingGeneration: number;
  state: WorkspaceRecoveryState; cancelAvailable: boolean;
  cancellation: WorkspaceRecoveryCancellation | null; executionAvailable: false;
}
export interface WorkspaceRecoveryPage {
  scope: WorkspaceRecoveryScope | null;
  unavailableReason: "noSelectedTeam" | "noApprovedPlan" | null;
  indexRevision: number; scannedJobs: number; totalJobs: number; omittedJobs: number;
  missingOperations: number; items: WorkspaceRecoveryItem[];
  nextCursor: WorkspaceRecoveryCursor | null; executionAvailable: false;
}
export interface CancelUnstartedWorkspaceRequest {
  scope: WorkspaceRecoveryScope; jobId: string; jobRevision: number;
  assignmentId: string; assignmentGeneration: number; operationId: string;
  operationRevision: number; lifecycleRevision: number;
}
export interface WorkspaceRecoveryReceiptView {
  request: CancelUnstartedWorkspaceRequest;
  cancellation: WorkspaceRecoveryCancellation | null;
  executionAvailable: false;
}
