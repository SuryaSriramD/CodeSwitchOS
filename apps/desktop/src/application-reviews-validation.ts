import type {
  ApplicationReviewRequest, ApplicationReviewReceipt, ReviewOperationView, ReviewLookup,
  ReviewReadRequest, ReviewReadView, ReviewInspection, ReviewOpenSummary, ReviewReadResult,
  ReviewFileObservation, ReviewAccessibleXattrs, ReviewChange, ReviewPage, ReviewPageRequest,
  ReviewClassificationKind, ReviewClassificationSummary, ReviewClassificationPage,
  ReviewClassificationPageRequest, ReviewHistoryRequest, ReviewHistoryPage,
  IntegrationFileFingerprint, IntegrationCandidateReceipt,
} from "@codeswitchos/shared";
import { sameCandidate } from "./integration-candidates-validation";

const fail = (): never => {
  throw new Error("Saved review response is invalid or stale. Recover the original request.");
};
const require = (value: unknown): void => { if (!value) fail(); };
const object = (value: unknown, keys: string): Record<string, unknown> => {
  if (!value || typeof value !== "object" || Array.isArray(value)) return fail();
  const record = value as Record<string, unknown>, expected = keys.split(" ");
  require(Object.keys(record).length === expected.length && expected.every(k => Object.hasOwn(record, k)));
  return record;
};
const integer = (value: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): number =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= min && value <= max ? value : fail();
const boolean = (value: unknown): boolean => typeof value === "boolean" ? value : fail();
const inert = (value: unknown): false => value === false ? false : fail();
const uuid = (value: unknown): string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000" ? value : fail();
const hex = (value: unknown, length = 64): string => typeof value === "string"
  && value.length === length && /^[0-9a-f]+$/.test(value) ? value : fail();
const text = (value: unknown, max: number): string => typeof value === "string" && value.length <= max
  && new TextEncoder().encode(value).length <= max && !/[\ud800-\udfff]/u.test(value) ? value : fail();
const choice = <T extends string>(value: unknown, choices: readonly T[]): T =>
  typeof value === "string" && choices.includes(value as T) ? value as T : fail();
const nullable = <T>(value: unknown, read: (v: unknown) => T): T | null => value === null ? null : read(value);
const list = <T>(value: unknown, max: number, read: (v: unknown) => T): T[] =>
  Array.isArray(value) && value.length <= max ? value.map(read) : fail();
export const sameReview = sameCandidate;
export const classificationKinds: readonly ReviewClassificationKind[] = ["before", "staged", "after", "displaced", "diverged", "unknown"];

export function reviewRequest(value: unknown): ApplicationReviewRequest {
  const v = object(value, "commandId projectId candidateId expectedRevision expectedMergeDigest");
  require(v.expectedRevision === 1);
  return {
    commandId: uuid(v.commandId), projectId: uuid(v.projectId), candidateId: uuid(v.candidateId),
    expectedRevision: 1, expectedMergeDigest: hex(v.expectedMergeDigest),
  };
}
export function newReviewRequest(receipt: IntegrationCandidateReceipt, commandId: string): ApplicationReviewRequest {
  require(receipt.record.outcome === "clean");
  return reviewRequest({ commandId, projectId: receipt.record.request.selection.expectedProjectId,
    candidateId: receipt.record.candidateId, expectedRevision: 1, expectedMergeDigest: receipt.record.mergeDigest });
}
export function validateReviewReceipt(value: unknown, expected?: ApplicationReviewRequest): ApplicationReviewReceipt {
  const v = object(value, "request revision phase manifestDigest changeCount beforeImageBytes beforeXattrBytes source duplicate applicationAvailable");
  const source = object(v.source, "commandId eventId eventSequence revision");
  const request = reviewRequest(v.request), revision = integer(v.revision, 1, 3) as 1 | 2 | 3;
  const result: ApplicationReviewReceipt = {
    request, revision, phase: choice(v.phase, ["intent", "planned", "ready"]),
    manifestDigest: nullable(v.manifestDigest, hex), changeCount: nullable(v.changeCount, n => integer(n, 0, 100_000)),
    beforeImageBytes: nullable(v.beforeImageBytes, n => integer(n, 0, 268_435_456)),
    beforeXattrBytes: nullable(v.beforeXattrBytes, n => integer(n, 0, 67_108_864)),
    source: { commandId: text(source.commandId, 128), eventId: uuid(source.eventId),
      eventSequence: integer(source.eventSequence, 1), revision: integer(source.revision, 1, 3) },
    duplicate: boolean(v.duplicate), applicationAvailable: inert(v.applicationAvailable),
  };
  require(!expected || sameReview(request, expected));
  require(result.phase === ["intent", "planned", "ready"][revision - 1]);
  require(result.source.revision === revision && result.source.commandId === `application-review:${request.commandId}:${revision}`);
  for (const field of [result.manifestDigest, result.changeCount, result.beforeImageBytes, result.beforeXattrBytes]) {
    require((field === null) === (revision === 1));
  }
  return result;
}
export function sameReceipt(a: ApplicationReviewReceipt, b: ApplicationReviewReceipt): boolean {
  return sameReview({ ...a, duplicate: false }, { ...b, duplicate: false });
}
export function acceptNewerReceipt(old: ApplicationReviewReceipt | null, next: ApplicationReviewReceipt | null): ApplicationReviewReceipt | null {
  if (!next) return old;
  if (!old) return next;
  require(sameReview(old.request, next.request));
  if (next.revision < old.revision) return old;
  if (next.revision === old.revision) require(sameReceipt(old, next));
  if (old.manifestDigest !== null) require(next.manifestDigest === old.manifestDigest
    && next.changeCount === old.changeCount && next.beforeImageBytes === old.beforeImageBytes && next.beforeXattrBytes === old.beforeXattrBytes);
  return next;
}
export function validateReviewOperation(value: unknown, expected: ApplicationReviewRequest): ReviewOperationView {
  const v = object(value, "request revision phase inFlight ownerRetained stopRequested retryAvailable receipt errorCode applicationAvailable");
  const result: ReviewOperationView = {
    request: reviewRequest(v.request), revision: integer(v.revision, 1),
    phase: choice(v.phase, ["preparing", "saving", "persistencePending", "ready", "historyOnly", "stopped", "failed"]),
    inFlight: boolean(v.inFlight), ownerRetained: boolean(v.ownerRetained), stopRequested: boolean(v.stopRequested),
    retryAvailable: boolean(v.retryAvailable), receipt: nullable(v.receipt, r => validateReviewReceipt(r, expected)),
    errorCode: nullable(v.errorCode, e => choice(e, ["unavailable", "persistenceUncertain"])),
    applicationAvailable: inert(v.applicationAvailable),
  };
  require(sameReview(result.request, expected));
  const terminal = ["ready", "historyOnly", "stopped", "failed"].includes(result.phase);
  if (terminal) require(!result.inFlight && !result.ownerRetained && !result.retryAvailable);
  else require(result.ownerRetained);
  if (result.phase === "preparing" || result.phase === "saving") require(result.inFlight && !result.retryAvailable);
  if (result.phase === "persistencePending") require(!result.inFlight);
  require(!result.retryAvailable || (result.phase === "persistencePending" && result.ownerRetained && !result.inFlight && !result.stopRequested));
  if (result.phase === "ready") require(result.receipt?.phase === "ready");
  if (result.phase === "historyOnly") require(result.receipt && result.receipt.phase !== "ready");
  return result;
}
export function validateReviewLookup(value: unknown, expected: ApplicationReviewRequest): ReviewLookup {
  const v = object(value, "request attempt operation receipt");
  const result: ReviewLookup = {
    request: reviewRequest(v.request), attempt: choice(v.attempt, ["inFlight", "terminal", "unseen"]),
    operation: nullable(v.operation, o => validateReviewOperation(o, expected)),
    receipt: nullable(v.receipt, r => validateReviewReceipt(r, expected)),
  };
  require(sameReview(result.request, expected));
  if (result.attempt === "unseen") require(result.operation === null);
  if (result.attempt === "inFlight") require(result.operation !== null);
  if (result.operation?.receipt && result.receipt) {
    require(result.receipt.revision >= result.operation.receipt.revision);
    acceptNewerReceipt(result.operation.receipt, result.receipt);
  }
  return result;
}
function inspection(value: unknown, request: ApplicationReviewRequest): ReviewInspection {
  const v = object(value, "receipt blobs plannedStreamsAuthenticated ownerAvailable");
  const result: ReviewInspection = {
    receipt: validateReviewReceipt(v.receipt, request),
    blobs: list(v.blobs, 45, b => {
      const row = object(b, "reference status"), reference = object(row.reference, "hash size");
      return { reference: { hash: hex(reference.hash), size: integer(reference.size, 1, 67_108_864) }, status: choice(row.status, ["verified", "missing"]) };
    }),
    plannedStreamsAuthenticated: boolean(v.plannedStreamsAuthenticated), ownerAvailable: inert(v.ownerAvailable),
  };
  require(result.blobs.length >= 2);
  require(!result.plannedStreamsAuthenticated || result.receipt.phase !== "intent");
  return result;
}
function openSummary(value: unknown, request: ApplicationReviewRequest): ReviewOpenSummary {
  const v = object(value, "receipt currentInputsAvailable ownerAvailable applicationAvailable");
  const result = { receipt: validateReviewReceipt(v.receipt, request), currentInputsAvailable: boolean(v.currentInputsAvailable),
    ownerAvailable: inert(v.ownerAvailable), applicationAvailable: inert(v.applicationAvailable) };
  require(result.receipt.phase === "ready");
  return result;
}
function classification(value: unknown, read: ReviewReadRequest, digest: string): ReviewClassificationSummary {
  const v = object(value, "request readId manifestDigest completedAtUnixMs totalEntries counts gitUnchanged canResume provesEffectExecution applicationAvailable");
  const c = object(v.counts, classificationKinds.join(" "));
  const counts = Object.fromEntries(classificationKinds.map(k => [k, integer(c[k], 0, 100_000)])) as Record<ReviewClassificationKind, number>;
  const result: ReviewClassificationSummary = {
    request: reviewRequest(v.request), readId: uuid(v.readId), manifestDigest: hex(v.manifestDigest),
    completedAtUnixMs: integer(v.completedAtUnixMs), totalEntries: integer(v.totalEntries, 0, 100_000), counts,
    gitUnchanged: boolean(v.gitUnchanged), canResume: inert(v.canResume), provesEffectExecution: inert(v.provesEffectExecution), applicationAvailable: inert(v.applicationAvailable),
  };
  require(sameReview(result.request, read.request) && result.readId === read.readId && result.manifestDigest === digest);
  require(classificationKinds.reduce((sum, k) => sum + counts[k], 0) === result.totalEntries);
  return result;
}
export function validateReviewRead(value: unknown, expected: ReviewReadRequest, kind: ReviewReadView["kind"], manifestDigest?: string): ReviewReadView {
  const v = object(value, "request readId kind revision phase inFlight stopRequested result errorCode applicationAvailable");
  let result: ReviewReadResult | null = null;
  if (v.result !== null) {
    const payload = object(v.result, kind === "inspect" ? "kind inspection" : "kind summary");
    require(payload.kind === kind);
    result = kind === "inspect" ? { kind, inspection: inspection(payload.inspection, expected.request) }
      : kind === "open" ? { kind, summary: openSummary(payload.summary, expected.request) }
        : { kind, summary: classification(payload.summary, expected, manifestDigest ?? fail()) };
  }
  const read: ReviewReadView = {
    request: reviewRequest(v.request), readId: uuid(v.readId), kind: choice(v.kind, ["inspect", "open", "classify"]),
    revision: integer(v.revision, 1), phase: choice(v.phase, ["running", "complete", "stopped", "failed"]),
    inFlight: boolean(v.inFlight), stopRequested: boolean(v.stopRequested), result,
    errorCode: nullable(v.errorCode, e => choice(e, ["unavailable"])), applicationAvailable: inert(v.applicationAvailable),
  };
  require(sameReview(read.request, expected.request) && read.readId === expected.readId && read.kind === kind);
  require(read.inFlight === (read.phase === "running") && (read.result !== null) === (read.phase === "complete"));
  if (manifestDigest && read.result?.kind === "open") require(read.result.summary.receipt.manifestDigest === manifestDigest);
  if (manifestDigest && read.result?.kind === "inspect") require(read.result.inspection.receipt.manifestDigest === manifestDigest);
  return read;
}
function path(value: unknown): string {
  const p = text(value, 4096), parts = p.split("/");
  require(p.length > 0 && parts.length <= 128 && !/[\\:\p{Cc}\u2000-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/u.test(p));
  require(parts.every(s => s !== "" && s !== "." && s !== ".." && s.replace(/[ .]+$/g, "").toLowerCase() !== ".git"));
  return p;
}
function fingerprint(value: unknown): IntegrationFileFingerprint {
  const v = object(value, "gitObjectId contentHash bytes executable");
  return { gitObjectId: hex(v.gitObjectId, 40), contentHash: hex(v.contentHash), bytes: integer(v.bytes, 0, 33_554_432), executable: boolean(v.executable) };
}
function decimal(value: unknown): string {
  if (typeof value !== "string" || !/^(0|[1-9][0-9]{0,19})$/.test(value) || BigInt(value) > 18_446_744_073_709_551_615n) return fail();
  return value;
}
function xattrs(value: unknown): ReviewAccessibleXattrs {
  const v = object(value, "version count nameBytes valueBytes encodedBytes sha256");
  require(v.version === 1);
  const r: ReviewAccessibleXattrs = { version: 1, count: integer(v.count, 0, 64), nameBytes: integer(v.nameBytes, 0, 8128),
    valueBytes: integer(v.valueBytes, 0, 4_194_304), encodedBytes: integer(v.encodedBytes, 0, 4_203_115), sha256: hex(v.sha256) };
  require(r.nameBytes >= r.count && r.nameBytes <= r.count * 127 && r.valueBytes <= r.count * 1_048_576);
  require(r.encodedBytes === "candidateApplicationAccessibleXattrsV1\0".length + 4 + r.count * 10 + r.nameBytes + r.valueBytes);
  return r;
}
function observation(value: unknown): ReviewFileObservation {
  const v = object(value, "callerAccessibleXattrs identity fingerprint mode uid gid"), id = object(v.identity, "device inode");
  const r: ReviewFileObservation = { callerAccessibleXattrs: xattrs(v.callerAccessibleXattrs), identity: { device: decimal(id.device), inode: decimal(id.inode) },
    fingerprint: fingerprint(v.fingerprint), mode: integer(v.mode, 0, 0o777), uid: integer(v.uid, 0, 0xffffffff), gid: integer(v.gid, 0, 0xffffffff) };
  require(((r.mode & 0o111) !== 0) === r.fingerprint.executable);
  return r;
}
function change(value: unknown): ReviewChange {
  const v = object(value, "path before after installedMode originalParentDigest originalParentDepth retainedName");
  const r: ReviewChange = { path: path(v.path), before: nullable(v.before, observation), after: nullable(v.after, fingerprint),
    installedMode: nullable(v.installedMode, n => integer(n, 0, 0o777)), originalParentDigest: hex(v.originalParentDigest),
    originalParentDepth: integer(v.originalParentDepth, 0, 127), retainedName: text(v.retainedName, 63) };
  require(r.before !== null || r.after !== null);
  require(r.originalParentDepth <= r.path.split("/").length - 1);
  require(/^\.codeswitch-application-[0-9a-f]{32}-[0-9]{6}$/.test(r.retainedName));
  const mode = !r.after ? null : !r.before ? (r.after.executable ? 0o755 : 0o644)
    : r.after.executable === r.before.fingerprint.executable ? r.before.mode
      : r.after.executable ? r.before.mode | 0o100 : r.before.mode & ~0o111;
  require(r.installedMode === mode);
  return r;
}
function comparePaths(a: string, b: string): number {
  const left = new TextEncoder().encode(a), right = new TextEncoder().encode(b);
  for (let i = 0; i < Math.min(left.length, right.length); i++) if (left[i] !== right[i]) return left[i] - right[i];
  return left.length - right.length;
}
function pageBounds(after: number, total: number, length: number, next: number | null, paths: string[], previousPath?: string) {
  require(after <= total && after % 128 === 0 && length === Math.min(128, total - after));
  require(next === (after + length < total ? after + length : null));
  for (let i = 0; i < paths.length; i++) {
    const prior = i ? paths[i - 1] : previousPath;
    if (prior !== undefined) require(comparePaths(prior, paths[i]) < 0);
  }
}
export function validateReviewPage(value: unknown, expected: ReviewPageRequest, receipt: ApplicationReviewReceipt, previousPath?: string): ReviewPage {
  const v = object(value, "request manifestDigest after totalChanges changes nextAfter applicationAvailable");
  const r: ReviewPage = { request: reviewRequest(v.request), manifestDigest: hex(v.manifestDigest), after: integer(v.after, 0, 100_000),
    totalChanges: integer(v.totalChanges, 0, 100_000), changes: list(v.changes, 128, change),
    nextAfter: nullable(v.nextAfter, n => integer(n, 1, 100_000)), applicationAvailable: inert(v.applicationAvailable) };
  require(sameReview(r.request, expected.request) && sameReview(r.request, receipt.request));
  require(receipt.phase === "ready" && r.manifestDigest === expected.manifestDigest && r.manifestDigest === receipt.manifestDigest
    && r.after === expected.after && r.totalChanges === receipt.changeCount);
  pageBounds(r.after, r.totalChanges, r.changes.length, r.nextAfter, r.changes.map(c => c.path), previousPath);
  r.changes.forEach((c, index) => require(c.retainedName.endsWith(`-${String(r.after + index).padStart(6, "0")}`)));
  return r;
}
export function validateClassificationPage(value: unknown, expected: ReviewClassificationPageRequest, summary: ReviewClassificationSummary, previousPath?: string): ReviewClassificationPage {
  const v = object(value, "request readId manifestDigest after totalEntries entries nextAfter canResume provesEffectExecution applicationAvailable");
  const r: ReviewClassificationPage = { request: reviewRequest(v.request), readId: uuid(v.readId), manifestDigest: hex(v.manifestDigest),
    after: integer(v.after, 0, 100_000), totalEntries: integer(v.totalEntries, 0, 100_000),
    entries: list(v.entries, 128, e => {
      const row = object(e, "path kind target retained");
      return { path: path(row.path), kind: choice(row.kind, classificationKinds), target: nullable(row.target, observation), retained: nullable(row.retained, observation) };
    }), nextAfter: nullable(v.nextAfter, n => integer(n, 1, 100_000)), canResume: inert(v.canResume),
    provesEffectExecution: inert(v.provesEffectExecution), applicationAvailable: inert(v.applicationAvailable) };
  require(sameReview(r.request, expected.request) && sameReview(r.request, summary.request) && r.readId === expected.readId && r.readId === summary.readId
    && r.manifestDigest === expected.manifestDigest && r.manifestDigest === summary.manifestDigest && r.after === expected.after && r.totalEntries === summary.totalEntries);
  pageBounds(r.after, r.totalEntries, r.entries.length, r.nextAfter, r.entries.map(e => e.path), previousPath);
  for (const kind of classificationKinds) require(r.entries.filter(e => e.kind === kind).length <= summary.counts[kind]);
  return r;
}
export function validateReviewHistory(value: unknown, expected: ReviewHistoryRequest): ReviewHistoryPage {
  const v = object(value, "projectId entries scannedKeys nextCursorToken nonAtomic applicationAvailable");
  require(v.nonAtomic === true && integer(expected.limit, 1, 16) === expected.limit);
  const r: ReviewHistoryPage = { projectId: uuid(v.projectId), entries: list(v.entries, expected.limit, entry => {
    const e = object(entry, "commandId receipt issue");
    const row: ReviewHistoryPage["entries"][number] = { commandId: nullable(e.commandId, uuid), receipt: nullable(e.receipt, validateReviewReceipt),
      issue: nullable(e.issue, i => choice(i, ["malformedKey", "unverifiableRecord"])) };
    require((row.receipt === null) !== (row.issue === null));
    if (row.receipt) require(row.commandId === row.receipt.request.commandId && row.receipt.request.projectId === expected.projectId);
    return row;
  }), scannedKeys: integer(v.scannedKeys, 0, 16), nextCursorToken: nullable(v.nextCursorToken, uuid), nonAtomic: true, applicationAvailable: inert(v.applicationAvailable) };
  require(r.projectId === expected.projectId && r.entries.length === r.scannedKeys && r.scannedKeys <= expected.limit);
  require(new Set(r.entries.filter(e => e.commandId !== null).map(e => e.commandId)).size === r.entries.filter(e => e.commandId !== null).length);
  return r;
}
