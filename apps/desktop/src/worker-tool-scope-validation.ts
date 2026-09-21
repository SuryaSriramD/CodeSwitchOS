import type {
  SetWorkerToolScope, WorkerToolScopeBinding, WorkerToolScopeContext,
  WorkerToolScopeContextRequest, WorkerToolScopeHistoryPage, WorkerToolScopeHistoryRequest,
  WorkerToolScopeIdentity, WorkerToolScopeLookup, WorkerToolScopeReceipt,
  WorkerToolScopeRules, WorkerToolScopeStatus,
} from "@codeswitchos/shared";

const encoder = new TextEncoder();
function require(value: unknown): asserts value { if (!value) throw new Error("Worker tool scope data is unavailable."); }
function object(value: unknown, keys: string[]): asserts value is Record<string, unknown> {
  require(value && typeof value === "object" && !Array.isArray(value));
  require(Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)));
}
function bounded(value: unknown, limit: number) { require(encoder.encode(JSON.stringify(value)).length <= limit); }
const uuid = (v: unknown) => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && !/^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(v);
const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const number = (v: unknown, min = 1, max = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(v) && Number(v) >= min && Number(v) <= max;
const text = (v: unknown, max: number) => typeof v === "string" && v.length > 0 && !v.includes("\0") && encoder.encode(v).length <= max;
const bool = (v: unknown) => typeof v === "boolean";
const canonical = (value: unknown): string => {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.keys(value).sort().map(k => `${JSON.stringify(k)}:${canonical((value as Record<string, unknown>)[k])}`).join(",")}}`;
  return JSON.stringify(value);
};
export const sameToolScopeValue = (a: unknown, b: unknown) => canonical(a) === canonical(b);

function identity(v: unknown): asserts v is WorkerToolScopeIdentity {
  object(v, ["jobId", "projectId", "conversationId", "teamId", "workspaceId", "captureId", "snapshotId", "captureDigest", "assignmentId", "assignmentGeneration", "approvedPlanRevision", "approvedPlanHash", "provider", "originalJobDigest"]);
  require([v.jobId, v.projectId, v.conversationId, v.teamId, v.workspaceId, v.captureId, v.assignmentId].every(uuid));
  require([v.snapshotId, v.captureDigest, v.approvedPlanHash, v.originalJobDigest].every(hash));
  require(number(v.assignmentGeneration) && number(v.approvedPlanRevision) && ["codex", "claude"].includes(String(v.provider)));
}
function binding(v: unknown): asserts v is WorkerToolScopeBinding {
  object(v, ["identity", "observedJobRevision", "projectRevision", "selectionRevision", "teamRevision", "accountBindingId", "accountGeneration", "admissionPolicyRevision", "digest"]);
  identity(v.identity);
  require([v.observedJobRevision, v.projectRevision, v.selectionRevision, v.teamRevision].every(n => number(n)) && hash(v.digest));
  require(v.accountBindingId === null ? v.accountGeneration === null : uuid(v.accountBindingId) && number(v.accountGeneration));
  require(v.admissionPolicyRevision === null || number(v.admissionPolicyRevision));
}
export function validateToolScopeRules(v: unknown): WorkerToolScopeRules {
  object(v, ["commands", "fileChanges"]);
  require(v.commands !== null || v.fileChanges !== null);
  if (v.commands !== null) {
    object(v.commands, ["maxCommandBytes"]);
    require(number(v.commands.maxCommandBytes, 1, 32768));
  }
  if (v.fileChanges !== null) {
    object(v.fileChanges, ["allowed", "maxFiles", "maxTotalDiffBytes"]);
    const allowed = v.fileChanges.allowed;
    require(Array.isArray(allowed) && allowed.length > 0 && allowed.length <= 3);
    require(sameToolScopeValue(allowed, ["add", "update", "delete"].filter(k => allowed.includes(k))));
    require(number(v.fileChanges.maxFiles, 1, 32) && number(v.fileChanges.maxTotalDiffBytes, 1, 32768));
  }
  return v as unknown as WorkerToolScopeRules;
}
export function validateToolScopeRequest(v: unknown): SetWorkerToolScope {
  bounded(v, 16384);
  object(v, ["commandId", "binding", "expectedRevision", "operation"]);
  require(uuid(v.commandId) && number(v.expectedRevision, 0, Number.MAX_SAFE_INTEGER - 1));
  binding(v.binding);
  require(v.operation && typeof v.operation === "object");
  const op = v.operation as Record<string, unknown>;
  if (op.kind === "set") { object(op, ["kind", "rules"]); require(number(v.expectedRevision, 0, Number.MAX_SAFE_INTEGER - 2)); validateToolScopeRules(op.rules); }
  else { object(op, ["kind"]); require(op.kind === "revoke" && number(v.expectedRevision)); }
  return v as unknown as SetWorkerToolScope;
}
export function validateToolScopeReceipt(value: unknown, request?: SetWorkerToolScope): WorkerToolScopeReceipt {
  bounded(value, 32768);
  object(value, ["record", "source", "digest", "duplicate", "executionAvailable"]);
  require(hash(value.digest) && bool(value.duplicate) && value.executionAvailable === false);
  const r = value.record;
  object(r, ["scopeId", "revision", "request", "coreInstance", "coreGeneration", "state"]);
  const original = validateToolScopeRequest(r.request);
  require(uuid(r.scopeId) && r.scopeId === original.binding.identity.workspaceId && uuid(r.coreInstance) && number(r.coreGeneration));
  require(number(r.revision) && r.revision === original.expectedRevision + 1);
  require(r.state === (original.operation.kind === "set" ? "active" : "revoked"));
  if (request) require(sameToolScopeValue(original, request));
  const source = value.source;
  object(source, ["commandId", "eventId", "eventSequence", "revision"]);
  require(source.commandId === `worker-tool-scope:${r.scopeId}:${original.commandId}` && uuid(source.eventId) && number(source.eventSequence) && source.revision === r.revision);
  return value as unknown as WorkerToolScopeReceipt;
}
export function sameToolScopeReceipt(a: WorkerToolScopeReceipt, b: WorkerToolScopeReceipt) {
  return sameToolScopeValue({ ...a, duplicate: false }, { ...b, duplicate: false });
}
export function validateToolScopeContext(value: unknown, request: WorkerToolScopeContextRequest, previous?: WorkerToolScopeContext | null): WorkerToolScopeContext {
  bounded(value, 65536);
  object(value, ["request", "identity", "binding", "projectName", "conversationTitle", "assignmentTitle", "current", "saveAvailable", "revokeAvailable", "unavailableReason", "qualificationAvailable", "executionAvailable"]);
  object(value.request, ["jobId", "expectedJobRevision"]);
  require(uuid(value.request.jobId) && number(value.request.expectedJobRevision) && sameToolScopeValue(value.request, request));
  identity(value.identity);
  require(value.identity.jobId === request.jobId && text(value.projectName, 256) && text(value.conversationTitle, 256) && text(value.assignmentTitle, 256));
  require(bool(value.saveAvailable) && bool(value.revokeAvailable) && value.qualificationAvailable === false && value.executionAvailable === false);
  require(value.unavailableReason === null || text(value.unavailableReason, 256));
  if (value.binding !== null) {
    binding(value.binding);
    require(sameToolScopeValue(value.binding.identity, value.identity) && value.binding.observedJobRevision === request.expectedJobRevision);
  }
  require(value.saveAvailable === (value.binding !== null));
  if (value.current !== null) {
    const receipt = validateToolScopeReceipt(value.current);
    require(sameToolScopeValue(receipt.record.request.binding.identity, value.identity));
  }
  require(!value.revokeAvailable || value.current !== null && (value.current as WorkerToolScopeReceipt).record.state === "active");
  const next = value as unknown as WorkerToolScopeContext;
  if (previous) {
    require(sameToolScopeValue(previous.identity, next.identity));
    const before = previous.current, after = next.current;
    if (before) require(after && after.record.revision >= before.record.revision);
    if (before && after?.record.revision === before.record.revision) require(sameToolScopeReceipt(before, after));
  }
  return next;
}
export function validateToolScopeHistory(value: unknown, request: WorkerToolScopeHistoryRequest, expected: WorkerToolScopeIdentity): WorkerToolScopeHistoryPage {
  bounded(value, 524288);
  object(value, ["request", "identity", "items", "nextCursor", "historicalDataOnly", "executionAvailable"]);
  object(value.request, ["jobId", "after", "limit"]);
  require(sameToolScopeValue(value.request, request) && uuid(request.jobId) && number(request.limit, 1, 16));
  require(request.after === null || text(request.after, 2048));
  identity(value.identity);
  require(sameToolScopeValue(value.identity, expected) && value.identity.jobId === request.jobId);
  require(value.historicalDataOnly === true && value.executionAvailable === false && Array.isArray(value.items) && value.items.length <= request.limit);
  require(value.nextCursor === null || text(value.nextCursor, 2048) && value.nextCursor !== request.after && value.items.length > 0);
  const revisions = new Set<number>();
  for (const item of value.items) {
    const receipt = validateToolScopeReceipt(item);
    require(sameToolScopeValue(receipt.record.request.binding.identity, expected) && !revisions.has(receipt.record.revision));
    revisions.add(receipt.record.revision);
  }
  return value as unknown as WorkerToolScopeHistoryPage;
}
export function validateToolScopeLookup(value: unknown, request: SetWorkerToolScope): WorkerToolScopeLookup {
  bounded(value, 65536);
  object(value, ["request", "receipt", "conflict", "inFlight"]);
  validateToolScopeRequest(value.request);
  require(sameToolScopeValue(value.request, request) && bool(value.inFlight));
  if (value.receipt !== null) validateToolScopeReceipt(value.receipt, request);
  if (value.conflict !== null) { validateConflict(value.conflict, request); require(value.receipt === null); }
  return value as unknown as WorkerToolScopeLookup;
}
export function validateToolScopeStatus(value: unknown, request: SetWorkerToolScope): WorkerToolScopeStatus {
  bounded(value, 131072);
  object(value, ["request", "operation"]);
  validateToolScopeRequest(value.request);
  require(sameToolScopeValue(value.request, request));
  if (value.operation !== null) {
    const op = value.operation;
    object(op, ["request", "revision", "inFlight", "receipt", "conflict", "verifiedAbsent"]);
    validateToolScopeRequest(op.request);
    require(sameToolScopeValue(op.request, request) && number(op.revision) && bool(op.inFlight) && bool(op.verifiedAbsent));
    if (op.receipt !== null) validateToolScopeReceipt(op.receipt, request);
    if (op.conflict !== null) { validateConflict(op.conflict, request); require(op.receipt === null && !op.verifiedAbsent); }
    require(!op.verifiedAbsent || op.receipt === null && op.conflict === null && !op.inFlight);
  }
  return value as unknown as WorkerToolScopeStatus;
}
function validateConflict(value: unknown, request: SetWorkerToolScope) {
  const original = validateToolScopeReceipt(value).record.request;
  require(original.commandId === request.commandId && original.binding.identity.jobId === request.binding.identity.jobId &&
    original.binding.identity.workspaceId === request.binding.identity.workspaceId && !sameToolScopeValue(original, request));
}
