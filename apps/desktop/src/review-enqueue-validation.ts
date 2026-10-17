import type { NativeProcessEvidenceRef } from "@codeswitchos/shared";
import type { ReviewEnqueueItem, ReviewEnqueueScope, ReviewEnqueueView } from "./review-enqueue-api";
const unavailable = "The original preparation reply could not be verified. Its earlier state remains retained.";
const fail = (): never => { throw new Error(unavailable); };
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
function object(value: unknown, keys: string[]): Record<string, unknown> {
  if (!value || typeof value !== "object" || Array.isArray(value)) return fail();
  const out = value as Record<string, unknown>;
  if (Object.keys(out).length !== keys.length || keys.some(key => !Object.hasOwn(out, key))) return fail();
  return out;
}
const text = (v: unknown): boolean => typeof v === "string" && v.length > 0 && v.length <= 4096;
export function samePreparation(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  const x = a as Record<string, unknown>, y = b as Record<string, unknown>;
  return Object.keys(x).length === Object.keys(y).length && Object.keys(x).every(k => Object.hasOwn(y, k) && samePreparation(x[k], y[k]));
}
export function preparationKey(owner: ReviewEnqueueScope, event: string): string {
  return `${owner.kind === "terminal" ? "terminal" : `service:${owner.sessionId}`}:${event}`;
}
function scope(value: unknown): ReviewEnqueueScope {
  if (!value || typeof value !== "object") return fail();
  const kind = (value as { kind?: unknown }).kind;
  const o = object(value, kind === "terminal" ? ["kind"] : ["kind", "sessionId"]);
  if (kind !== "terminal" && (kind !== "service" || !uuid(o.sessionId))) return fail();
  return structuredClone(value) as ReviewEnqueueScope;
}
export function validatePreparation(value: unknown, project: string, expected?: NativeProcessEvidenceRef): ReviewEnqueueView {
  const v = object(value, ["reference", "returned", "joined", "noWorkerStarted", "stopped", "recoveryRequired", "receipt", "error", "publication", "acknowledged", "historyOnly", "executionAvailable"]);
  const r = object(v.reference, ["projectId", "processRunId", "commandId", "projectSequence", "revision", "eventId", "requestDigest"]);
  if (!uuid(project) || r.projectId !== project || !uuid(r.processRunId) || !uuid(r.commandId) || !uuid(r.eventId) || r.commandId !== r.eventId || !Number.isSafeInteger(r.projectSequence) || (r.projectSequence as number) < 1 || !Number.isSafeInteger(r.revision) || (r.revision as number) < 2 || typeof r.requestDigest !== "string" || !/^[0-9a-f]{64}$/.test(r.requestDigest) || (expected && !samePreparation(r, expected))) return fail();
  for (const k of ["returned", "joined", "noWorkerStarted", "stopped", "recoveryRequired", "acknowledged", "historyOnly"]) if (typeof v[k] !== "boolean") return fail();
  if (v.executionAvailable !== false || (v.error !== null && !text(v.error)) || (v.publication !== null && !uuid(v.publication))) return fail();
  const known = v.returned && (v.joined || v.noWorkerStarted) && !v.recoveryRequired;
  if ((v.receipt !== null) !== (v.publication !== null) || (v.publication !== null && !known) || (v.recoveryRequired && (v.receipt !== null || v.error === null)) || (v.noWorkerStarted && (v.joined || !v.returned)) || v.historyOnly !== v.acknowledged || (v.acknowledged && v.publication === null)) return fail();
  if (v.receipt !== null) {
    const receipt = object(v.receipt, ["original", "phase", "duplicate", "omitted", "executionAvailable"]);
    if (receipt.executionAvailable !== false || typeof receipt.duplicate !== "boolean") return fail();
    if (receipt.original === null) {
      if (receipt.phase !== null || receipt.duplicate || !text(receipt.omitted)) return fail();
    } else if (!uuid(receipt.original) || typeof receipt.phase !== "string" || !["queued", "cancelled", "attemptReserved", "submissionUnknown", "proposalAvailable", "rejected", "expired"].includes(String(receipt.phase)) || receipt.omitted !== null || v.noWorkerStarted) return fail();
  }
  return structuredClone(value) as ReviewEnqueueView;
}
export function validatePreparations(value: unknown, project: string): ReviewEnqueueItem[] {
  if (!Array.isArray(value) || value.length > 512) return fail();
  const seen = new Set<string>();
  return value.map(item => {
    const v = object(item, ["owner", "view"]), owner = scope(v.owner), view = validatePreparation(v.view, project);
    const key = preparationKey(owner, view.reference.eventId);
    if (seen.has(key)) return fail();
    seen.add(key);
    return { owner, view };
  });
}
