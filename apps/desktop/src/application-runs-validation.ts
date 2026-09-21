import type {
  ApplicationReviewReceipt, ApplicationRunHistory,
  ApplicationRunHistorySummary, ApplicationRunStepsSummary, ApplicationRunReadView,
  ApplicationRunReadResult, ApplicationRunPinnedRequest, ApplicationRunStepsRequest,
  ApplicationRunStepPage, ApplicationRunStep, ApplicationRunClaim, ApplicationRunObservation,
  ApplicationRunIdentity, ApplicationRunDirectoryObservation, ApplicationRunClassificationPage,
  ApplicationRunClassificationPageRequest, ApplicationRunClassificationSummary,
  ReviewReadRequest, ReviewAccessibleXattrs, ReviewFileObservation, IntegrationFileFingerprint,
} from "@codeswitchos/shared";
import {
  reviewRequest, validateReviewReceipt, validateReviewRead, validateClassificationPage, sameReview,
} from "./application-reviews-validation";

const maxSteps = 13_000_000;
const fail = (): never => { throw new Error("Application history reply is unavailable or could not be verified. Recover the original read."); };
const require = (condition: unknown): void => { if (!condition) fail(); };
const object = (value: unknown, fields: string): Record<string, unknown> => {
  if (!value || typeof value !== "object" || Array.isArray(value)) return fail();
  const result = value as Record<string, unknown>, keys = fields.split(" ");
  require(Object.keys(result).length === keys.length && keys.every(k => Object.hasOwn(result, k)));
  return result;
};
const integer = (value: unknown, max = Number.MAX_SAFE_INTEGER, min = 0): number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max ? value : fail();
const bool = (value: unknown): boolean => typeof value === "boolean" ? value : fail();
const inert = (value: unknown): false => value === false ? false : fail();
const text = (value: unknown, max: number): string => typeof value === "string" && value.length <= max
  && new TextEncoder().encode(value).length <= max && !/[\ud800-\udfff]/u.test(value) ? value : fail();
const uuid = (value: unknown): string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000" ? value : fail();
const hex = (value: unknown, size = 64): string => typeof value === "string" && value.length === size && /^[0-9a-f]+$/.test(value) ? value : fail();
const one = <T extends string>(value: unknown, values: readonly T[]): T =>
  typeof value === "string" && values.includes(value as T) ? value as T : fail();
const nullable = <T>(value: unknown, read: (v: unknown) => T): T | null => value === null ? null : read(value);
const list = <T>(value: unknown, max: number, read: (v: unknown) => T): T[] =>
  Array.isArray(value) && value.length <= max ? value.map(read) : fail();
export const sameRun = sameReview;

function history(value: unknown, receipt: ApplicationReviewReceipt): ApplicationRunHistory {
  const v = object(value, "request manifestDigest operationId revision claimCount observationCount source outcome writerReconciliationRequired stopRequested canResume productionAuthorized");
  const source = object(v.source, "commandId eventId eventSequence revision");
  const result: ApplicationRunHistory = {
    request: reviewRequest(v.request), manifestDigest: hex(v.manifestDigest), operationId: uuid(v.operationId),
    revision: integer(v.revision, 1 + 2 * maxSteps, 1), claimCount: integer(v.claimCount, maxSteps),
    observationCount: integer(v.observationCount, maxSteps),
    source: {
      commandId: text(source.commandId, 128), eventId: uuid(source.eventId),
      eventSequence: integer(source.eventSequence, Number.MAX_SAFE_INTEGER, 1), revision: integer(source.revision, 1 + 2 * maxSteps, 1)
    },
    outcome: nullable(v.outcome, x => one(x, ["primitiveComplete", "reconciliationRequired", "stopped"])),
    writerReconciliationRequired: bool(v.writerReconciliationRequired), stopRequested: bool(v.stopRequested),
    canResume: inert(v.canResume), productionAuthorized: inert(v.productionAuthorized),
  };
  require(receipt.phase === "ready" && sameReview(result.request, receipt.request) && result.manifestDigest === receipt.manifestDigest);
  require(result.observationCount <= result.claimCount && result.claimCount - result.observationCount <= 1
    && result.revision === 1 + result.claimCount + result.observationCount && result.source.revision === result.revision);
  require(result.source.commandId === `application-journal:${result.request.commandId}:${String(result.revision).padStart(9, "0")}`);
  return result;
}
export function validateRunHistory(value: unknown, expected: ReviewReadRequest): ApplicationRunHistorySummary {
  const v = object(value, "receipt history historyReadId completedAtUnixMs nonAtomic");
  const receipt = validateReviewReceipt(v.receipt, expected.request);
  require(v.nonAtomic === true && uuid(v.historyReadId) === expected.readId);
  return {
    receipt, history: nullable(v.history, h => history(h, receipt)), historyReadId: expected.readId,
    completedAtUnixMs: integer(v.completedAtUnixMs), nonAtomic: true
  };
}
function stepsSummary(value: unknown, expected: ApplicationRunStepsRequest, saved: ApplicationRunHistorySummary): ApplicationRunStepsSummary {
  const v = object(value, "historyReadId headRevision after claimedSteps entryCount nextAfter completedAtUnixMs canResume");
  const h = saved.history ?? fail();
  const after = integer(v.after, h.claimCount), end = Math.min(after + 128, h.claimCount);
  const result: ApplicationRunStepsSummary = {
    historyReadId: uuid(v.historyReadId), headRevision: integer(v.headRevision, 1 + maxSteps * 2, 1), after,
    claimedSteps: integer(v.claimedSteps, maxSteps), entryCount: integer(v.entryCount, 128),
    nextAfter: nullable(v.nextAfter, n => integer(n, maxSteps)), completedAtUnixMs: integer(v.completedAtUnixMs), canResume: inert(v.canResume),
  };
  require(result.historyReadId === expected.historyReadId && result.historyReadId === saved.historyReadId
    && result.headRevision === h.revision && after === expected.after && result.claimedSteps === h.claimCount
    && result.entryCount === end - after && result.nextAfter === (end < h.claimCount ? end : null));
  return result;
}
export function validateRunRead(
  value: unknown, expected: ReviewReadRequest | ApplicationRunPinnedRequest | ApplicationRunStepsRequest,
  kind: ApplicationRunReadView["kind"], saved?: ApplicationRunHistorySummary,
): ApplicationRunReadView {
  const v = object(value, "request readId kind revision phase inFlight stopRequested result errorCode applicationAvailable");
  require(sameReview(reviewRequest(v.request), expected.request) && uuid(v.readId) === expected.readId && v.kind === kind);
  let result: ApplicationRunReadResult | null = null;
  if (kind !== "runHistory") {
    require(saved?.history && sameReview(saved.receipt.request, expected.request)
      && "historyReadId" in expected && expected.historyReadId === saved.historyReadId);
  }
  if (v.result !== null) {
    const payload = object(v.result, kind === "runInspect" ? "kind historyReadId inspection" : "kind summary");
    require(payload.kind === kind);
    if (kind === "runHistory") result = { kind, summary: validateRunHistory(payload.summary, expected) };
    else if (kind === "runSteps") {
      require("after" in expected);
      result = { kind, summary: stepsSummary(payload.summary, expected as ApplicationRunStepsRequest, saved ?? fail()) };
    } else if (kind === "runInspect") {
      require(payload.historyReadId === saved?.historyReadId);
      const parsed = validateReviewRead({ ...v, kind: "inspect", result: { kind: "inspect", inspection: payload.inspection } }, expected, "inspect", saved?.history?.manifestDigest);
      require(parsed.result?.kind === "inspect");
      if (parsed.result?.kind !== "inspect") return fail();
      require(sameReview(parsed.result.inspection.receipt, saved?.receipt));
      result = { kind, historyReadId: saved!.historyReadId, inspection: parsed.result.inspection };
    } else {
      const summary = object(payload.summary, "request readId manifestDigest completedAtUnixMs totalEntries counts gitUnchanged canResume provesEffectExecution applicationAvailable historyReadId");
      require(summary.historyReadId === saved?.historyReadId);
      const { historyReadId: ignored, ...oldShape } = summary;
      void ignored;
      const parsed = validateReviewRead({ ...v, kind: "classify", result: { kind: "classify", summary: oldShape } }, expected, "classify", saved?.history?.manifestDigest);
      if (parsed.result?.kind !== "classify") return fail();
      require(parsed.result.summary.totalEntries === saved?.receipt.changeCount);
      result = { kind, summary: { ...parsed.result.summary, historyReadId: saved!.historyReadId } };
    }
  }
  const parsed: ApplicationRunReadView = {
    request: expected.request, readId: expected.readId, kind, revision: integer(v.revision, Number.MAX_SAFE_INTEGER, 1),
    phase: one(v.phase, ["running", "complete", "stopped", "failed"]), inFlight: bool(v.inFlight), stopRequested: bool(v.stopRequested),
    result, errorCode: nullable(v.errorCode, e => one(e, ["unavailable"])), applicationAvailable: inert(v.applicationAvailable),
  };
  require(parsed.inFlight === (parsed.phase === "running") && (parsed.result !== null) === (parsed.phase === "complete"));
  require((parsed.phase === "failed" || parsed.phase === "stopped") === (parsed.errorCode === "unavailable"));
  if (parsed.phase === "stopped") require(parsed.stopRequested);
  return parsed;
}
export function acceptRunRead(previous: ApplicationRunReadView | null, next: ApplicationRunReadView): ApplicationRunReadView {
  if (!previous) return next;
  require(sameReview(previous.request, next.request) && previous.readId === next.readId && previous.kind === next.kind);
  if (next.revision < previous.revision) return previous;
  require(next.revision !== previous.revision || sameReview(previous, next));
  require(!previous.stopRequested || next.stopRequested);
  require(previous.inFlight || !next.inFlight);
  require(!previous.result || sameReview(previous.result, next.result));
  return next;
}
function identity(value: unknown): ApplicationRunIdentity {
  const v = object(value, "device inode");
  const decimal = (v: unknown): string => {
    if (typeof v !== "string" || !/^(0|[1-9][0-9]{0,19})$/.test(v) || BigInt(v) > 18_446_744_073_709_551_615n) return fail();
    return v;
  };
  return { device: decimal(v.device), inode: decimal(v.inode) };
}
function xattrs(value: unknown): ReviewAccessibleXattrs {
  const v = object(value, "version count nameBytes valueBytes encodedBytes sha256"); require(v.version === 1);
  const result: ReviewAccessibleXattrs = {
    version: 1, count: integer(v.count, 64), nameBytes: integer(v.nameBytes, 8128),
    valueBytes: integer(v.valueBytes, 4_194_304), encodedBytes: integer(v.encodedBytes, 4_203_115), sha256: hex(v.sha256)
  };
  require(result.nameBytes >= result.count && result.nameBytes <= result.count * 127 && result.valueBytes <= result.count * 1_048_576
    && result.encodedBytes === "candidateApplicationAccessibleXattrsV1\0".length + 4 + result.count * 10 + result.nameBytes + result.valueBytes);
  return result;
}
function fingerprint(value: unknown): IntegrationFileFingerprint {
  const v = object(value, "gitObjectId contentHash bytes executable");
  return { gitObjectId: hex(v.gitObjectId, 40), contentHash: hex(v.contentHash), bytes: integer(v.bytes, 33_554_432), executable: bool(v.executable) };
}
function file(value: unknown): ReviewFileObservation {
  const v = object(value, "callerAccessibleXattrs identity fingerprint mode uid gid");
  return {
    callerAccessibleXattrs: xattrs(v.callerAccessibleXattrs), identity: identity(v.identity), fingerprint: fingerprint(v.fingerprint),
    mode: integer(v.mode, 0o7777), uid: integer(v.uid, 0xffffffff), gid: integer(v.gid, 0xffffffff)
  };
}
function directory(value: unknown): ApplicationRunDirectoryObservation {
  const v = object(value, "identity mode uid gid callerAccessibleXattrs");
  return {
    identity: identity(v.identity), mode: integer(v.mode, 0o7777), uid: integer(v.uid, 0xffffffff),
    gid: integer(v.gid, 0xffffffff), callerAccessibleXattrs: xattrs(v.callerAccessibleXattrs)
  };
}
function path(value: unknown): string {
  const result = text(value, 4096), parts = result.split("/");
  require(result.length > 0 && parts.length <= 128 && !/[\\:\p{Cc}\u2000-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(result));
  require(parts.every(p => p !== "" && p !== "." && p !== ".." && p.replace(/[ .]+$/g, "").toLowerCase() !== ".git"));
  return result;
}
function claim(value: unknown, saved: ApplicationRunHistory, sequence: number): ApplicationRunClaim {
  const v = object(value, "operationId manifestDigest sequence changeIndex kind path retainedName parent original staged after installedMode");
  const mode = nullable(v.installedMode, n => integer(n, 0o777));
  const result: ApplicationRunClaim = {
    operationId: uuid(v.operationId), manifestDigest: hex(v.manifestDigest), sequence: integer(v.sequence, maxSteps - 1),
    changeIndex: integer(v.changeIndex, 99_999), kind: one(v.kind, ["createParent", "stageFile", "add", "exchange", "displace"]),
    path: path(v.path), retainedName: nullable(v.retainedName, path), parent: identity(v.parent),
    original: nullable(v.original, file), staged: nullable(v.staged, file), after: nullable(v.after, fingerprint), installedMode: mode,
  };
  require(result.operationId === saved.operationId && result.manifestDigest === saved.manifestDigest && result.sequence === sequence);
  return result;
}
function observation(value: unknown, saved: ApplicationRunHistory, sequence: number): ApplicationRunObservation {
  const v = object(value, "claim entered namespaceReturnedSuccess completed callbackReturnedSuccess duplicateTokenAttempt openedDirectory openedDirectoryMetadata directoryCreationIdentityProven targetSampled retainedSampled target retained failure");
  const result: ApplicationRunObservation = {
    claim: claim(v.claim, saved, sequence), entered: bool(v.entered), namespaceReturnedSuccess: nullable(v.namespaceReturnedSuccess, bool),
    completed: bool(v.completed), callbackReturnedSuccess: bool(v.callbackReturnedSuccess), duplicateTokenAttempt: bool(v.duplicateTokenAttempt),
    openedDirectory: nullable(v.openedDirectory, identity), openedDirectoryMetadata: nullable(v.openedDirectoryMetadata, directory),
    directoryCreationIdentityProven: inert(v.directoryCreationIdentityProven), targetSampled: bool(v.targetSampled), retainedSampled: bool(v.retainedSampled),
    target: nullable(v.target, file), retained: nullable(v.retained, file), failure: nullable(v.failure, x => text(x, 4096)),
  };
  if (result.openedDirectoryMetadata) require(sameReview(result.openedDirectoryMetadata.identity, result.openedDirectory));
  return result;
}
export function validateRunStepPage(value: unknown, expected: ApplicationRunStepsRequest, saved: ApplicationRunHistorySummary, summary: ApplicationRunStepsSummary): ApplicationRunStepPage {
  const v = object(value, "request readId historyReadId after headRevision claimedSteps entries nextAfter canResume applicationAvailable");
  const h = saved.history ?? fail();
  require(sameReview(reviewRequest(v.request), expected.request) && uuid(v.readId) === expected.readId
    && uuid(v.historyReadId) === expected.historyReadId && expected.historyReadId === saved.historyReadId
    && v.after === expected.after && v.headRevision === h.revision && v.claimedSteps === h.claimCount && v.nextAfter === summary.nextAfter);
  const entries = list(v.entries, 128, (item): ApplicationRunStep => {
    const row = object(item, "sequence claim observation observationPending issues"), sequence = integer(row.sequence, maxSteps - 1);
    const result: ApplicationRunStep = {
      sequence, claim: nullable(row.claim, c => claim(c, h, sequence)),
      observation: nullable(row.observation, o => observation(o, h, sequence)), observationPending: bool(row.observationPending),
      issues: list(row.issues, 2, e => one(e, ["unverifiableClaim", "unverifiableObservation"]))
    };
    require(result.observationPending === (sequence >= h.observationCount));
    const issues = [...(result.claim ? [] : ["unverifiableClaim"]), ...(!result.observationPending && !result.observation ? ["unverifiableObservation"] : [])];
    require(sameReview(result.issues, issues) && (!result.observationPending || result.observation === null));
    if (result.observation && result.claim) require(sameReview(result.claim, result.observation.claim));
    return result;
  });
  require(entries.length === summary.entryCount && entries.every((row, i) => row.sequence === expected.after + i));
  return {
    ...expected, headRevision: h.revision, claimedSteps: h.claimCount, entries, nextAfter: summary.nextAfter,
    canResume: inert(v.canResume), applicationAvailable: inert(v.applicationAvailable)
  };
}
export function validateRunClassificationPage(value: unknown, expected: ApplicationRunClassificationPageRequest, summary: ApplicationRunClassificationSummary, previousPath?: string): ApplicationRunClassificationPage {
  const v = object(value, "request readId manifestDigest after totalEntries entries nextAfter canResume provesEffectExecution applicationAvailable historyReadId");
  require(v.historyReadId === expected.historyReadId && v.historyReadId === summary.historyReadId);
  const { historyReadId: ignored, ...oldShape } = v; void ignored;
  return { ...validateClassificationPage(oldShape, expected, summary, previousPath), historyReadId: expected.historyReadId };
}
