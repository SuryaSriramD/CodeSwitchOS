/** Durable User policy only. These DTOs never grant native qualification. */
export interface WorkerToolScopeContextRequest { jobId: string; expectedJobRevision: number }
export interface WorkerToolScopeIdentity {
  jobId: string; projectId: string; conversationId: string; teamId: string;
  workspaceId: string; captureId: string; snapshotId: string; captureDigest: string;
  assignmentId: string; assignmentGeneration: number;
  approvedPlanRevision: number; approvedPlanHash: string; provider: "codex" | "claude";
  originalJobDigest: string;
}
export interface WorkerToolScopeBinding {
  identity: WorkerToolScopeIdentity;
  observedJobRevision: number; projectRevision: number; selectionRevision: number; teamRevision: number;
  accountBindingId: string | null; accountGeneration: number | null;
  admissionPolicyRevision: number | null; digest: string;
}
export interface WorkerToolScopeRules {
  commands: { maxCommandBytes: number } | null;
  fileChanges: { allowed: ("add" | "update" | "delete")[]; maxFiles: number; maxTotalDiffBytes: number } | null;
}
export type WorkerToolScopeOperation = { kind: "set"; rules: WorkerToolScopeRules } | { kind: "revoke" };
export interface SetWorkerToolScope {
  commandId: string; binding: WorkerToolScopeBinding; expectedRevision: number; operation: WorkerToolScopeOperation;
}
export interface WorkerToolScopeSource { commandId: string; eventId: string; eventSequence: number; revision: number }
export interface WorkerToolScopeRecord {
  scopeId: string; revision: number; request: SetWorkerToolScope;
  coreInstance: string; coreGeneration: number; state: "active" | "revoked";
}
export interface WorkerToolScopeReceipt {
  record: WorkerToolScopeRecord; source: WorkerToolScopeSource; digest: string;
  duplicate: boolean; executionAvailable: false;
}
export interface WorkerToolScopeContext {
  request: WorkerToolScopeContextRequest; identity: WorkerToolScopeIdentity;
  binding: WorkerToolScopeBinding | null;
  projectName: string; conversationTitle: string; assignmentTitle: string; current: WorkerToolScopeReceipt | null;
  saveAvailable: boolean; revokeAvailable: boolean; unavailableReason: string | null;
  qualificationAvailable: false; executionAvailable: false;
}
export interface WorkerToolScopeHistoryRequest { jobId: string; after: string | null; limit: number }
export interface WorkerToolScopeHistoryPage {
  request: WorkerToolScopeHistoryRequest; identity: WorkerToolScopeIdentity;
  items: WorkerToolScopeReceipt[]; nextCursor: string | null;
  historicalDataOnly: true; executionAvailable: false;
}
/** Native operation state remains separate from an authenticated saved receipt. */
export interface WorkerToolScopeNativeOperation {
  request: SetWorkerToolScope; revision: number; inFlight: boolean;
  receipt: WorkerToolScopeReceipt | null; conflict: WorkerToolScopeReceipt | null; verifiedAbsent: boolean;
}
export interface WorkerToolScopeStatus {
  request: SetWorkerToolScope; operation: WorkerToolScopeNativeOperation | null;
}
export interface WorkerToolScopeLookup {
  request: SetWorkerToolScope; receipt: WorkerToolScopeReceipt | null; conflict: WorkerToolScopeReceipt | null; inFlight: boolean;
}
