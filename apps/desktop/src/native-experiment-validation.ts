import type { NativeExperimentEvidence, NativeExperimentEvidencePhase, NativeExperimentHistory, NativeExperimentStageEvidence, NativeExperimentView, PrepareNativeExperimentRequest, RunExperimentPositiveRequest, RunExperimentRestrictedRequest, StopNativeExperimentRequest } from "@codeswitchos/shared";

const invalid = () => new Error("Native experiment response could not be verified.");
export const experimentUuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const positive = (v: unknown): v is number => typeof v === "number" && Number.isSafeInteger(v) && v > 0;
const bool = (v: unknown): v is boolean => typeof v === "boolean";
function object(v: unknown, keys: readonly string[]): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v) || Object.keys(v).length !== keys.length || keys.some(key => !Object.hasOwn(v, key))) throw invalid();
  return v as Record<string, unknown>;
}
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
export const evidenceSlots = ["reservation", "preparation", "configuration", "intent", "positive", "restricted"] as const;
type Slot = typeof evidenceSlots[number];
const limits: Record<Slot, number> = { reservation: 1, preparation: 8, configuration: 4, intent: 2, positive: 2, restricted: 2 };
const phases: Record<Slot, NativeExperimentEvidencePhase[]> = {
  reservation: ["reserved"], preparation: ["intent", "allocationStarted", "allocationObserved", "preparationStarted", "prepared", "stopped", "reconciliationRequired"],
  configuration: ["intent", "stagingStarted", "staged", "stopped", "reconciliationRequired"], intent: ["intent", "stopped"],
  positive: ["claimed", "observed", "stopped", "reconciliationRequired"], restricted: ["claimed", "observed", "stopped", "reconciliationRequired"],
};
export function validatePrepareRequest(v: unknown): PrepareNativeExperimentRequest {
  const r = object(v, ["commandId", "expectedCapacityRevision"]);
  if (!experimentUuid(r.commandId) || r.expectedCapacityRevision !== 0) throw invalid();
  return { commandId: r.commandId, expectedCapacityRevision: 0 };
}
export function validatePositiveRequest(v: unknown): RunExperimentPositiveRequest {
  const r = object(v, ["experimentId", "commandId", "expectedIntentRevision", "expectedIntentDigest"]);
  if (!experimentUuid(r.experimentId) || !experimentUuid(r.commandId) || r.expectedIntentRevision !== 1 || !hash(r.expectedIntentDigest)) throw invalid();
  return { experimentId: r.experimentId, commandId: r.commandId, expectedIntentRevision: 1, expectedIntentDigest: r.expectedIntentDigest };
}
export function validateRestrictedRequest(v: unknown): RunExperimentRestrictedRequest {
  const r = object(v, ["experimentId", "commandId", "expectedIntentRevision", "expectedIntentDigest", "expectedPositiveRevision", "expectedPositiveDigest"]);
  const p = validatePositiveRequest({ experimentId: r.experimentId, commandId: r.commandId, expectedIntentRevision: r.expectedIntentRevision, expectedIntentDigest: r.expectedIntentDigest });
  if (r.expectedPositiveRevision !== 2 || !hash(r.expectedPositiveDigest)) throw invalid();
  return { ...p, expectedPositiveRevision: 2, expectedPositiveDigest: r.expectedPositiveDigest };
}
export function validateStopRequest(v: unknown): StopNativeExperimentRequest {
  const r = object(v, ["experimentId"]); if (!experimentUuid(r.experimentId)) throw invalid(); return { experimentId: r.experimentId };
}
function stage(v: unknown, slot: Slot): NativeExperimentStageEvidence | null {
  if (v === null) return null;
  const r = object(v, ["revision", "phase", "commandId", "eventId", "eventSequence", "recordDigest"]);
  if (!positive(r.revision) || r.revision > limits[slot] || !phases[slot].includes(r.phase as NativeExperimentEvidencePhase)
    || typeof r.commandId !== "string" || !/^[A-Za-z0-9._:-]{1,256}$/.test(r.commandId) || !experimentUuid(r.eventId) || !positive(r.eventSequence) || !hash(r.recordDigest)) throw invalid();
  if (slot === "intent" && (r.revision === 1) !== (r.phase === "intent")) throw invalid();
  if ((slot === "positive" || slot === "restricted") && (r.revision === 1) !== (r.phase === "claimed")) throw invalid();
  if ((slot === "preparation" || slot === "configuration") && (r.revision === 1) !== (r.phase === "intent")) throw invalid();
  return { revision: r.revision, phase: r.phase as NativeExperimentEvidencePhase, commandId: r.commandId, eventId: r.eventId, eventSequence: r.eventSequence, recordDigest: r.recordDigest };
}
export function validateExperimentEvidence(v: unknown): NativeExperimentEvidence {
  const r = object(v, evidenceSlots); const result = Object.fromEntries(evidenceSlots.map(key => [key, stage(r[key], key)])) as unknown as NativeExperimentEvidence;
  const entries = evidenceSlots.flatMap(key => result[key] ? [result[key]!] : []);
  if (new Set(entries.map(e => e.eventId)).size !== entries.length || new Set(entries.map(e => e.eventSequence)).size !== entries.length) throw invalid();
  // Evidence reads are not one atomic six-stage snapshot; don't infer current
  // eligibility, physical identities or stage completion from neighboring slots.
  return result;
}
export function retainExperimentEvidence(previous: NativeExperimentEvidence, incoming: NativeExperimentEvidence) {
  for (const key of evidenceSlots) {
    const old = previous[key], next = incoming[key]; if (!old) continue;
    if (!next || next.revision < old.revision || next.revision === old.revision && !same(next, old)) throw invalid();
    if (next.revision > old.revision) {
      if (next.eventSequence <= old.eventSequence || next.eventId === old.eventId || next.commandId === old.commandId
        || ["stopped", "reconciliationRequired"].includes(old.phase) && next.phase !== old.phase) throw invalid();
      const order = phases[key];
      if (!["stopped", "reconciliationRequired"].includes(next.phase) && order.indexOf(next.phase) < order.indexOf(old.phase)) throw invalid();
    }
  }
}
const livePhases = ["checking", "preparing", "prepared", "positiveRunning", "positiveObserved", "restrictedRunning", "restrictedObserved", "persistencePending", "stopped", "preflightUnavailable", "reservationUncertain", "historyOnly", "reconciliationRequired"] as const;
const issues = ["signingUnavailable", "candidateUnavailable", "candidateMismatch", "stopped", "persistence", "reservationUncertain", "historicalReservation", "ownerLost", "nativeUncertain", "sourceUnavailable"] as const;
export function validateNativeExperimentView(v: unknown): NativeExperimentView {
  const r = object(v, ["version", "revision", "prepare", "experimentId", "phase", "running", "ownerRetained", "stopRequested", "activeCommandId", "positiveCommandId", "restrictedCommandId", "persistencePending", "issue", "evidence", "executionAvailable"]);
  if (r.version !== 1 || !positive(r.revision) || !experimentUuid(r.experimentId) || !livePhases.includes(r.phase as NativeExperimentView["phase"])
    || ![r.running, r.ownerRetained, r.stopRequested, r.persistencePending].every(bool) || r.executionAvailable !== false
    || r.issue !== null && !issues.includes(r.issue as NonNullable<NativeExperimentView["issue"]>)
    || [r.activeCommandId, r.positiveCommandId, r.restrictedCommandId].some(id => id !== null && !experimentUuid(id))) throw invalid();
  const prepare = validatePrepareRequest(r.prepare), evidence = validateExperimentEvidence(r.evidence);
  const result = {
    version: 1, revision: r.revision, prepare, experimentId: r.experimentId, phase: r.phase,
    running: r.running, ownerRetained: r.ownerRetained, stopRequested: r.stopRequested,
    activeCommandId: r.activeCommandId, positiveCommandId: r.positiveCommandId,
    restrictedCommandId: r.restrictedCommandId, persistencePending: r.persistencePending,
    issue: r.issue, evidence, executionAvailable: false,
  } as NativeExperimentView;
  if (result.running !== (result.activeCommandId !== null) || result.restrictedCommandId && !result.positiveCommandId) throw invalid();
  const ids = [prepare.commandId, result.positiveCommandId, result.restrictedCommandId].filter(id => id !== null);
  if (new Set(ids).size !== ids.length || result.activeCommandId !== null && !ids.includes(result.activeCommandId)) throw invalid();
  if (["checking", "preparing", "positiveRunning", "restrictedRunning"].includes(result.phase) !== result.running) throw invalid();
  if (["prepared", "positiveObserved", "restrictedObserved"].includes(result.phase) && (!result.ownerRetained || result.persistencePending || result.evidence.intent?.revision !== 1 || result.evidence.intent.phase !== "intent")) throw invalid();
  if (["positiveRunning", "positiveObserved", "restrictedRunning", "restrictedObserved"].includes(result.phase) && (!result.ownerRetained || !result.positiveCommandId)) throw invalid();
  if (["restrictedRunning", "restrictedObserved"].includes(result.phase) && !result.restrictedCommandId) throw invalid();
  if (["positiveObserved", "restrictedRunning", "restrictedObserved"].includes(result.phase) && (result.evidence.positive?.revision !== 2 || result.evidence.positive.phase !== "observed")) throw invalid();
  if (result.phase === "restrictedObserved" && (result.evidence.restricted?.revision !== 2 || result.evidence.restricted.phase !== "observed")) throw invalid();
  if (result.phase === "historyOnly" && result.ownerRetained) throw invalid();
  if (["checking", "preparing", "prepared", "positiveRunning", "positiveObserved"].includes(result.phase) && result.restrictedCommandId) throw invalid();
  if (["checking", "preparing", "prepared"].includes(result.phase) && result.positiveCommandId) throw invalid();
  return result;
}
export function retainNativeExperimentView(previous: NativeExperimentView | null, next: NativeExperimentView): NativeExperimentView {
  if (!previous) return next;
  if (previous.experimentId !== next.experimentId || !same(previous.prepare, next.prepare)) throw invalid();
  if (next.revision < previous.revision) throw invalid();
  if (next.revision === previous.revision) {
    // Native status overlays sticky cancellation without a new control revision.
    // Only this conservative false-to-true field change is valid.
    if (!previous.stopRequested && next.stopRequested && same({ ...previous, stopRequested: true }, next)) return next;
    if (!same(previous, next)) throw invalid(); return previous;
  }
  const progress = ["checking", "preparing", "prepared", "positiveRunning", "positiveObserved", "restrictedRunning", "restrictedObserved"];
  if (progress.includes(previous.phase) && progress.includes(next.phase) && progress.indexOf(next.phase) < progress.indexOf(previous.phase)) throw invalid();
  for (const key of ["positiveCommandId", "restrictedCommandId"] as const) if (previous[key] && previous[key] !== next[key]) throw invalid();
  if (previous.stopRequested && !next.stopRequested || previous.phase === "historyOnly" && next.phase !== "historyOnly"
    || ["stopped", "preflightUnavailable", "reservationUncertain", "reconciliationRequired"].includes(previous.phase) && ![previous.phase, "historyOnly"].includes(next.phase)) throw invalid();
  if (previous.ownerRetained && !next.ownerRetained && next.phase !== "historyOnly") throw invalid();
  retainExperimentEvidence(previous.evidence, next.evidence); return next;
}
export function validateNativeExperimentHistory(v: unknown, previous: NativeExperimentHistory | null = null): NativeExperimentHistory {
  const r = object(v, ["version", "readCore", "readGeneration", "experimentId", "volumeId", "workspaceId", "originatingCore", "originatingGeneration", "evidence", "readOnly", "executionAvailable"]);
  if (r.version !== 1 || !experimentUuid(r.readCore) || !positive(r.readGeneration) || r.readOnly !== true || r.executionAvailable !== false) throw invalid();
  const evidence = validateExperimentEvidence(r.evidence);
  const identities = [r.experimentId, r.volumeId, r.workspaceId, r.originatingCore];
  if (r.experimentId === null) {
    if (identities.some(id => id !== null) || r.originatingGeneration !== null || evidenceSlots.some(key => evidence[key] !== null)) throw invalid();
  } else if (!identities.every(experimentUuid) || !positive(r.originatingGeneration) || !evidence.reservation || new Set(identities.slice(0, 3)).size !== 3) throw invalid();
  const result = {
    version: 1, readCore: r.readCore, readGeneration: r.readGeneration,
    experimentId: r.experimentId, volumeId: r.volumeId, workspaceId: r.workspaceId,
    originatingCore: r.originatingCore, originatingGeneration: r.originatingGeneration,
    evidence, readOnly: true, executionAvailable: false,
  } as NativeExperimentHistory;
  if (previous) {
    if (result.readGeneration < previous.readGeneration || result.readGeneration === previous.readGeneration && result.readCore !== previous.readCore) throw invalid();
    if (previous.experimentId !== null && ["experimentId", "volumeId", "workspaceId", "originatingCore", "originatingGeneration"].some(key => previous[key as keyof NativeExperimentHistory] !== result[key as keyof NativeExperimentHistory])) throw invalid();
    retainExperimentEvidence(previous.evidence, result.evidence);
  }
  return result;
}
