import { evidenceDateMatches, validEvidenceDates } from "./evidence-search-dates";
import type { NativeCheckEvidenceReadResult, NativeCheckEvidenceRef, NativeCheckEvidenceSearchHit, NativeCheckEvidenceSearchRequest, NativeCheckEvidenceSearchResult, NativeCheckOutcome, NativeCheckResult } from "@codeswitchos/shared";

const encoder = new TextEncoder();
function requireEvidence(value: unknown): asserts value { if (!value) throw new Error("Saved check evidence could not be verified."); }
function object(value: unknown, keys: readonly string[]): Record<string, unknown> {
  requireEvidence(value !== null && typeof value === "object" && !Array.isArray(value));
  const out = value as Record<string, unknown>;
  requireEvidence(Object.keys(out).length === keys.length && keys.every(key => Object.hasOwn(out, key)));
  return out;
}
function text(value: unknown, max: number, min = 0): string {
  requireEvidence(typeof value === "string" && value.length >= min && value.length <= max && !value.includes("\0") && encoder.encode(value).length <= max); return value;
}
function integer(value: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): number { requireEvidence(typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max); return value; }
function bool(value: unknown): boolean { requireEvidence(typeof value === "boolean"); return value; }
function uuid(value: unknown): string { requireEvidence(typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000"); return value; }
function digest(value: unknown): string { requireEvidence(typeof value === "string" && /^[0-9a-f]{64}$/.test(value)); return value; }
function array(value: unknown, max: number): unknown[] { requireEvidence(Array.isArray(value) && value.length <= max && Array.from({ length: value.length }, (_, i) => Object.hasOwn(value, i)).every(Boolean)); return value; }
function date(value: unknown): string { const out = text(value, 128, 1); requireEvidence(Number.isFinite(Date.parse(out))); return out; }
function outcome(value: unknown): NativeCheckOutcome { requireEvidence(value === "exitZero" || value === "exitNonzero" || value === "interrupted" || value === "unknown"); return value; }
function omissions(value: unknown): string[] { const out = array(value, 8).map(v => text(v, 1024, 1)); requireEvidence(out.length > 0); return out; }
function reference(value: unknown): NativeCheckEvidenceRef {
  const v = object(value, ["format", "projectId", "batchId", "commandId", "eventId", "eventSequence", "revision", "sourceDigest"]);
  const revision = integer(v.revision, 1, 68), batchId = uuid(v.batchId);
  requireEvidence(v.format === 1 && v.commandId === `integration-check:${batchId}:${String(revision).padStart(3, "0")}`);
  return { format: 1, projectId: uuid(v.projectId), batchId, commandId: v.commandId as string, eventId: uuid(v.eventId), eventSequence: integer(v.eventSequence, 1), revision, sourceDigest: digest(v.sourceDigest) };
}
export function nativeCheckEvidenceKey(v: NativeCheckEvidenceRef): string { return JSON.stringify([v.format, v.projectId, v.batchId, v.commandId, v.eventId, v.eventSequence, v.revision, v.sourceDigest]); }
export function validNativeCheckQuery(value: string): boolean { return value.length <= 1024 && value.trim().length > 0 && !value.includes("\0") && encoder.encode(value).length <= 4096; }
export function validateNativeCheckSearch(value: unknown, request: NativeCheckEvidenceSearchRequest): NativeCheckEvidenceSearchResult {
  requireEvidence(validNativeCheckQuery(request.query)); uuid(request.projectId); integer(request.limit, 1, 20); requireEvidence(validEvidenceDates(request.recordedDates));
  if (request.batchId !== null) uuid(request.batchId);
  if (request.outcome !== null) outcome(request.outcome);
  const v = object(value, ["projectId", "lifecycleGeneration", "matches", "hasMore", "omissions", "executionAvailable"]);
  requireEvidence(v.projectId === request.projectId && v.executionAvailable === false);
  const ids = new Set<string>(), sequences = new Set<number>(), commands = new Set<string>();
  const matches = array(v.matches, request.limit).map(raw => {
    const row = object(raw, ["reference", "recordedAt", "title", "preview", "previewTruncated", "outcome", "syntheticRuntime", "executionAvailable"]);
    const ref = reference(row.reference), result = outcome(row.outcome);
    requireEvidence(evidenceDateMatches(date(row.recordedAt), request.recordedDates));
    requireEvidence(row.executionAvailable === false && ref.projectId === request.projectId && (request.batchId === null || ref.batchId === request.batchId) && (request.outcome === null || result === request.outcome));
    requireEvidence(!ids.has(ref.eventId) && !sequences.has(ref.eventSequence) && !commands.has(ref.commandId));
    ids.add(ref.eventId); sequences.add(ref.eventSequence); commands.add(ref.commandId);
    return { reference: ref, recordedAt: date(row.recordedAt), title: text(row.title, 120, 1), preview: text(row.preview, 4800), previewTruncated: bool(row.previewTruncated), outcome: result, syntheticRuntime: bool(row.syntheticRuntime), executionAvailable: false } satisfies NativeCheckEvidenceSearchHit;
  });
  const hasMore = bool(v.hasMore); requireEvidence(!hasMore || matches.length === request.limit);
  return { projectId: request.projectId, lifecycleGeneration: integer(v.lifecycleGeneration), matches, hasMore, omissions: omissions(v.omissions), executionAvailable: false };
}
const reasons = ["processExited", "stopRequested", "controlEof", "heartbeatExpired", "runtimeExpired", "protocolViolation", "resultChannelLost", "spawnFailed", "internalFailure", "startupExpired", "inputBackpressure", "inputClosed", "outputBackpressure", "outputIncomplete"];
function result(value: unknown): NativeCheckResult {
  const v = object(value, ["index", "actionId", "dispatchId", "runnerInstance", "launchDigest", "outcome", "reason", "exitCode", "signal", "output", "rawOutputDigest", "outputComplete", "discardedBytes", "treeUnchanged", "currentInputs", "descendantQuiescenceVerified", "workspaceReconciled", "candidateValidated"]);
  requireEvidence(v.index === 0 && (v.reason === null || reasons.includes(v.reason as string)));
  const output = v.output === null ? null : object(v.output, ["hash", "size"]);
  const kind = outcome(v.outcome);
  const exitCode = v.exitCode === null ? null : integer(v.exitCode, -2147483648, 2147483647);
  const signal = v.signal === null ? null : integer(v.signal, 1, 2147483647);
  requireEvidence((kind !== "exitZero" && kind !== "exitNonzero") || (v.reason === "processExited" && signal === null));
  requireEvidence(kind !== "exitZero" || exitCode === 0);
  requireEvidence(kind !== "exitNonzero" || (exitCode !== null && exitCode > 0));
  return { index: 0, actionId: uuid(v.actionId), dispatchId: uuid(v.dispatchId), runnerInstance: uuid(v.runnerInstance), launchDigest: digest(v.launchDigest), outcome: kind, reason: v.reason as NativeCheckResult["reason"], exitCode, signal, output: output === null ? null : { hash: digest(output.hash), size: integer(output.size) }, rawOutputDigest: v.rawOutputDigest === null ? null : digest(v.rawOutputDigest), outputComplete: bool(v.outputComplete), discardedBytes: integer(v.discardedBytes), treeUnchanged: bool(v.treeUnchanged), currentInputs: bool(v.currentInputs), descendantQuiescenceVerified: bool(v.descendantQuiescenceVerified), workspaceReconciled: bool(v.workspaceReconciled), candidateValidated: bool(v.candidateValidated) };
}
export function validateNativeCheckRead(value: unknown, expected: NativeCheckEvidenceSearchHit, lifecycleGeneration: number): NativeCheckEvidenceReadResult {
  const v = object(value, ["projectId", "lifecycleGeneration", "reference", "recordedAt", "title", "purpose", "program", "arguments", "relativeCwd", "checkId", "definitionRevision", "definitionDigest", "runtimeId", "runtimeDigest", "syntheticRuntime", "result", "omissions", "executionAvailable"]);
  const ref = reference(v.reference), observed = result(v.result);
  requireEvidence(v.executionAvailable === false && v.projectId === ref.projectId && nativeCheckEvidenceKey(ref) === nativeCheckEvidenceKey(expected.reference) && integer(v.lifecycleGeneration) === lifecycleGeneration && v.title === expected.title && v.recordedAt === expected.recordedAt && v.syntheticRuntime === expected.syntheticRuntime && observed.outcome === expected.outcome);
  return { projectId: ref.projectId, lifecycleGeneration, reference: ref, recordedAt: date(v.recordedAt), title: text(v.title, 120, 1), purpose: text(v.purpose, 2000), program: text(v.program, 512, 1), arguments: array(v.arguments, 64).map(v => text(v, 1024)), relativeCwd: text(v.relativeCwd, 512, 1), checkId: uuid(v.checkId), definitionRevision: integer(v.definitionRevision, 1), definitionDigest: digest(v.definitionDigest), runtimeId: uuid(v.runtimeId), runtimeDigest: digest(v.runtimeDigest), syntheticRuntime: bool(v.syntheticRuntime), result: observed, omissions: omissions(v.omissions), executionAvailable: false };
}

export { reference as validateNativeCheckEvidenceReference };
