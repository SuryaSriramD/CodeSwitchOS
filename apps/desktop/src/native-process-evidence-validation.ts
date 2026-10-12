import { evidenceDateMatches, validEvidenceDates } from "./evidence-search-dates";
import type { NativeProcessBatch, NativeProcessData, NativeProcessEvidenceReadResult, NativeProcessEvidenceRef, NativeProcessEvidenceRole, NativeProcessEvidenceSearchHit, NativeProcessEvidenceSearchRequest, NativeProcessEvidenceSearchResult, NativeProcessIntent, NativeProcessObservation } from "@codeswitchos/shared";

const encoder = new TextEncoder();
const failure = "Saved process evidence could not be verified. Search again to check access and the original record.";
function requireEvidence(condition: unknown): asserts condition { if (!condition) throw new Error(failure); }
function object(value: unknown, keys: readonly string[]): Record<string, unknown> {
  requireEvidence(value !== null && typeof value === "object" && !Array.isArray(value));
  const out = value as Record<string, unknown>;
  requireEvidence(Object.keys(out).length === keys.length && keys.every(key => Object.hasOwn(out, key)));
  return out;
}
function integer(value: unknown, minimum = 0, maximum = Number.MAX_SAFE_INTEGER): number {
  requireEvidence(typeof value === "number" && Number.isSafeInteger(value) && value >= minimum && value <= maximum); return value;
}
function bool(value: unknown): boolean { requireEvidence(typeof value === "boolean"); return value; }
function text(value: unknown, maximum: number, minimum = 0): string {
  requireEvidence(typeof value === "string" && value.length <= maximum && !value.includes("\0") && encoder.encode(value).byteLength <= maximum && value.length >= minimum); return value;
}
function uuid(value: unknown): string {
  requireEvidence(typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000"); return value;
}
function hash(value: unknown): string { requireEvidence(typeof value === "string" && /^[0-9a-f]{64}$/.test(value)); return value; }
function role(value: unknown): NativeProcessEvidenceRole { requireEvidence(value === "intent" || value === "observation"); return value; }
function denseArray(value: unknown, maximum: number): unknown[] {
  requireEvidence(Array.isArray(value) && value.length <= maximum && Array.from({ length: value.length }, (_, index) => Object.hasOwn(value, index)).every(Boolean)); return value;
}
const refKeys = ["projectId", "processRunId", "commandId", "projectSequence", "revision", "eventId", "requestDigest"];
function reference(value: unknown): NativeProcessEvidenceRef {
  const r = object(value, refKeys);
  const revision = integer(r.revision, 1, 6), eventId = r.eventId === null ? null : uuid(r.eventId);
  requireEvidence((revision === 1) === (eventId === null));
  requireEvidence(eventId === null || r.commandId === eventId);
  return { projectId: uuid(r.projectId), processRunId: uuid(r.processRunId), commandId: uuid(r.commandId), projectSequence: integer(r.projectSequence, 1), revision, eventId, requestDigest: hash(r.requestDigest) };
}
export function nativeProcessEvidenceKey(r: NativeProcessEvidenceRef): string {
  return JSON.stringify([r.projectId, r.processRunId, r.commandId, r.projectSequence, r.revision, r.eventId, r.requestDigest]);
}
export function validNativeProcessQuery(value: string): boolean { return value.length <= 1024 && value.trim().length > 0 && !value.includes("\0") && encoder.encode(value).byteLength <= 4096; }
function omissions(value: Record<string, unknown>) { requireEvidence(value.outputOmitted === true && value.descendantUnverified === true && value.executionAvailable === false); }

/** A fresh projection is returned so later caller mutation cannot change validated evidence. */
export function validateNativeProcessSearch(value: unknown, request: NativeProcessEvidenceSearchRequest): NativeProcessEvidenceSearchResult {
  requireEvidence(validNativeProcessQuery(request.query)); uuid(request.projectId); integer(request.limit, 1, 20); requireEvidence(validEvidenceDates(request.recordedDates));
  if (request.processRunId !== null) uuid(request.processRunId);
  if (request.role !== null) role(request.role);
  const v = object(value, ["projectId", "lifecycleGeneration", "matches", "hasMore", "executionAvailable"]);
  requireEvidence(v.projectId === request.projectId && v.executionAvailable === false);
  const commands = new Set<string>(), sequences = new Set<number>(), events = new Set<string>(), runRevisions = new Set<string>();
  const matches = denseArray(v.matches, request.limit).map(raw => {
    const item = object(raw, ["reference", "role", "recordedAt", "preview", "previewTruncated", "retainedRedacted", "outputOmitted", "descendantUnverified", "executionAvailable"]);
    const ref = reference(item.reference), kind = role(item.role); omissions(item);
    requireEvidence(ref.projectId === request.projectId && (request.processRunId === null || ref.processRunId === request.processRunId) && (request.role === null || kind === request.role) && (kind === "intent") === (ref.revision === 1));
    const runRevision = JSON.stringify([ref.processRunId, ref.revision]);
    requireEvidence(!commands.has(ref.commandId) && !sequences.has(ref.projectSequence) && !runRevisions.has(runRevision) && (ref.eventId === null || !events.has(ref.eventId)));
    commands.add(ref.commandId); sequences.add(ref.projectSequence); runRevisions.add(runRevision); if (ref.eventId) events.add(ref.eventId);
    const recordedAt = text(item.recordedAt, 128, 1); requireEvidence(Number.isFinite(Date.parse(recordedAt)) && evidenceDateMatches(recordedAt, request.recordedDates));
    return { reference: ref, role: kind, recordedAt, preview: text(item.preview, 2048), previewTruncated: bool(item.previewTruncated), retainedRedacted: bool(item.retainedRedacted), outputOmitted: true, descendantUnverified: true, executionAvailable: false } satisfies NativeProcessEvidenceSearchHit;
  });
  const hasMore = bool(v.hasMore); requireEvidence(!hasMore || matches.length === request.limit);
  return { projectId: request.projectId, lifecycleGeneration: integer(v.lifecycleGeneration), matches, hasMore, executionAvailable: false };
}

function intent(value: unknown, ref: NativeProcessEvidenceRef): NativeProcessIntent {
  const v = object(value, ["format", "descriptor", "processRunId", "projectLifecycleGeneration", "coreInstance", "coreGeneration", "preparedAtMs", "originalDescriptorDigest", "retainedDescriptorDigest", "descriptorRedacted", "redactionVersion"]);
  const d = object(v.descriptor, ["requestId", "projectId", "originalProjectRevision", "binding", "kind", "canonicalCwd", "program", "args", "definition", "nativeServiceSessionId"]);
  const b = object(d.binding, ["projectId", "workingCopyId", "rootGeneration"]);
  requireEvidence(v.format === 1 && v.redactionVersion === 1 && v.processRunId === ref.processRunId && d.requestId === ref.commandId && d.projectId === ref.projectId && b.projectId === ref.projectId && v.originalDescriptorDigest === ref.requestDigest);
  requireEvidence(d.kind === "ptyShell" || d.kind === "namedTask");
  const definition = d.definition === null ? null : object(d.definition, ["taskId", "version"]);
  requireEvidence(d.kind === "ptyShell" ? definition === null && d.nativeServiceSessionId === null : definition !== null && d.nativeServiceSessionId !== null);
  const descriptor: NativeProcessIntent["descriptor"] = {
    requestId: ref.commandId, projectId: ref.projectId, originalProjectRevision: integer(d.originalProjectRevision, 1),
    binding: { projectId: ref.projectId, workingCopyId: text(b.workingCopyId, 1024, 1), rootGeneration: text(b.rootGeneration, 1024, 1) }, kind: d.kind,
    canonicalCwd: text(d.canonicalCwd, 32768, 1), program: text(d.program, 32768, 1), args: denseArray(d.args, 256).map(arg => text(arg, 32768)),
    definition: definition === null ? null : { taskId: text(definition.taskId, 1024, 1), version: hash(definition.version) }, nativeServiceSessionId: d.nativeServiceSessionId === null ? null : uuid(d.nativeServiceSessionId),
  };
  requireEvidence(encoder.encode(JSON.stringify(descriptor)).byteLength <= 32768);
  return { format: 1, descriptor, processRunId: ref.processRunId, projectLifecycleGeneration: integer(v.projectLifecycleGeneration), coreInstance: uuid(v.coreInstance), coreGeneration: integer(v.coreGeneration, 1), preparedAtMs: integer(v.preparedAtMs, 1), originalDescriptorDigest: hash(v.originalDescriptorDigest), retainedDescriptorDigest: hash(v.retainedDescriptorDigest), descriptorRedacted: bool(v.descriptorRedacted), redactionVersion: 1 };
}
function data(value: unknown): NativeProcessData {
  requireEvidence(value !== null && typeof value === "object");
  const kind = (value as Record<string, unknown>).kind;
  if (kind === "launchIssued") { object(value, ["kind"]); return { kind }; }
  if (kind === "spawnObserved") { const v = object(value, ["kind", "startedAtMs"]); return { kind, startedAtMs: integer(v.startedAtMs, 1) }; }
  if (kind === "launchNotStarted" || kind === "spawnFailed" || kind === "observationUnknown") { const v = object(value, ["kind", "detail"]); return { kind, detail: text(v.detail, 4096, 1) }; }
  requireEvidence(kind === "leaderExited");
  const v = object(value, ["kind", "startedAtMs", "endedAtMs", "durationMs", "exitCode", "signal"]);
  requireEvidence((v.exitCode === null) !== (v.signal === null));
  // Duration is independently monotonic; wall clock timestamps may move backwards.
  return { kind, startedAtMs: integer(v.startedAtMs, 1), endedAtMs: integer(v.endedAtMs, 1), durationMs: integer(v.durationMs), exitCode: v.exitCode === null ? null : integer(v.exitCode, 0, 0xffffffff), signal: v.signal === null ? null : text(v.signal, 128, 1) };
}
function observation(value: unknown, ref: NativeProcessEvidenceRef): NativeProcessObservation {
  const v = object(value, ["eventId", "sequence", "source", "observedAtMs", "recordedAtMs", "data", "detailRedacted", "outputCoverage", "descendantSettlement"]);
  requireEvidence(v.eventId === ref.eventId && v.sequence === ref.revision - 1 && v.outputCoverage === "omitted" && v.descendantSettlement === "unverified");
  requireEvidence(v.source === "nativeLauncher" || v.source === "nativeWaitid" || v.source === "packagedTaskHost");
  const observed = data(v.data);
  requireEvidence(v.source !== "nativeLauncher" || observed.kind !== "leaderExited");
  requireEvidence(v.source !== "nativeWaitid" || observed.kind === "leaderExited");
  requireEvidence(v.source !== "packagedTaskHost" || observed.kind !== "launchIssued");
  return { eventId: uuid(v.eventId), sequence: integer(v.sequence, 1, 5), source: v.source, observedAtMs: integer(v.observedAtMs, 1), recordedAtMs: integer(v.recordedAtMs, 1), data: observed, detailRedacted: bool(v.detailRedacted), outputCoverage: "omitted", descendantSettlement: "unverified" };
}
export function validateNativeProcessRead(value: unknown, expected: NativeProcessEvidenceSearchHit, lifecycleGeneration: number): NativeProcessEvidenceReadResult {
  const v = object(value, ["projectId", "lifecycleGeneration", "reference", "role", "batch", "outputOmitted", "descendantUnverified", "executionAvailable"]);
  const ref = reference(v.reference); omissions(v);
  requireEvidence(nativeProcessEvidenceKey(ref) === nativeProcessEvidenceKey(expected.reference) && v.projectId === ref.projectId && integer(v.lifecycleGeneration) === lifecycleGeneration && v.role === expected.role);
  const b = object(v.batch, ["format", "receipt", "intent", "observation"]);
  const r = object(b.receipt, [...refKeys, "duplicate", "executionAvailable"]);
  const receiptRef = reference(Object.fromEntries(refKeys.map(key => [key, r[key]])));
  requireEvidence(b.format === 1 && nativeProcessEvidenceKey(receiptRef) === nativeProcessEvidenceKey(ref) && r.duplicate === false && r.executionAvailable === false);
  requireEvidence(expected.role === "intent" ? ref.revision === 1 && b.intent !== null && b.observation === null : ref.revision > 1 && b.intent === null && b.observation !== null);
  const batch: NativeProcessBatch = { format: 1, receipt: { ...receiptRef, duplicate: false, executionAvailable: false }, intent: b.intent === null ? null : intent(b.intent, ref), observation: b.observation === null ? null : observation(b.observation, ref) };
  return { projectId: ref.projectId, lifecycleGeneration, reference: ref, role: expected.role, batch, outputOmitted: true, descendantUnverified: true, executionAvailable: false };
}

export { reference as validateNativeProcessEvidenceReference };
