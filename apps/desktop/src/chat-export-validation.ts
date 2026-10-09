import type { ChatExportContext, ChatExportCoverage, ChatExportInspectRequest, ChatExportListRequest, ChatExportOperation, ChatExportPage, ChatExportPreviewSeal, ChatExportTotals } from "@codeswitchos/shared";
function requireValue(value: unknown): asserts value { if (!value) throw new Error("The export status is inconsistent or belongs to another project. Inspect the original operation again."); }
function object(value: unknown): asserts value is Record<string, unknown> { requireValue(value && typeof value === "object" && !Array.isArray(value)); }
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0;
const text = (value: unknown, max = 16384): value is string => typeof value === "string" && new TextEncoder().encode(value).byteLength <= max;
const hash = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const uuid = (value: unknown): value is string => typeof value === "string" && /^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value);
const basename = (value: unknown): value is string => text(value, 1024) && !!value && value !== "." && value !== ".." && !/[\/\\\x00-\x1f\x7f]/.test(value);
const totalKeys = ["events", "normalizedBytes", "capturedRawReferences", "referencedRawBytes", "omittedRaw", "unavailableRaw", "recoveredHistoricalEvents"] as const;
function strings(value: unknown) { requireValue(Array.isArray(value) && value.length <= 128 && value.every(item => text(item))); }
function coverage(value: ChatExportCoverage[]) { requireValue(Array.isArray(value) && value.length <= 64); for (const item of value) { object(item); requireValue(text(item.domain, 256) && text(item.status, 128) && text(item.reason)); } }
function totals(value: ChatExportTotals) { object(value); for (const key of totalKeys) requireValue(integer(value[key])); requireValue(value.recoveredHistoricalEvents <= value.events); }
function preview(value: ChatExportPreviewSeal, operation: ChatExportOperation) {
  object(value); totals(value.totals); coverage(value.domainCoverage); strings(value.omissions);
  requireValue(["codeswitchos.ordinary-history.v1", "codeswitchos.project-evidence.v2", "codeswitchos.project-evidence.v3"].includes(value.format) && value.projectId === operation.projectId && value.lifecycleGeneration === operation.lifecycleGeneration && value.throughSequence === operation.watermark && hash(value.evidenceDigest) && hash(value.previewDigest));
  requireValue(operation.progress.afterSequence === operation.watermark && value.evidenceDigest === operation.progress.evidenceDigest && totalKeys.every(key => value.totals[key] === operation.progress.totals[key]));
  requireValue(value.domainCoverage.length === operation.domainCoverage.length && value.domainCoverage.every((item, index) => item.domain === operation.domainCoverage[index].domain && item.status === operation.domainCoverage[index].status && item.reason === operation.domainCoverage[index].reason));
  requireValue(value.omissions.length === operation.omissions.length && value.omissions.every((item, index) => item === operation.omissions[index]));
  requireValue(operation.fileName === null && operation.progress.writtenBytes === 0 && operation.progress.partCount === 0 && operation.progress.retainedBlobFiles === 0);
}
export function validateChatExportContext(value: ChatExportContext, projectId: string) { object(value); coverage(value.domainCoverage); strings(value.omissions); requireValue(value.projectId === projectId && integer(value.lifecycleGeneration) && typeof value.available === "boolean" && value.executionAvailable === false); return value; }
export function validateChatExportOperation(value: ChatExportOperation, request: ChatExportInspectRequest) {
  object(value); object(value.progress); totals(value.progress.totals); coverage(value.domainCoverage); strings(value.omissions);
  requireValue(uuid(value.operationId) && value.operationId === request.operationId && value.projectId === request.projectId && integer(value.lifecycleGeneration) && integer(value.controlRevision) && value.controlRevision > 0 && integer(value.watermark) && value.executionAvailable === false);
  requireValue((value.operationKind === "preview" || value.operationKind === "save") && (value.fileName === null || basename(value.fileName)));
  for (const item of [value.progress.revision, value.progress.afterSequence, value.progress.writtenBytes, value.progress.partCount, value.progress.retainedBlobFiles]) requireValue(integer(item));
  requireValue(value.progress.revision > 0 && value.progress.afterSequence <= value.watermark && hash(value.progress.evidenceDigest));
  switch (value.phase) {
    case "preparing": case "cancelRequested": break;
    case "choosingDestination": case "writing": requireValue(value.operationKind === "save"); break;
    case "ready": requireValue(value.operationKind === "preview"); preview(value.seal, value); break;
    case "saved":
      object(value.seal); requireValue(value.operationKind === "save" && hash(value.seal.previewDigest) && hash(value.seal.manifestSha256) && basename(value.seal.fileName));
      for (const item of [value.seal.manifestBytes, value.seal.partCount, value.seal.retainedBlobFiles, value.seal.writtenBytes]) requireValue(integer(item));
      requireValue(value.progress.afterSequence === value.watermark && value.seal.fileName === value.fileName && value.seal.manifestBytes > 0 && value.seal.manifestBytes <= 65536 && value.seal.writtenBytes >= value.seal.manifestBytes);
      requireValue(value.seal.partCount === value.progress.partCount && value.seal.retainedBlobFiles === value.progress.retainedBlobFiles && value.seal.writtenBytes === value.progress.writtenBytes && value.seal.retainedBlobFiles <= value.progress.totals.capturedRawReferences); break;
    case "cancelled": requireValue(typeof value.partial === "boolean"); break;
    case "failed": case "interrupted": requireValue(text(value.reason) && typeof value.partial === "boolean"); break;
    default: throw new Error("Unsupported export status.");
  }
  if (value.phase !== "ready" && value.phase !== "saved") requireValue(!("seal" in value));
  return value;
}
export function validateChatExportPage(value: ChatExportPage, request: ChatExportListRequest) {
  object(value); requireValue(value.projectId === request.projectId && integer(value.lifecycleGeneration) && value.executionAvailable === false && Array.isArray(value.operations) && value.operations.length <= request.limit && typeof value.hasMore === "boolean");
  requireValue(value.throughOperationId === null || uuid(value.throughOperationId)); requireValue(request.throughOperationId === null || value.throughOperationId === request.throughOperationId);
  let previous = request.afterOperationId;
  for (const operation of value.operations) { validateChatExportOperation(operation, { projectId: request.projectId, operationId: operation.operationId }); requireValue((!previous || operation.operationId > previous) && value.throughOperationId && operation.operationId <= value.throughOperationId); previous = operation.operationId; }
  requireValue(value.nextOperationId === previous && (!value.hasMore || value.operations.length > 0)); return value;
}
export function exportOperationSettled(value: ChatExportOperation) { return ["ready", "saved", "cancelled", "failed", "interrupted"].includes(value.phase); }
function canonical(value: unknown): string {
  if (Array.isArray(value)) return `[${value.map(canonical).join(",")}]`;
  if (value && typeof value === "object") return `{${Object.entries(value).sort(([left], [right]) => left.localeCompare(right)).map(([key, item]) => `${JSON.stringify(key)}:${canonical(item)}`).join(",")}}`;
  return JSON.stringify(value) ?? "undefined";
}
export function acceptExportUpdate(previous: ChatExportOperation | null, next: ChatExportOperation) {
  if (!previous || previous.operationId !== next.operationId) return true;
  requireValue(previous.projectId === next.projectId && previous.lifecycleGeneration === next.lifecycleGeneration && previous.operationKind === next.operationKind && previous.watermark === next.watermark);
  if (next.controlRevision < previous.controlRevision || next.progress.revision < previous.progress.revision) return false;
  requireValue(canonical(previous.domainCoverage) === canonical(next.domainCoverage) && canonical(previous.omissions) === canonical(next.omissions));
  if (previous.progress.revision === next.progress.revision) requireValue(canonical(previous.progress) === canonical(next.progress));
  if (exportOperationSettled(previous) && previous.phase !== next.phase) return false;
  if (previous.controlRevision === next.controlRevision) {
    if (previous.phase !== next.phase) return !exportOperationSettled(previous) && next.phase === "interrupted";
    const { progress: _previousProgress, ...previousControl } = previous;
    const { progress: _nextProgress, ...nextControl } = next;
    if (previousControl.phase === "interrupted" && nextControl.phase === "interrupted") {
      // Original-worker/core availability is a native read observation. Its
      // explanation may change without modifying the durable operation.
      const { reason: _previousReason, ...previousRetained } = previousControl;
      const { reason: _nextReason, ...nextRetained } = nextControl;
      requireValue(canonical(previousRetained) === canonical(nextRetained));
    } else requireValue(canonical(previousControl) === canonical(nextControl));
  }
  return true;
}
