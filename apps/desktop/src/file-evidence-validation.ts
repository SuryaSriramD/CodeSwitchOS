import { evidenceDateMatches, validEvidenceDates } from "./evidence-search-dates";
import type { FileEvidencePhase, FileEvidenceAction, FileEvidenceRef, FileEvidenceObservation, FileEvidenceSearchRequest, FileEvidenceSearchResult, FileEvidenceReadResult } from "@codeswitchos/shared";

const encoder = new TextEncoder();
function requireEvidence(value: unknown): asserts value { if (!value) throw new Error("Saved file evidence could not be verified."); }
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
function phase(value: unknown): FileEvidencePhase { requireEvidence(value === "prepared" || value === "running" || value === "completed" || value === "rejected" || value === "unknown"); return value; }
function action(value: unknown): FileEvidenceAction { requireEvidence(value === "createFile" || value === "createDirectory" || value === "rename" || value === "trash"); return value; }
function omissions(value: unknown): string[] { const out = array(value, 8).map(v => text(v, 1024, 1)); requireEvidence(out.length > 0); return out; }
function path(value: unknown): string { const out = text(value, 4096, 1); requireEvidence(!out.startsWith("/") && out.split("/").every(part => part !== ".." && part !== ".git")); return out; }
function reference(value: unknown): FileEvidenceRef {
  const v = object(value, ["format", "projectId", "requestId", "originalCommandId", "eventId", "eventSequence", "revision", "sourceDigest"]);
  const projectId = uuid(v.projectId), requestId = uuid(v.requestId), revision = integer(v.revision, 1, 3);
  const originalCommandId = text(v.originalCommandId, 200, 1), fields = originalCommandId.split(":");
  requireEvidence(v.format === 1 && fields.length === 5 && fields[0] === "file-entry" && fields[1] === requestId && fields[2] === projectId && fields[4] === String(revision)); digest(fields[3]);
  return { format: 1, projectId, requestId, originalCommandId, eventId: uuid(v.eventId), eventSequence: integer(v.eventSequence, 1), revision, sourceDigest: digest(v.sourceDigest) };
}
export function fileEvidenceKey(v: FileEvidenceRef): string { return JSON.stringify([v.format, v.projectId, v.requestId, v.originalCommandId, v.eventId, v.eventSequence, v.revision, v.sourceDigest]); }
export function validFileEvidenceQuery(value: string): boolean { return value.length <= 1024 && value.trim().length > 0 && !value.includes("\0") && encoder.encode(value).length <= 4096; }
function observation(value: unknown): FileEvidenceObservation {
  const v = object(value, ["reference", "recordedAt", "action", "path", "destination", "workingCopyId", "phase", "detail", "originallyRetainedWriteFence", "executionAvailable"]);
  const kind = action(v.action), destination = v.destination === null ? null : path(v.destination);
  requireEvidence(v.executionAvailable === false && (kind === "rename" ? destination !== null : destination === null));
  return { reference: reference(v.reference), recordedAt: date(v.recordedAt), action: kind, path: path(v.path), destination, workingCopyId: text(v.workingCopyId, 256, 1), phase: phase(v.phase), detail: v.detail === null ? null : text(v.detail, 8192), originallyRetainedWriteFence: bool(v.originallyRetainedWriteFence), executionAvailable: false };
}
export function validateFileEvidenceSearch(value: unknown, request: FileEvidenceSearchRequest): FileEvidenceSearchResult {
  requireEvidence(validFileEvidenceQuery(request.query)); uuid(request.projectId); integer(request.limit, 1, 20); requireEvidence(validEvidenceDates(request.recordedDates));
  const v = object(value, ["projectId", "lifecycleGeneration", "matches", "hasMore", "omissions", "executionAvailable"]);
  requireEvidence(v.projectId === request.projectId && v.executionAvailable === false);
  if (request.requestId !== null) uuid(request.requestId); if (request.phase !== null) phase(request.phase);
  const matches = array(v.matches, request.limit).map(observation), seen = new Set<string>(); let previous = Number.MAX_SAFE_INTEGER;
  for (const row of matches) {
    requireEvidence(evidenceDateMatches(row.recordedAt, request.recordedDates));
    const key = fileEvidenceKey(row.reference);
    requireEvidence(row.reference.projectId === request.projectId && (request.requestId === null || row.reference.requestId === request.requestId) && (request.phase === null || row.phase === request.phase) && !seen.has(key) && row.reference.eventSequence < previous);
    seen.add(key); previous = row.reference.eventSequence;
  }
  const hasMore = bool(v.hasMore); requireEvidence(!hasMore || matches.length === request.limit);
  return { projectId: request.projectId, lifecycleGeneration: integer(v.lifecycleGeneration), matches, hasMore, omissions: omissions(v.omissions), executionAvailable: false };
}
export function validateFileEvidenceRead(value: unknown, expected: FileEvidenceObservation, lifecycleGeneration: number): FileEvidenceReadResult {
  const v = object(value, ["projectId", "lifecycleGeneration", "observation", "omissions", "executionAvailable"]), found = observation(v.observation);
  requireEvidence(v.projectId === expected.reference.projectId && v.executionAvailable === false && integer(v.lifecycleGeneration) === lifecycleGeneration && fileEvidenceKey(found.reference) === fileEvidenceKey(expected.reference) && JSON.stringify(found) === JSON.stringify(expected));
  return { projectId: expected.reference.projectId, lifecycleGeneration, observation: found, omissions: omissions(v.omissions), executionAvailable: false };
}

export { reference as validateFileEvidenceReference };
