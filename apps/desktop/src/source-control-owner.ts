import type { CoordinatorApi, ScmAction, ScmDiff, ScmDiffRequest, ScmOperation, ScmOperationRequest, ScmScope, ScmStatus, SourceControlApi } from "@codeswitchos/shared";

export type ScmApi = Pick<CoordinatorApi, "transport"> & Partial<SourceControlApi>;
type RetainedOperation = { request: ScmOperationRequest; value: ScmOperation | null; starting: boolean; checking: boolean; error: string | null };
const owners = new WeakMap<ScmApi, Map<string, SourceControlOwner>>();
const bytes = (text: string) => new TextEncoder().encode(text).byteLength;
const text = (value: unknown, limit = 4096): value is string => typeof value === "string" && bytes(value) <= limit;
const path = (value: unknown): value is string => text(value) && value.length > 0 && !value.startsWith("/") && !value.includes("\0") && !value.split("/").some(part => part === ".." || part === ".git");
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;
export const terminalOperation = (value: ScmOperation | null) => value?.phase === "succeeded" || value?.phase === "failed";
const unavailable = "Source control is unavailable in this adapter. Open an updated desktop app.";
function errorMessage(cause: unknown) { return cause instanceof Error ? cause.message.slice(0, 800) : typeof cause === "string" ? cause.slice(0, 800) : "The Git request could not be completed."; }

function validateStatus(value: ScmStatus, request: ScmScope) {
  if (!value || value.projectId !== request.expectedProjectId || value.projectRevision !== request.expectedProjectRevision ||
    !text(value.repositoryId) || !value.repositoryId || !text(value.stateToken) || !value.stateToken || !text(value.rootPath) ||
    !Array.isArray(value.workingCopies) || value.workingCopies.length > 256 || !Array.isArray(value.entries) || value.entries.length > 20000 ||
    !Array.isArray(value.branches) || value.branches.length > 20000 || !Array.isArray(value.remotes) || value.remotes.length > 256 ||
    !integer(value.ahead) || !integer(value.behind) || !text(value.observedAt) || typeof value.writable !== "boolean" ||
    !(value.branch === null || text(value.branch)) || !(value.head === null || text(value.head)) || !(value.upstream === null || text(value.upstream)) ||
    !(value.writeBlockedReason === null || text(value.writeBlockedReason, 16384)) ||
    value.workingCopies.some(copy => !text(copy.id) || !copy.id || !(copy.workingCopyId === undefined || text(copy.workingCopyId, 256)) || !text(copy.name) || !text(copy.path) || !["original", "worktree", "agent"].includes(copy.kind) || typeof copy.writable !== "boolean" || !(copy.blockedReason === null || text(copy.blockedReason, 16384))) ||
    new Set(value.workingCopies.map(copy => copy.id)).size !== value.workingCopies.length ||
    value.entries.some(entry => !path(entry.path) || !(entry.oldPath === null || path(entry.oldPath)) || !text(entry.indexStatus, 4) || !text(entry.worktreeStatus, 4) || typeof entry.conflicted !== "boolean") ||
    new Set(value.entries.map(entry => entry.path)).size !== value.entries.length ||
    value.branches.some(branch => !text(branch.name) || typeof branch.current !== "boolean") || value.remotes.some(remote => !text(remote) || !remote)) throw new Error("The Git status does not match this project or exceeds the supported display bounds.");
  const copy = value.workingCopies.find(item => item.id === value.repositoryId);
  if (!copy || (request.repositoryId === "original" ? copy.kind !== "original" : value.repositoryId !== request.repositoryId) || (value.writable && !copy.writable)) throw new Error("The Git status belongs to a different working copy.");
  if (value.pendingOperation) {
    const original = value.pendingOperation.request;
    if (!original || original.expectedProjectId !== value.projectId || original.repositoryId !== value.repositoryId || !integer(original.expectedProjectRevision) || original.expectedProjectRevision > value.projectRevision ||
      !text(original.requestId) || !original.requestId || !text(original.stateToken) || !original.stateToken || !validAction(original.action)) throw new Error("The saved Git operation does not belong to this working copy.");
    validateOperation(value.pendingOperation.operation, original);
    if (value.pendingOperation.operation.reconciliation && value.pendingOperation.operation.reconciliation.observedProjectRevision > value.projectRevision) throw new Error("Saved Git findings refer to a different project revision.");
  }
}

function validAction(action: ScmAction) {
  if (!action || typeof action !== "object") return false;
  switch (action.kind) {
    case "stage": case "unstage": return Array.isArray(action.paths) && action.paths.length > 0 && action.paths.length <= 20000 && action.paths.every(path);
    case "commit": return text(action.message, 2097152) && !!action.message.trim();
    case "createBranch": case "switchBranch": return text(action.name) && !!action.name;
    case "createWorktree": return text(action.name) && !!action.name && text(action.base, 64) && /^[a-f0-9]{40,64}$/i.test(action.base) && text(action.path) && action.path.startsWith("/");
    case "removeWorktree": return text(action.path) && action.path.startsWith("/");
    case "fetch": return text(action.remote) && !!action.remote;
    case "pull": return true;
    case "push": return text(action.remote) && !!action.remote && text(action.branch) && !!action.branch && typeof action.setUpstream === "boolean";
    default: return false;
  }
}
function sameRequest(left: ScmOperationRequest, right: ScmOperationRequest) {
  if (left.requestId !== right.requestId || left.expectedProjectId !== right.expectedProjectId || left.expectedProjectRevision !== right.expectedProjectRevision || left.repositoryId !== right.repositoryId || left.stateToken !== right.stateToken) return false;
  // Sorted object keys retain path array order and compare the exact original payload.
  const canonical = (value: unknown): string => value && typeof value === "object" ? Array.isArray(value) ? `[${value.map(canonical).join(",")}]`
    : `{${Object.entries(value).sort(([a], [b]) => a.localeCompare(b)).map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`).join(",")}}` : JSON.stringify(value);
  return canonical(left.action) === canonical(right.action);
}

function validateDiff(value: ScmDiff, request: ScmDiffRequest) {
  if (!value || value.projectId !== request.expectedProjectId || value.projectRevision !== request.expectedProjectRevision || value.repositoryId !== request.repositoryId ||
    value.stateToken !== request.stateToken || value.path !== request.path || value.layer !== request.layer || !text(value.patch, 2097152) ||
    !(value.before === null || text(value.before, 2097152)) || !(value.after === null || text(value.after, 2097152)) || typeof value.binary !== "boolean" || typeof value.truncated !== "boolean") throw new Error("The diff no longer matches this working-copy inspection. Refresh and select the file again.");
}
function validateOperation(value: ScmOperation, request: ScmOperationRequest) {
  if (!value || value.requestId !== request.requestId || value.projectId !== request.expectedProjectId || value.repositoryId !== request.repositoryId || value.kind !== request.action.kind ||
    !["running", "succeeded", "failed", "unknown"].includes(value.phase) || !text(value.message, 65536) || !text(value.output, 2097152) || !text(value.startedAt) ||
    !(value.finishedAt === null || text(value.finishedAt))) throw new Error("The operation receipt does not match the original Git request.");
  const evidence = value.reconciliation;
  if (evidence != null && (value.phase !== "unknown" || evidence.settlementVerified !== false || !text(evidence.observedAt) ||
    !Number.isSafeInteger(evidence.observedProjectRevision) || evidence.observedProjectRevision < request.expectedProjectRevision ||
    !/^[a-f0-9]{64}$/.test(evidence.evidenceDigest) || !Array.isArray(evidence.findings) || evidence.findings.length < 1 || evidence.findings.length > 16 ||
    evidence.findings.some(item => !item || !text(item.area, 64) || !["matches", "differs", "observed", "unavailable"].includes(item.result) || !text(item.summary, 2048)))) {
    throw new Error("The Git reconciliation findings are invalid; ownership remains unknown.");
  }
}

export function sourceControlOwner(api: ScmApi, projectId: string) {
  let projects = owners.get(api);
  if (!projects) { projects = new Map(); owners.set(api, projects); }
  let owner = projects.get(projectId);
  if (!owner) { owner = new SourceControlOwner(api, projectId); projects.set(projectId, owner); }
  return owner;
}

/** UI state and operation identities outlive the panel; no mutation is replayed. */
export class SourceControlOwner {
  revision = -1;
  repositoryId = "original";
  status: ScmStatus | null = null;
  diff: ScmDiff | null = null;
  reading = false;
  diffReading: string | null = null;
  stale = true;
  error: string | null = null;
  diffError: string | null = null;
  operation: RetainedOperation | null = null;
  private drafts = new Map<string, string>();
  private remotes = new Map<string, string>();
  private version = 0;
  private epoch = 0;
  private readSequence = 0;
  private diffSequence = 0;
  private listeners = new Set<() => void>();
  constructor(readonly api: ScmApi, readonly projectId: string) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.version;
  private changed() { this.version++; for (const listener of this.listeners) listener(); }
  get available() { return this.api.transport === "native" && [this.api.getSourceControlStatus, this.api.getSourceControlDiff, this.api.startSourceControlOperation, this.api.getSourceControlOperation].every(fn => typeof fn === "function"); }
  get pending() { return !!this.operation && !terminalOperation(this.operation.value); }
  get canWrite() { return this.available && !!this.status && this.status.projectRevision === this.revision && !this.stale && !this.reading && this.status.writable && !this.pending; }
  get commitDraft() { return this.drafts.get(this.repositoryId) ?? ""; }
  get remote() {
    const selected = this.remotes.get(this.repositoryId), status = this.status;
    if (!status) return "";
    return selected && status.remotes.includes(selected) ? selected : status.remotes.find(remote => status.upstream?.startsWith(`${remote}/`)) ?? (status.remotes.includes("origin") ? "origin" : status.remotes[0] ?? "");
  }
  setCommitDraft(value: string) { this.drafts.set(this.repositoryId, value); this.changed(); }
  setRemote(value: string) { if (this.status?.remotes.includes(value)) { this.remotes.set(this.repositoryId, value); this.changed(); } }
  bind(revision: number) {
    if (revision === this.revision) return;
    this.revision = revision; this.invalidate();
  }
  private invalidate() {
    this.epoch++; this.readSequence++; this.diffSequence++;
    this.status = null; this.diff = null; this.reading = false; this.diffReading = null; this.stale = true; this.error = null; this.diffError = null;
    this.changed();
  }
  selectRepository(id: string) {
    if (id === this.repositoryId || !this.status?.workingCopies.some(copy => copy.id === id)) return;
    this.repositoryId = id; this.invalidate(); void this.refresh();
  }
  private scope(): ScmScope { return { expectedProjectId: this.projectId, expectedProjectRevision: this.revision, repositoryId: this.repositoryId }; }
  async refresh() {
    if (!this.available || this.revision < 0 || this.reading) return;
    const request = this.scope(), epoch = this.epoch, sequence = ++this.readSequence;
    this.reading = true; this.changed();
    try {
      const value = await this.api.getSourceControlStatus!(request);
      if (epoch !== this.epoch || sequence !== this.readSequence) return;
      validateStatus(value, request);
      const oldId = this.repositoryId;
      this.repositoryId = value.repositoryId;
      if (oldId === "original" && oldId !== value.repositoryId && this.drafts.has(oldId)) { this.drafts.set(value.repositoryId, this.drafts.get(oldId)!); this.drafts.delete(oldId); }
      const changed = this.status && (this.status.stateToken !== value.stateToken || this.status.repositoryId !== value.repositoryId);
      this.status = value; this.stale = false; this.error = null;
      if (changed) { this.diff = null; this.diffSequence++; this.diffReading = null; }
      this.restoreOperation(value.pendingOperation);
    } catch (cause) {
      if (epoch === this.epoch && sequence === this.readSequence) { this.error = errorMessage(cause); this.stale = true; this.diff = null; this.diffSequence++; this.diffReading = null; }
    } finally {
      if (epoch === this.epoch && sequence === this.readSequence) { this.reading = false; this.changed(); }
    }
  }
  private restoreOperation(saved: ScmStatus["pendingOperation"]) {
    if (!saved) return;
    if (this.operation?.request.requestId === saved.request.requestId) {
      if (!sameRequest(this.operation.request, saved.request)) throw new Error("The saved Git request changed identity. Its original operation remains retained.");
      if (!terminalOperation(this.operation.value)) { this.operation.value = saved.operation; this.operation.error = null; }
      return;
    }
    if (this.pending) throw new Error("Another Git operation is recorded for this working copy. Check the retained operation before continuing.");
    this.operation = { request: structuredClone(saved.request), value: saved.operation, starting: false, checking: false, error: null };
  }
  async openDiff(filePath: string, layer: ScmDiffRequest["layer"], expectedStatus?: ScmStatus) {
    const status = this.status;
    if (expectedStatus && status !== expectedStatus) return;
    if (!this.available || !status || this.stale || this.reading || !status.entries.some(entry => entry.path === filePath)) return;
    const request: ScmDiffRequest = { ...this.scope(), stateToken: status.stateToken, path: filePath, layer };
    const epoch = this.epoch, sequence = ++this.diffSequence;
    this.diff = null; this.diffReading = `${layer}:${filePath}`; this.diffError = null; this.changed();
    try {
      const value = await this.api.getSourceControlDiff!(request);
      if (epoch !== this.epoch || sequence !== this.diffSequence || this.status?.stateToken !== request.stateToken) return;
      validateDiff(value, request); this.diff = value;
    } catch (cause) {
      if (epoch === this.epoch && sequence === this.diffSequence) this.diffError = errorMessage(cause);
    } finally {
      if (epoch === this.epoch && sequence === this.diffSequence) { this.diffReading = null; this.changed(); }
    }
  }
  private acceptOperation(record: RetainedOperation, value: ScmOperation) {
    validateOperation(value, record.request);
    if (value.reconciliation && value.reconciliation.observedProjectRevision > this.revision) throw new Error("Git findings refer to a different project revision.");
    // A late original response must not regress an authenticated terminal receipt.
    if (terminalOperation(record.value)) return;
    record.value = value; record.error = null;
    if (terminalOperation(value)) {
      const request = record.request;
      if (value.phase === "succeeded" && request.action.kind === "commit" && this.drafts.get(request.repositoryId) === request.action.message) this.drafts.set(request.repositoryId, "");
      this.stale = true; this.diff = null; this.diffSequence++; this.diffReading = null;
      // A read started before completion cannot certify the resulting index.
      this.readSequence++; this.reading = false;
      void this.refresh();
    }
  }
  async run(action: ScmAction, expectedStatus?: ScmStatus) {
    if (expectedStatus && this.status !== expectedStatus) return;
    if (!this.canWrite || !this.status) return;
    const request: ScmOperationRequest = { ...this.scope(), stateToken: this.status.stateToken, requestId: crypto.randomUUID(), action: structuredClone(action) };
    const record: RetainedOperation = { request, value: null, starting: true, checking: false, error: null };
    this.operation = record; this.changed();
    try {
      const value = await this.api.startSourceControlOperation!(request);
      if (this.operation !== record) return;
      this.acceptOperation(record, value);
    } catch {
      if (this.operation === record && !terminalOperation(record.value)) record.error = "The Git operation reply is unknown. Check its saved status; the operation will not be submitted again.";
    } finally {
      record.starting = false;
      if (this.operation === record) this.changed();
    }
  }
  async checkOperation() {
    const record = this.operation;
    if (!this.available || !record || record.checking || terminalOperation(record.value)) return;
    record.checking = true; this.changed();
    const { expectedProjectId, repositoryId, requestId } = record.request;
    try {
      // Selection revisions may advance while the durable request keeps its
      // original identity. This is a current-scope read, never a new submit.
      const value = await this.api.getSourceControlOperation!({ expectedProjectId, expectedProjectRevision: this.revision, repositoryId, requestId });
      if (this.operation !== record) return;
      if (value) this.acceptOperation(record, value);
      else record.error = "No receipt is available for the original request yet. Its outcome remains unknown; it has not been repeated.";
    } catch {
      if (this.operation === record && !terminalOperation(record.value)) record.error = "The original Git operation status could not be verified. Check status again; do not repeat the action.";
    } finally {
      record.checking = false;
      if (this.operation === record) this.changed();
    }
  }
}

export { unavailable as sourceControlUnavailable };
