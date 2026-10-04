/** Native Git controls. Repository identifiers are issued by the native owner. */
export interface ScmScope {
  expectedProjectId: string;
  expectedProjectRevision: number;
  repositoryId: string;
}
export interface ScmWorkingCopy {
  id: string;
  /** Stable native run binding; Git requests continue using id. */
  workingCopyId?: string;
  name: string;
  path: string;
  kind: "original" | "worktree" | "agent";
  writable: boolean;
  blockedReason: string | null;
}
export interface ScmFileEntry {
  path: string;
  oldPath: string | null;
  indexStatus: string;
  worktreeStatus: string;
  conflicted: boolean;
}
export interface ScmBranch { name: string; current: boolean; }
export interface ScmStatus {
  projectId: string;
  projectRevision: number;
  repositoryId: string;
  rootPath: string;
  branch: string | null;
  head: string | null;
  stateToken: string;
  entries: ScmFileEntry[];
  branches: ScmBranch[];
  remotes: string[];
  upstream: string | null;
  ahead: number;
  behind: number;
  workingCopies: ScmWorkingCopy[];
  writable: boolean;
  writeBlockedReason: string | null;
  observedAt: string;
  /** Retained native operation, restored after reopening; never resubmit its request. */
  pendingOperation?: { request: ScmOperationRequest; operation: ScmOperation } | null;
}
export interface ScmDiffRequest extends ScmScope {
  stateToken: string;
  path: string;
  layer: "staged" | "working";
}
export interface ScmDiff {
  projectId: string;
  projectRevision: number;
  repositoryId: string;
  stateToken: string;
  path: string;
  layer: "staged" | "working";
  patch: string;
  before: string | null;
  after: string | null;
  binary: boolean;
  truncated: boolean;
}
export type ScmAction =
  | { kind: "stage" | "unstage"; paths: string[] }
  | { kind: "commit"; message: string }
  | { kind: "createBranch" | "switchBranch"; name: string }
  | { kind: "createWorktree"; name: string; base: string; path: string }
  | { kind: "removeWorktree"; path: string }
  | { kind: "fetch"; remote: string }
  | { kind: "pull" }
  | { kind: "push"; remote: string; branch: string; setUpstream: boolean };
export interface ScmOperationRequest extends ScmScope {
  requestId: string;
  stateToken: string;
  action: ScmAction;
}
export interface ScmOperationLookup extends ScmScope { requestId: string; }
export interface ScmReconciliation {
  observedAt: string;
  observedProjectRevision: number;
  evidenceDigest: string;
  settlementVerified: false;
  findings: { area: string; result: "matches" | "differs" | "observed" | "unavailable"; summary: string }[];
}
export interface ScmOperation {
  requestId: string;
  projectId: string;
  repositoryId: string;
  kind: ScmAction["kind"];
  phase: "running" | "succeeded" | "failed" | "unknown";
  message: string;
  output: string;
  startedAt: string;
  finishedAt: string | null;
  reconciliation?: ScmReconciliation | null;
}
export interface SourceControlApi {
  getSourceControlStatus(request: ScmScope): Promise<ScmStatus>;
  getSourceControlDiff(request: ScmDiffRequest): Promise<ScmDiff>;
  startSourceControlOperation(request: ScmOperationRequest): Promise<ScmOperation>;
  getSourceControlOperation(request: ScmOperationLookup): Promise<ScmOperation | null>;
}
