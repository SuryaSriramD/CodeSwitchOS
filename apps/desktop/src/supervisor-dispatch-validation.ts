import type {
  InboxRecipient, PrepareSupervisorRequest, SupervisorConfirmationInput,
  SupervisorDispatchView, SupervisorReviewCursor, SupervisorReviewSelectionPage,
  SupervisorReviewSelectionRequest, SupervisorTurnView,
} from "@codeswitchos/shared";

const invalid = () => new Error("Supervisor response could not be verified. Keep the original request and recover its status.");
function require(value: unknown): asserts value { if (!value) throw invalid(); }
function object(value: unknown, keys: string[]): Record<string, unknown> {
  require(value && typeof value === "object" && !Array.isArray(value));
  const row = value as Record<string, unknown>;
  require(Object.keys(row).length === keys.length && keys.every(key => Object.hasOwn(row, key)));
  return row;
}
const uint = (v: unknown, min = 0): v is number => typeof v === "number" && Number.isSafeInteger(v) && v >= min;
const uuid = (v: unknown): v is string => typeof v === "string" && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const hash = (v: unknown): v is string => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
const text = (v: unknown, max: number, empty = false): v is string => typeof v === "string" && (empty || v.length > 0) && v.length <= max && !v.includes("\0") && new TextEncoder().encode(v).length <= max;
const command = (v: unknown): v is string => typeof v === "string" && /^[A-Za-z0-9_.:-]{1,128}$/.test(v);
const boolean = (v: unknown) => typeof v === "boolean";
const nullableError = (v: unknown) => v === null || text(v, 65536);
const timestamp = (v: unknown) => text(v, 64) && Number.isFinite(Date.parse(v));
export function sameSupervisorValue(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) || Array.isArray(b)) return Array.isArray(a) && Array.isArray(b)
    && a.length === b.length && a.every((v, i) => sameSupervisorValue(v, b[i]));
  const left = a as Record<string, unknown>, right = b as Record<string, unknown>;
  return Object.keys(left).length === Object.keys(right).length
    && Object.keys(left).every(k => Object.hasOwn(right, k) && sameSupervisorValue(left[k], right[k]));
}
function purpose(value: unknown) {
  const p = value as Record<string, unknown>;
  if (p?.type === "planning") {
    object(p, ["type", "expectedObjectiveRevision", "expectedDraftRevision"]);
    require(uint(p.expectedObjectiveRevision, 1) && uint(p.expectedDraftRevision));
  } else {
    object(p, ["type", "triggerId", "expectedDecisionRevision"]);
    require(p.type === "review" && text(p.triggerId, 256) && uint(p.expectedDecisionRevision));
  }
}
function selection(value: unknown) {
  const s = object(value, ["expectedProjectId", "expectedSelectionRevision", "expectedTeamId"]);
  require(uuid(s.expectedProjectId) && uuid(s.expectedTeamId) && uint(s.expectedSelectionRevision, 1));
}
export function validateSupervisorRequest(value: unknown): PrepareSupervisorRequest {
  const r = object(value, ["commandId", "selection", "expectedTeamRevision", "purpose"]);
  require(command(r.commandId) && uint(r.expectedTeamRevision, 1));
  selection(r.selection); purpose(r.purpose);
  return value as PrepareSupervisorRequest;
}
export function validateSupervisorConfirmation(value: unknown): SupervisorConfirmationInput {
  const c = object(value, ["requestId", "commandId", "reviewDigest", "acknowledgeChargeExposure"]);
  require(uuid(c.requestId) && command(c.commandId) && hash(c.reviewDigest) && boolean(c.acknowledgeChargeExposure));
  return value as SupervisorConfirmationInput;
}
export function validateSupervisorDispatch(value: unknown, expected?: PrepareSupervisorRequest): SupervisorDispatchView {
  const v = object(value, ["requestId", "request", "phase", "stopRequested", "live", "error"]);
  require(uuid(v.requestId) && boolean(v.stopRequested) && boolean(v.live) && nullableError(v.error));
  require(["eligibilityBlocked", "queued", "preparing", "retained", "reconciliationRequired"].includes(String(v.phase)));
  validateSupervisorRequest(v.request);
  require(!expected || sameSupervisorValue(expected, v.request));
  require(v.phase !== "eligibilityBlocked" || v.live === false);
  return value as SupervisorDispatchView;
}
export function validateSupervisorTurn(value: unknown): SupervisorTurnView {
  const v = object(value, ["request", "phase", "reviewDigest", "frameDigest", "inputPreview", "inputBytes", "inputRedacted", "chargeExposure", "expiresAtMs", "live", "stopRequested", "confirmAvailable", "confirmation", "confirmationAcknowledged", "error", "persistencePending", "quiescenceVerified"]);
  const r = object(v.request, ["requestId", "projectId", "teamId", "supervisorId", "runId", "actionId", "dispatchId", "runnerInstance", "runGeneration", "profileId", "purpose", "contextHash", "executionAvailable"]);
  for (const k of ["requestId", "projectId", "teamId", "supervisorId", "runId", "actionId", "dispatchId", "runnerInstance", "profileId"]) require(uuid(r[k]));
  require(uint(r.runGeneration, 1) && hash(r.contextHash) && r.executionAvailable === false);
  purpose(r.purpose);
  require(["waitingConfirmation", "confirming", "running", "resultPending", "reconciliationRequired"].includes(String(v.phase)));
  require(["subscriptionOnly", "unknown", "metered"].includes(String(v.chargeExposure)));
  for (const k of ["inputRedacted", "live", "stopRequested", "confirmAvailable", "confirmationAcknowledged", "persistencePending"]) require(boolean(v[k]));
  require(uint(v.expiresAtMs) && uint(v.inputBytes) && v.inputBytes <= 65536 && text(v.inputPreview, 262144, true) && nullableError(v.error) && v.quiescenceVerified === false);
  const setupFailure = v.phase === "reconciliationRequired" && v.reviewDigest === "" && v.frameDigest === "";
  require(setupFailure ? v.inputBytes === 0 && v.inputPreview === "" && v.expiresAtMs === 0 && v.confirmation === null && v.confirmationAcknowledged === false && v.confirmAvailable === false : hash(v.reviewDigest) && hash(v.frameDigest));
  if (v.confirmation !== null) {
    const c = validateSupervisorConfirmation(v.confirmation);
    require(c.requestId === r.requestId && c.reviewDigest === v.reviewDigest);
  }
  require(!v.confirmationAcknowledged || v.confirmation !== null);
  require(!v.confirmAvailable || (v.phase === "waitingConfirmation" && !v.stopRequested && v.live && v.confirmation === null && !v.persistencePending && v.chargeExposure !== "metered"));
  return value as SupervisorTurnView;
}
export function validateSupervisorRequests(value: unknown): SupervisorDispatchView[] {
  require(Array.isArray(value) && value.length <= 64);
  const rows = value.map(v => validateSupervisorDispatch(v));
  require(new Set(rows.map(v => v.request.commandId)).size === rows.length && new Set(rows.map(v => v.requestId)).size === rows.length);
  return rows;
}
export function validateSupervisorTurns(value: unknown): SupervisorTurnView[] {
  require(Array.isArray(value) && value.length <= 64);
  const rows = value.map(v => validateSupervisorTurn(v));
  require(new Set(rows.map(v => v.request.requestId)).size === rows.length);
  return rows;
}
function cursor(value: unknown): SupervisorReviewCursor {
  const c = object(value, ["coreInstance", "coreGeneration", "selectionRevision", "teamRevision", "triggerRevision", "decisionRevision", "registeredThrough", "after"]);
  require(uuid(c.coreInstance));
  for (const k of ["coreGeneration", "selectionRevision", "teamRevision", "registeredThrough", "after"]) require(uint(c[k], 1));
  require(uint(c.triggerRevision) && uint(c.decisionRevision) && (c.after as number) < (c.registeredThrough as number));
  return value as SupervisorReviewCursor;
}
export function validateSupervisorSelectionPage(value: unknown, expected: SupervisorReviewSelectionRequest, recipient: InboxRecipient): SupervisorReviewSelectionPage {
  const v = object(value, ["request", "recipient", "triggerProgress", "decisionProgress", "entries", "nextCursor", "coverage", "readOnly", "executionAvailable"]);
  require(sameSupervisorValue(v.request, expected) && sameSupervisorValue(v.recipient, recipient) && v.readOnly === true && v.executionAvailable === false && text(v.coverage, 8192));
  selection(expected.selection);
  require(uint(expected.expectedTeamRevision, 1) && uint(expected.limit, 1) && expected.limit <= 16);
  const p = object(v.triggerProgress, ["revision", "scannedThrough", "observedQueueBound", "triggerCount", "hasMore"]);
  const d = object(v.decisionProgress, ["revision", "decidedThrough", "observedQueueBound", "hasMore"]);
  for (const k of ["revision", "scannedThrough", "observedQueueBound", "triggerCount"]) require(uint(p[k]));
  for (const k of ["revision", "decidedThrough", "observedQueueBound"]) require(uint(d[k]));
  require(boolean(p.hasMore) && boolean(d.hasMore) && (p.scannedThrough as number) <= (p.observedQueueBound as number) && (p.triggerCount as number) <= (p.scannedThrough as number) && (d.decidedThrough as number) <= (d.observedQueueBound as number));
  if (expected.cursor) {
    const c = cursor(expected.cursor);
    require(c.selectionRevision === expected.selection.expectedSelectionRevision && c.teamRevision === expected.expectedTeamRevision && c.triggerRevision === p.revision && c.decisionRevision === d.revision && c.registeredThrough === p.triggerCount);
  }
  require(Array.isArray(v.entries) && v.entries.length <= expected.limit);
  const after = expected.cursor?.after ?? 0;
  const entries = v.entries as SupervisorReviewSelectionPage["entries"];
  require(entries.length === Math.min(expected.limit, (p.triggerCount as number) - after));
  for (const [index, entry] of entries.entries()) {
    const e = object(entry, ["triggerId", "ordinal", "sourceTeamRevision", "sourceCoreInstance", "sourceCoreGeneration", "recordedAt", "evidence", "unresolvedSequences", "latestAttempt"]);
    require(text(e.triggerId, 256) && e.ordinal === after + index + 1 && uint(e.sourceTeamRevision, 1) && uuid(e.sourceCoreInstance) && uint(e.sourceCoreGeneration, 1) && timestamp(e.recordedAt));
    require(Array.isArray(e.evidence) && e.evidence.length > 0 && e.evidence.length <= 16 && Array.isArray(e.unresolvedSequences));
    let prior = 0;
    for (const item of entry.evidence) {
      object(item, ["sequence", "updateId", "source", "reason"]);
      require(uint(item.sequence, prior + 1) && text(item.updateId, 512) && ["workerInputRequestedObserved", "runtimeBlockerObserved", "approvalBlockedObserved", "turnCompletionReported", "processEndedObserved", "requiredInputSelectedObserved", "selectedProducerSupersededObserved", "dependencySelectionReaffirmedObserved", "requiredInputWithdrawnObserved", "requiredInputInvalidatedObserved", "checkCommandExitZeroObserved", "checkCommandFailedObserved", "checkCommandInterruptedObserved", "checkCommandUnknownObserved"].includes(item.reason));
      prior = item.sequence;
      const s = object(item.source, ["projectionKey", "commandId", "revision", "eventId", "eventSequence", "eventKind", "recordedAt", "eventDigest", "projectionDigest"]);
      require(text(s.projectionKey, 512) && text(s.commandId, 256) && uint(s.revision, 1) && uuid(s.eventId) && uint(s.eventSequence, 1) && text(s.eventKind, 128) && timestamp(s.recordedAt) && hash(s.eventDigest) && hash(s.projectionDigest));
      if (item.reason === "workerInputRequestedObserved") require(s.eventKind === "nativeDispatchObserved");
      if (["requiredInputSelectedObserved", "selectedProducerSupersededObserved", "dependencySelectionReaffirmedObserved", "requiredInputWithdrawnObserved", "requiredInputInvalidatedObserved"].includes(item.reason)) require(s.eventKind === "artifactDependencyChanged");
      if (["checkCommandExitZeroObserved", "checkCommandFailedObserved", "checkCommandInterruptedObserved", "checkCommandUnknownObserved"].includes(item.reason)) require(s.eventKind === "integrationCheckProgress" && (s.projectionKey as string).startsWith("integration.check.batch.v1.") && (s.commandId as string).startsWith("integration-check:"));
    }
    require(entry.unresolvedSequences.every((n, i, a) => uint(n, 1) && (i === 0 || a[i - 1] < n) && entry.evidence.some(e => e.sequence === n)));
    if (entry.latestAttempt !== null) {
      const a = object(entry.latestAttempt, ["attempt", "admissionCommandId", "dispatchId"]);
      require(uint(a.attempt, 1) && text(a.admissionCommandId, 256) && uuid(a.dispatchId));
    }
  }
  require(new Set(entries.map(e => e.triggerId)).size === entries.length);
  const end = after + entries.length;
  require((end < (p.triggerCount as number)) === (v.nextCursor !== null));
  if (v.nextCursor !== null) {
    const c = cursor(v.nextCursor);
    require(c.after === end && c.selectionRevision === expected.selection.expectedSelectionRevision && c.teamRevision === expected.expectedTeamRevision && c.triggerRevision === p.revision && c.decisionRevision === d.revision && c.registeredThrough === p.triggerCount);
    require(!expected.cursor || c.coreInstance === expected.cursor.coreInstance && c.coreGeneration === expected.cursor.coreGeneration);
  }
  return value as SupervisorReviewSelectionPage;
}

const dispatchOrder = { eligibilityBlocked: 0, queued: 1, preparing: 2, retained: 3, reconciliationRequired: 4 };
const turnOrder = { waitingConfirmation: 0, confirming: 1, running: 2, resultPending: 3, reconciliationRequired: 4 };
/** Phase order and sticky native facts only; no invented revision or missing-row settlement. */
export function mergeSupervisorDispatch(previous: SupervisorDispatchView | null, incoming: SupervisorDispatchView): SupervisorDispatchView {
  if (!previous) return incoming;
  require(previous.requestId === incoming.requestId && sameSupervisorValue(previous.request, incoming.request));
  require((previous.phase === "eligibilityBlocked") === (incoming.phase === "eligibilityBlocked"));
  const next = dispatchOrder[incoming.phase] >= dispatchOrder[previous.phase] ? incoming : previous;
  return { ...next, stopRequested: previous.stopRequested || incoming.stopRequested };
}
export function mergeSupervisorTurn(previous: SupervisorTurnView | null, incoming: SupervisorTurnView): SupervisorTurnView {
  if (!previous) return incoming;
  require(sameSupervisorValue(previous.request, incoming.request));
  for (const key of ["reviewDigest", "frameDigest", "inputPreview", "inputBytes", "inputRedacted", "chargeExposure", "expiresAtMs"] as const) require(previous[key] === incoming[key]);
  require(!previous.confirmation || !incoming.confirmation || sameSupervisorValue(previous.confirmation, incoming.confirmation));
  const next = turnOrder[incoming.phase] >= turnOrder[previous.phase] ? incoming : previous;
  const confirmation = previous.confirmation ?? incoming.confirmation;
  const stopRequested = previous.stopRequested || incoming.stopRequested;
  return {
    ...next, confirmation, stopRequested,
    confirmationAcknowledged: previous.confirmationAcknowledged || incoming.confirmationAcknowledged,
    confirmAvailable: next.confirmAvailable && !confirmation && !stopRequested
  };
}
