import type { ChatExportCheckpointSelector, ChatExportMemoryInput, ChatExportContext, ChatExportCoverage, ChatExportInspectRequest, ChatExportListRequest, ChatExportOperation, ChatExportPage, ChatExportPreviewSeal, ChatExportTotals } from "@codeswitchos/shared";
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
const u64 = (v: unknown): v is string => typeof v === "string" && /^(0|[1-9][0-9]{0,19})$/.test(v) && BigInt(v) <= 18446744073709551615n;
function checkpointSource(value: unknown): asserts value is NonNullable<ChatExportCheckpointSelector["expectedSources"]>["header"] {
  object(value); requireValue(uuid(value.epoch) && value.epoch !== "00000000-0000-0000-0000-000000000000"
    && u64(value.revision) && value.revision !== "0" && u64(value.lifecycleRevision) && hash(value.canonicalBodySha256) && u64(value.canonicalBodyBytes));
}
function checkpointSelector(value: ChatExportCheckpointSelector) {
  object(value); requireValue(uuid(value.conversationId) && uuid(value.checkpointCommandId) && hash(value.expectedDigest));
  if (value.expectedSources !== undefined) {
    object(value.expectedSources); checkpointSource(value.expectedSources.header);
    if (value.expectedSources.handoff !== null) {
      checkpointSource(value.expectedSources.handoff);
      requireValue(value.expectedSources.header.epoch === value.expectedSources.handoff.epoch
        && value.expectedSources.header.lifecycleRevision === value.expectedSources.handoff.lifecycleRevision);
    }
  }
}
function checkpoints(value: NonNullable<ChatExportOperation["checkpoints"]>) {
  object(value); requireValue(uuid(value.previewOperationId) && value.codec === "codeswitchos.continuation-checkpoint.evidence.v1"
    && integer(value.count) && value.count >= 1 && value.count <= 16 && value.maxSelected === 16 && value.maxNormalizedBytes === 1048576
    && integer(value.normalizedBytes) && value.normalizedBytes > 0 && value.normalizedBytes <= 1048576 && hash(value.digest)
    && Array.isArray(value.selectors) && value.selectors.length === value.count);
  const seen = new Set<string>();
  for (const item of value.selectors) { checkpointSelector(item); requireValue(!seen.has(item.conversationId)); seen.add(item.conversationId); }
}
function memory(value: NonNullable<ChatExportOperation["memory"]>, project: string) {
 object(value); requireValue(uuid(value.previewOperationId) && value.codec === "codeswitchos.learning-memory.evidence.v1" && value.maxSelected === 17 && value.maxNormalizedBytes === 1048576 && integer(value.count) && value.count > 0 && value.count <= 17 && integer(value.normalizedBytes) && value.normalizedBytes > 0 && value.normalizedBytes <= 1048576 && hash(value.digest) && (value.activeSelectionRevision === null || integer(value.activeSelectionRevision) && value.activeSelectionRevision > 0) && Array.isArray(value.controls) && value.controls.length <= 16 && value.count === value.controls.length + Number(value.activeSelectionRevision !== null));
 const seen = new Set<string>();
 for (const s of value.controls) { object(s); object(s.candidate); const key=`${s.proposal}:${s.revision}`;
 requireValue(uuid(s.proposal) && uuid(s.original) && s.original[14] === "4" && integer(s.revision) && s.revision > 0 && s.candidate.projectId === project && s.candidate.proposalId === s.proposal && integer(s.candidate.version) && s.candidate.version > 0 && hash(s.candidate.candidateDigest) && !seen.has(key)); seen.add(key); }
}
function preview(value: ChatExportPreviewSeal, operation: ChatExportOperation) {
  object(value); totals(value.totals); coverage(value.domainCoverage); strings(value.omissions);
  requireValue(["codeswitchos.ordinary-history.v1", "codeswitchos.project-evidence.v2", "codeswitchos.project-evidence.v3", "codeswitchos.project-evidence.v4", "codeswitchos.project-evidence.v5"].includes(value.format) && value.projectId === operation.projectId && value.lifecycleGeneration === operation.lifecycleGeneration && value.throughSequence === operation.watermark && hash(value.evidenceDigest) && hash(value.previewDigest));
  requireValue(canonical(value.checkpoints) === canonical(operation.checkpoints) && canonical(value.memory) === canonical(operation.memory));
  requireValue((value.format === "codeswitchos.project-evidence.v5") === (value.memory !== undefined));
  if (value.memory) requireValue(operation.progress.memory?.afterIndex === value.memory.count && operation.progress.memory.normalizedBytes === value.memory.normalizedBytes && operation.progress.memory.digest === value.memory.digest);
  requireValue((value.format === "codeswitchos.project-evidence.v4") === (value.checkpoints !== undefined));
  if (value.checkpoints) requireValue(operation.progress.checkpoints?.afterIndex === value.checkpoints.count && operation.progress.checkpoints.normalizedBytes === value.checkpoints.normalizedBytes && operation.progress.checkpoints.digest === value.checkpoints.digest);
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
  if (value.checkpoints !== undefined) {
    checkpoints(value.checkpoints); const progress = value.progress.checkpoints; object(progress);
    requireValue(integer(progress.afterIndex) && progress.afterIndex <= value.checkpoints.count && integer(progress.normalizedBytes)
      && progress.normalizedBytes <= value.checkpoints.normalizedBytes && hash(progress.digest));
    if (value.operationKind === "preview") requireValue(value.checkpoints.previewOperationId === value.operationId);
    if (progress.afterIndex === value.checkpoints.count) requireValue(progress.digest === value.checkpoints.digest && progress.normalizedBytes === value.checkpoints.normalizedBytes);
    if (value.phase === "saved") requireValue(progress.afterIndex === value.checkpoints.count);
  } else requireValue(value.progress.checkpoints === undefined);
  requireValue(!(value.memory && value.checkpoints));
  if (value.memory !== undefined) {
    memory(value.memory,value.projectId); const progress=value.progress.memory; object(progress);
    requireValue(integer(progress.afterIndex) && progress.afterIndex <= value.memory.count && integer(progress.normalizedBytes) && progress.normalizedBytes <= value.memory.normalizedBytes && hash(progress.digest));
    if (value.operationKind === "preview") requireValue(value.memory.previewOperationId === value.operationId);
    if (progress.afterIndex === value.memory.count) requireValue(progress.digest === value.memory.digest && progress.normalizedBytes === value.memory.normalizedBytes);
    if (value.phase === "saved") requireValue(progress.afterIndex === value.memory.count);
  } else requireValue(value.progress.memory === undefined);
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
  requireValue(canonical(previous.checkpoints) === canonical(next.checkpoints) && canonical(previous.memory) === canonical(next.memory));
  requireValue(previous.projectId === next.projectId && previous.lifecycleGeneration === next.lifecycleGeneration && previous.operationKind === next.operationKind && previous.watermark === next.watermark);
  if (next.controlRevision < previous.controlRevision || next.progress.revision < previous.progress.revision) return false;
  if (previous.progress.memory && next.progress.memory) requireValue(next.progress.memory.afterIndex >= previous.progress.memory.afterIndex && next.progress.memory.normalizedBytes >= previous.progress.memory.normalizedBytes);
  if (previous.progress.checkpoints && next.progress.checkpoints) requireValue(next.progress.checkpoints.afterIndex >= previous.progress.checkpoints.afterIndex && next.progress.checkpoints.normalizedBytes >= previous.progress.checkpoints.normalizedBytes);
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

export function sameCheckpointSelection(left: ChatExportOperation["checkpoints"], right: ChatExportOperation["checkpoints"]) { return canonical(left) === canonical(right); }

export function sameCheckpointSelector(left: ChatExportCheckpointSelector, right: ChatExportCheckpointSelector) { return canonical(left) === canonical(right); }

export function sameMemorySelection(left: ChatExportOperation["memory"], right: ChatExportOperation["memory"]) { return canonical(left) === canonical(right); }
export function matchesMemoryInput(value: ChatExportOperation["memory"], selected: ChatExportMemoryInput) { return !!value && value.activeSelectionRevision === selected.activeSelectionRevision && canonical(value.controls) === canonical(selected.controls); }
