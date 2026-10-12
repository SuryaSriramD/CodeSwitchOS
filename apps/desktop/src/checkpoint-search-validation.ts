import type { CheckpointSearchReference, CheckpointSearchHit, CheckpointSearchObservation, CheckpointSearchRequest, CheckpointSearchSource } from "@codeswitchos/shared";
import { validateCheckpointEvidence, type CheckpointEvidenceObservation } from "./continuation-checkpoint-evidence";
const record = (v: unknown): v is Record<string, unknown> => !!v && typeof v === "object" && !Array.isArray(v);
const uuid = (v: unknown) => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const counter = (v: unknown) => typeof v === "string" && /^(0|[1-9][0-9]{0,19})$/.test(v) && BigInt(v) <= 18446744073709551615n;
const source = (v: unknown): v is CheckpointSearchSource => record(v) && uuid(v.epoch) && counter(v.revision) && v.revision !== "0"
  && counter(v.lifecycleRevision) && hash(v.canonicalBodySha256) && counter(v.canonicalBodyBytes) && BigInt(v.canonicalBodyBytes as string) <= 2097152n;
const fail = (): never => { throw Error("Saved checkpoint sources changed or could not be verified. Search again."); };
export const validCheckpointTitle = (value: string) => !!value.trim() && new TextEncoder().encode(value).length <= 256 && !/[\u0000-\u001f\u007f]/.test(value);
export function sameCheckpointSource(a: CheckpointSearchSource | null, b: CheckpointSearchSource | null) {
  return a === null || b === null ? a === b : a.epoch === b.epoch && a.revision === b.revision && a.lifecycleRevision === b.lifecycleRevision
    && a.canonicalBodySha256 === b.canonicalBodySha256 && a.canonicalBodyBytes === b.canonicalBodyBytes;
}
export function validateCheckpointSearch(value: unknown, request: CheckpointSearchRequest): CheckpointSearchObservation {
  if (!record(value) || new TextEncoder().encode(JSON.stringify(value)).length > 160 * 1024) return fail();
  if (value.state === "unavailable" && typeof value.reason === "string" && value.reason.length > 0 && value.reason.length <= 2048) return value as unknown as CheckpointSearchObservation;
  const p = value.page;
  if (value.state !== "available" || !record(p) || p.projectId !== request.projectId || !uuid(p.projectId)
    || p.titleOnly !== true || p.discoveryComplete !== false || p.executionAvailable !== false
    || !Number.isSafeInteger(p.inspectedConversations) || (p.inspectedConversations as number) < 0 || (p.inspectedConversations as number) > request.limit || request.limit > 8
    || !Number.isSafeInteger(p.unavailableConversations) || (p.unavailableConversations as number) < 0 || (p.unavailableConversations as number) > (p.inspectedConversations as number)
    || !Array.isArray(p.matches) || p.matches.length + (p.unavailableConversations as number) > (p.inspectedConversations as number)
    || !(p.nextCursor === null || (typeof p.nextCursor === "string" && p.nextCursor.length > 0 && p.nextCursor.length <= 8192 && p.nextCursor !== request.cursor))) return fail();
  const originals = new Set<string>(); let epoch: string | undefined, lifecycle: string | undefined;
  for (const hit of p.matches) {
    if (!record(hit) || typeof hit.title !== "string" || new TextEncoder().encode(hit.title).length > 1024 || !hit.title.toLowerCase().includes(request.query.trim().toLowerCase())
      || !["codex", "claude"].includes(hit.provider as string) || (request.provider !== null && hit.provider !== request.provider) || !record(hit.reference)) return fail();
    const r = hit.reference;
    if (r.projectId !== request.projectId || !uuid(r.conversationId) || !uuid(r.checkpointCommandId) || !hash(r.expectedDigest)
      || (request.conversationId !== null && r.conversationId !== request.conversationId) || !source(r.headerSource)
      || !(r.handoffSource === null || source(r.handoffSource))) return fail();
    if (r.handoffSource !== null && (r.handoffSource.epoch !== r.headerSource.epoch || r.handoffSource.lifecycleRevision !== r.headerSource.lifecycleRevision)) return fail();
    if ((epoch !== undefined && epoch !== r.headerSource.epoch) || (lifecycle !== undefined && lifecycle !== r.headerSource.lifecycleRevision) || originals.has(r.conversationId as string)) return fail();
    epoch = r.headerSource.epoch; lifecycle = r.headerSource.lifecycleRevision; originals.add(r.conversationId as string);
  }
  return value as unknown as CheckpointSearchObservation;
}
export function validateSearchedCheckpoint(value: unknown, hit: CheckpointSearchHit): CheckpointEvidenceObservation {
  const observation = validateCheckpointEvidence(value, hit.reference);
  if (observation.state === "available" && (observation.evidence.targetProvider !== hit.provider
    || !sameCheckpointSource(observation.evidence.headerSource, hit.reference.headerSource)
    || !sameCheckpointSource(observation.evidence.handoffSource, hit.reference.handoffSource))) return fail();
  return observation;
}

/** Exact typed selection shared by checkpoint search and learning. */
export function validateCheckpointReference(value: unknown): CheckpointSearchReference {
  if (!record(value) || Object.keys(value).length !== 6 || !uuid(value.projectId) || !uuid(value.conversationId)
    || !uuid(value.checkpointCommandId) || !hash(value.expectedDigest) || !source(value.headerSource)
    || Object.keys(value.headerSource).length !== 5 || !(value.handoffSource === null || source(value.handoffSource))) return fail();
  if (value.handoffSource !== null && (Object.keys(value.handoffSource).length !== 5
    || value.handoffSource.epoch !== value.headerSource.epoch || value.handoffSource.lifecycleRevision !== value.headerSource.lifecycleRevision)) return fail();
  return structuredClone(value) as unknown as CheckpointSearchReference;
}
