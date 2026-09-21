import type {
  IntegrationCandidateScope, IntegrationCandidateRequest, IntegrationCandidateInputs,
  IntegrationCandidateArtifactsRequest, IntegrationCandidateArtifacts, IntegrationCandidateReceipt,
  IntegrationCandidateCreation, IntegrationCandidateLookup, IntegrationCandidatePage,
  IntegrationFileFingerprint, IntegrationInspectionEntry, IntegrationInspectionSummary,
  IntegrationInspectionIdentity, IntegrationInspectionPage, IntegrationInspectionSide,
  IntegrationInspectionFile, CheckSource, IntegrationDestinationRequest,
  IntegrationDestinationSummary, IntegrationDestinationIdentity, IntegrationDestinationEntry,
  IntegrationDestinationPage, IntegrationDestinationStop,
} from "@codeswitchos/shared";
import { artifactPin, dependencyKey, sameDependency } from "./dependency-inputs-validation";
import { historySha256 } from "./project-history-validation";

const fail = (): never => { throw new Error("Candidate response is invalid or stale. Refresh its saved history; the original command is retained."); };
const require = (ok: unknown): void => { if (!ok) fail(); };
const bytes = (v: string): number => new TextEncoder().encode(v).length;
const object = (v: unknown, keys: string): Record<string, unknown> => {
  if (!v || typeof v !== "object" || Array.isArray(v)) return fail();
  const o = v as Record<string, unknown>, expected = keys.split(" ");
  require(Object.keys(o).length === expected.length && expected.every(k => Object.hasOwn(o, k)));
  return o;
};
const integer = (v: unknown, min = 1, max = Number.MAX_SAFE_INTEGER): number =>
  typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max ? v : fail();
const uuid = (v: unknown): string => typeof v === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v)
  && v !== "00000000-0000-0000-0000-000000000000" ? v : fail();
const hash = (v: unknown): string => typeof v === "string" && /^[0-9a-f]{64}$/.test(v) ? v : fail();
const bool = (v: unknown): boolean => typeof v === "boolean" ? v : fail();
const inert = (v: unknown): false => v === false ? false : fail();
const token = (v: unknown, max = 512): string => typeof v === "string" && v.length > 0
  && v.length <= max && bytes(v) <= max && !/[\p{Cc}\ud800-\udfff]/u.test(v) ? v : fail();
const title = (v: unknown): string => typeof v === "string" && v.length <= 512
  && bytes(v) <= 512 && /[^\p{White_Space}]/u.test(v)
  && !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\ud800-\udfff]/u.test(v) ? v : fail();
const nullable = <T>(v: unknown, read: (v: unknown) => T): T | null => v === null ? null : read(v);
const list = <T>(v: unknown, max: number, read: (v: unknown) => T): T[] => Array.isArray(v) && v.length <= max ? v.map(read) : fail();
const unique = <T>(v: T[], key: (v: T) => string): T[] => new Set(v.map(key)).size === v.length ? v : fail();
const choice = <T extends string>(v: unknown, choices: readonly T[]): T => typeof v === "string" && choices.includes(v as T) ? v as T : fail();
export const sameCandidate = sameDependency;
export function candidateScope(v: unknown): IntegrationCandidateScope {
  const o = object(v, "selection expectedProjectRevision expectedTeamRevision approvedPlanRevision approvedPlanHash");
  const s = object(o.selection, "expectedProjectId expectedSelectionRevision expectedTeamId");
  return {
    selection: { expectedProjectId: uuid(s.expectedProjectId), expectedSelectionRevision: integer(s.expectedSelectionRevision), expectedTeamId: uuid(s.expectedTeamId) },
    expectedProjectRevision: integer(o.expectedProjectRevision), expectedTeamRevision: integer(o.expectedTeamRevision),
    approvedPlanRevision: integer(o.approvedPlanRevision), approvedPlanHash: hash(o.approvedPlanHash),
  };
}
export function candidateRequest(v: unknown): IntegrationCandidateRequest {
  const o = object(v, "commandId selection expectedProjectRevision expectedTeamRevision approvedPlanRevision approvedPlanHash artifacts");
  const { commandId, artifacts, ...rest } = o;
  const pins = unique(list(artifacts, 2, v => {
    const p = object(v, "assignmentId assignmentGeneration artifact");
    return { assignmentId: uuid(p.assignmentId), assignmentGeneration: integer(p.assignmentGeneration), artifact: artifactPin(p.artifact) };
  }), p => p.assignmentId);
  require(pins.length === 2 && pins[0].artifact.artifactId !== pins[1].artifact.artifactId);
  return { commandId: uuid(commandId), ...candidateScope(rest), artifacts: [pins[0], pins[1]] };
}
export function validateCandidateInputs(v: unknown, projectId: string, previous?: IntegrationCandidateInputs): IntegrationCandidateInputs {
  const o = object(v, "projectId projectRevision scope assignments unavailableReason executionAvailable");
  const r: IntegrationCandidateInputs = {
    projectId: uuid(o.projectId), projectRevision: integer(o.projectRevision), scope: nullable(o.scope, candidateScope),
    assignments: unique(list(o.assignments, 2, v => {
      const a = object(v, "assignmentId assignmentGeneration title jobId workspaceId");
      const r = { assignmentId: uuid(a.assignmentId), assignmentGeneration: integer(a.assignmentGeneration), title: title(a.title), jobId: nullable(a.jobId, uuid), workspaceId: nullable(a.workspaceId, uuid) };
      require((r.jobId === null) === (r.workspaceId === null));
      return r;
    }), a => a.assignmentId),
    unavailableReason: nullable(o.unavailableReason, v => choice(v, ["noApprovedTwoAssignmentPlan"])), executionAvailable: inert(o.executionAvailable),
  };
  require(r.projectId === projectId && (!previous || previous.projectId !== projectId || r.projectRevision >= previous.projectRevision));
  require(r.scope ? r.assignments.length === 2 && r.unavailableReason === null
    && r.scope.selection.expectedProjectId === projectId && r.scope.expectedProjectRevision === r.projectRevision
    : r.assignments.length === 0 && r.unavailableReason === "noApprovedTwoAssignmentPlan");
  return r;
}
function artifactsRequest(v: unknown): IntegrationCandidateArtifactsRequest {
  const o = object(v, "scope assignmentId assignmentGeneration beforeRevision");
  return { scope: candidateScope(o.scope), assignmentId: uuid(o.assignmentId), assignmentGeneration: integer(o.assignmentGeneration), beforeRevision: nullable(o.beforeRevision, v => integer(v, 2, 64)) };
}
export function validateCandidateArtifacts(v: unknown, request: IntegrationCandidateArtifactsRequest, assignment: IntegrationCandidateInputs["assignments"][number]): IntegrationCandidateArtifacts {
  const o = object(v, "request workspaceId items nextBeforeRevision executionAvailable");
  const r: IntegrationCandidateArtifacts = {
    request: artifactsRequest(o.request), workspaceId: nullable(o.workspaceId, uuid),
    items: unique(list(o.items, 16, v => {
      const a = object(v, "pin jobId workspaceId fileCount rawBytes lifecycleSettled");
      return { pin: artifactPin(a.pin), jobId: uuid(a.jobId), workspaceId: uuid(a.workspaceId), fileCount: integer(a.fileCount, 0, 50000), rawBytes: integer(a.rawBytes, 0, 268435456), lifecycleSettled: bool(a.lifecycleSettled) };
    }), a => a.pin.artifactId),
    nextBeforeRevision: nullable(o.nextBeforeRevision, v => integer(v, 2, 64)), executionAvailable: inert(o.executionAvailable),
  };
  require(sameCandidate(r.request, request) && r.workspaceId === assignment.workspaceId);
  const first = request.beforeRevision === null ? r.items[0]?.pin.revision ?? 0 : request.beforeRevision - 1;
  require(r.items.length === Math.min(16, first));
  r.items.forEach((a, i) => require(a.jobId === assignment.jobId && a.workspaceId === r.workspaceId && a.pin.revision === first - i));
  const last = r.items.at(-1)?.pin.revision ?? 0;
  require(r.nextBeforeRevision === (last > 1 ? last : null));
  return r;
}
function source(v: unknown): CheckSource {
  const o = object(v, "commandId eventId eventSequence revision");
  return { commandId: token(o.commandId), eventId: uuid(o.eventId), eventSequence: integer(o.eventSequence), revision: integer(o.revision) };
}
export async function validateCandidateReceipt(v: unknown, expected?: IntegrationCandidateRequest): Promise<IntegrationCandidateReceipt> {
  const o = object(v, "record source duplicate"), r = object(o.record, "revision candidateId request requestDigest requestedBy inputs mergeDigest frozenRecord outcome candidate conflictCount executionAvailable");
  const request = candidateRequest(r.request), p = object(r.requestedBy, "actor coreInstance coreGeneration");
  require(p.actor === "user");
  const i = object(r.inputs, "baseline artifacts teamBaselineDigest"), b = object(i.baseline, "captureId snapshotId captureDigest archiveDigest recordDigest publication");
  const a = list(i.artifacts, 2, v => {
    const a = object(v, "jobId workspaceId recordDigest publication");
    return { jobId: uuid(a.jobId), workspaceId: uuid(a.workspaceId), recordDigest: hash(a.recordDigest), publication: source(a.publication) };
  });
  require(a.length === 2 && a[0].jobId !== a[1].jobId && a[0].workspaceId !== a[1].workspaceId);
  const frozen = object(r.frozenRecord, "hash size");
  const tree = nullable(r.candidate, v => {
    const c = object(v, "contentDigest workingTreeDigest fileCount rawBytes");
    return { contentDigest: hash(c.contentDigest), workingTreeDigest: hash(c.workingTreeDigest), fileCount: integer(c.fileCount, 0, 50000), rawBytes: integer(c.rawBytes, 0, 268435456) };
  });
  const result: IntegrationCandidateReceipt = {
    record: {
      revision: integer(r.revision, 1, 1) as 1, candidateId: uuid(r.candidateId), request, requestDigest: hash(r.requestDigest),
      requestedBy: { actor: "user", coreInstance: uuid(p.coreInstance), coreGeneration: integer(p.coreGeneration) },
      inputs: { baseline: { captureId: uuid(b.captureId), snapshotId: hash(b.snapshotId), captureDigest: hash(b.captureDigest), archiveDigest: hash(b.archiveDigest), recordDigest: hash(b.recordDigest), publication: source(b.publication) }, artifacts: [a[0], a[1]], teamBaselineDigest: hash(i.teamBaselineDigest) },
      mergeDigest: hash(r.mergeDigest), frozenRecord: { hash: hash(frozen.hash), size: integer(frozen.size, 1, 64 * 1024 * 1024) },
      outcome: choice(r.outcome, ["clean", "conflicts"]), candidate: tree, conflictCount: integer(r.conflictCount, 0, 100000), executionAvailable: inert(r.executionAvailable),
    }, source: source(o.source), duplicate: bool(o.duplicate),
  };
  require(result.record.candidateId === request.commandId && (!expected || sameCandidate(request, expected)));
  require(result.record.requestDigest === await historySha256(dependencyKey(request)));
  require(result.source.commandId === `integration-candidate:${request.selection.expectedProjectId}:${request.commandId}` && result.source.revision === 1);
  require(result.record.outcome === "clean" ? tree !== null && result.record.conflictCount === 0 : tree === null && result.record.conflictCount > 0);
  require([b.publication, ...a.map(x => x.publication)].every(s => source(s).eventSequence < result.source.eventSequence));
  return result;
}
export async function validateCandidateCreation(v: unknown, request: IntegrationCandidateRequest, previous?: IntegrationCandidateCreation): Promise<IntegrationCandidateCreation> {
  const o = object(v, "request revision phase inFlight ownerRetained stopRequested receipt error executionAvailable");
  const result: IntegrationCandidateCreation = {
    request: candidateRequest(o.request), revision: integer(o.revision), phase: choice(o.phase, ["preparing", "persistencePending", "saved", "stopped", "failed"]),
    inFlight: bool(o.inFlight), ownerRetained: bool(o.ownerRetained), stopRequested: bool(o.stopRequested),
    receipt: o.receipt === null ? null : await validateCandidateReceipt(o.receipt, request), error: nullable(o.error, v => token(v, 2048)), executionAvailable: inert(o.executionAvailable),
  };
  require(sameCandidate(result.request, request));
  require(result.phase === "preparing" ? result.inFlight && result.ownerRetained && !result.receipt
    : result.phase === "persistencePending" ? !result.inFlight && result.ownerRetained && !result.receipt && result.error !== null
    : !result.inFlight && !result.ownerRetained && (result.phase === "saved") === (result.receipt !== null));
  require(result.phase !== "stopped" || result.stopRequested);
  if (previous) {
    require(result.revision >= previous.revision && (!previous.stopRequested || result.stopRequested));
    require(result.revision !== previous.revision || sameCandidate(result, previous));
    require(previous.ownerRetained || !result.ownerRetained);
    require(!previous.receipt || sameCandidate(previous.receipt, result.receipt));
  }
  return result;
}
export async function validateCandidateLookup(v: unknown, request: IntegrationCandidateRequest, previous?: IntegrationCandidateCreation): Promise<IntegrationCandidateLookup> {
  const o = object(v, "request attempt receipt creation");
  const creation = o.creation === null ? null : await validateCandidateCreation(o.creation, request, previous);
  const result: IntegrationCandidateLookup = { request: candidateRequest(o.request), attempt: choice(o.attempt, ["inFlight", "terminal", "unseen"]), receipt: o.receipt === null ? null : await validateCandidateReceipt(o.receipt, request), creation };
  require(sameCandidate(result.request, request) && result.attempt === (creation ? creation.ownerRetained ? "inFlight" : "terminal" : "unseen"));
  if (creation?.receipt) require(result.receipt && sameCandidate(creation.receipt.record, result.receipt.record) && sameCandidate(creation.receipt.source, result.receipt.source));
  return result;
}
export async function validateCandidateHistory(v: unknown, request: { projectId: string; expectedIndexRevision: number | null; after: number; limit: number }): Promise<IntegrationCandidatePage> {
  const o = object(v, "items indexRevision nextAfter");
  const revision = integer(o.indexRevision, 0, 64);
  const raw = list(o.items, request.limit, x => x);
  const items = unique(await Promise.all(raw.map(v => validateCandidateReceipt(v))), r => r.record.candidateId);
  const nextAfter = nullable(o.nextAfter, v => integer(v, 1, 63));
  require(request.after <= revision && items.length === Math.min(request.limit, revision - request.after));
  require(request.expectedIndexRevision === null || request.expectedIndexRevision === revision);
  require(nextAfter === (request.after + items.length < revision ? request.after + items.length : null));
  items.forEach((r, i) => require(r.record.request.selection.expectedProjectId === request.projectId && (i === 0 || r.source.eventSequence > items[i - 1].source.eventSequence)));
  return { items, indexRevision: revision, nextAfter };
}
function fingerprint(v: unknown): IntegrationFileFingerprint {
  const o = object(v, "gitObjectId contentHash bytes executable");
  require(typeof o.gitObjectId === "string" && /^[0-9a-f]{40}$/.test(o.gitObjectId));
  return { gitObjectId: o.gitObjectId as string, contentHash: hash(o.contentHash), bytes: integer(o.bytes, 0, 33554432), executable: bool(o.executable) };
}
function path(v: unknown): string {
  // Match the immutable Snapshot path contract. This is display data only;
  // no renderer path is passed to a filesystem reader or materializer.
  if (typeof v !== "string" || !v.length || v.length > 4096 || bytes(v) > 4096
    || /[\p{Cc}\ud800-\udfff\u2000-\u200f\u202a-\u202e\u2060-\u206f\ufeff\\:]/u.test(v)) return fail();
  const parts = v.split("/");
  require(parts.length <= 128 && parts.every(p => p !== "" && p !== "." && p !== ".." && p.replace(/[ .]+$/u, "").toLowerCase() !== ".git"));
  return v;
}
async function entry(v: unknown, mergeDigest: string, clean: boolean): Promise<IntegrationInspectionEntry> {
  const o = object(v, "entryId path change conflictReasons collisionRoot baseline left right merged");
  const e: IntegrationInspectionEntry = {
    entryId: hash(o.entryId), path: path(o.path), change: choice(o.change, ["added", "modified", "deleted", "modeOnly", "conflict"]),
    conflictReasons: unique(list(o.conflictReasons, 4, v => choice(v, ["content", "executableMode", "deleteModify", "directoryFile"])), x => x),
    collisionRoot: nullable(o.collisionRoot, path), baseline: nullable(o.baseline, fingerprint), left: nullable(o.left, fingerprint), right: nullable(o.right, fingerprint), merged: nullable(o.merged, fingerprint),
  };
  require((e.change === "conflict") === (e.conflictReasons.length > 0));
  require(e.collisionRoot === null || (e.conflictReasons.includes("directoryFile") && (e.path === e.collisionRoot || e.path.startsWith(`${e.collisionRoot}/`))));
  require(clean ? e.change !== "conflict" && !sameCandidate(e.baseline, e.merged) : e.merged === null);
  const target = clean ? e.merged : !sameCandidate(e.baseline, e.left) ? e.left : e.right;
  const expectedChange = !e.baseline && target ? "added" : e.baseline && !target ? "deleted"
    : e.baseline && target && e.baseline.contentHash === target.contentHash && e.baseline.bytes === target.bytes && e.baseline.executable !== target.executable ? "modeOnly" : "modified";
  require(e.change === "conflict" || (e.change === expectedChange && !sameCandidate(e.baseline, target)));
  require(e.entryId === await historySha256(JSON.stringify(["integrationInspectionEntryV1", mergeDigest, { ...e, entryId: "" }])));
  return e;
}
export function inspectionIdentity(s: IntegrationInspectionSummary): IntegrationInspectionIdentity {
  return { projectId: s.receipt.record.request.selection.expectedProjectId, candidateId: s.receipt.record.candidateId, mergeDigest: s.receipt.record.mergeDigest, inspectionDigest: s.inspectionDigest };
}
function identity(o: Record<string, unknown>, expected: IntegrationInspectionIdentity): IntegrationInspectionIdentity {
  const actual = { projectId: uuid(o.projectId), candidateId: uuid(o.candidateId), mergeDigest: hash(o.mergeDigest), inspectionDigest: hash(o.inspectionDigest) };
  require(sameCandidate(actual, expected)); return actual;
}
export async function validateInspectionSummary(v: unknown, receipt: IntegrationCandidateReceipt): Promise<IntegrationInspectionSummary> {
  const o = object(v, "version receipt inspectionDigest totalPaths retainedFileBytes limits historyOnly executionAvailable");
  const l = object(o.limits, "pageSize maxTextBytes maxRetainedFileBytes"), saved = await validateCandidateReceipt(o.receipt, receipt.record.request);
  require(sameCandidate(saved.record, receipt.record) && sameCandidate(saved.source, receipt.source));
  require(o.version === 1 && o.historyOnly === true && l.pageSize === 64 && l.maxTextBytes === 65536 && l.maxRetainedFileBytes === 1073741824);
  return { version: 1, receipt: saved, inspectionDigest: hash(o.inspectionDigest), totalPaths: integer(o.totalPaths, 0, 100000), retainedFileBytes: integer(o.retainedFileBytes, 0, 1073741824), limits: { pageSize: 64, maxTextBytes: 65536, maxRetainedFileBytes: 1073741824 }, historyOnly: true, executionAvailable: inert(o.executionAvailable) };
}
export async function validateInspectionPage(v: unknown, summary: IntegrationInspectionSummary, after: number, previousPath?: string): Promise<IntegrationInspectionPage> {
  const o = object(v, "projectId candidateId mergeDigest inspectionDigest after totalPaths entries nextAfter");
  const entries = unique(await Promise.all(list(o.entries, 64, v => entry(v, summary.receipt.record.mergeDigest, summary.receipt.record.outcome === "clean"))), e => e.entryId);
  unique(entries, e => e.path);
  const result = { ...identity(o, inspectionIdentity(summary)), after: integer(o.after, 0, 100000), totalPaths: integer(o.totalPaths, 0, 100000), entries, nextAfter: nullable(o.nextAfter, v => integer(v, 1, 100000)) };
  require(result.after === after && result.totalPaths === summary.totalPaths && after + entries.length <= result.totalPaths);
  require(entries.length > 0 || after === result.totalPaths);
  require(result.nextAfter === (after + entries.length < result.totalPaths ? after + entries.length : null));
  // UTF-8 order agrees with Rust's byte ordering, including astral characters.
  const less = (a: string, b: string) => { const x = new TextEncoder().encode(a), y = new TextEncoder().encode(b); for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] < y[i]; return x.length < y.length; };
  entries.forEach((e, i) => { const prev = i ? entries[i - 1].path : previousPath; if (prev !== undefined) require(less(prev, e.path)); });
  return result;
}
async function side(v: unknown, expected: IntegrationFileFingerprint | null): Promise<IntegrationInspectionSide> {
  const o = object(v, "kind fingerprint text");
  const s: IntegrationInspectionSide = { kind: choice(o.kind, ["absent", "text", "binary", "tooLarge"]), fingerprint: nullable(o.fingerprint, fingerprint), text: o.text === null ? null : typeof o.text === "string" ? o.text : fail() };
  require(sameCandidate(s.fingerprint, expected));
  if (s.kind === "absent") require(expected === null && s.text === null);
  else {
    require(expected !== null);
    if (s.kind === "text") {
      require(s.text !== null && s.text.length <= 65536 && bytes(s.text) <= 65536 && !/[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f-\u009f\ud800-\udfff]/u.test(s.text));
      require(bytes(s.text!) === expected!.bytes && await historySha256(s.text!) === expected!.contentHash);
    } else require(s.text === null && (s.kind === "tooLarge" ? expected!.bytes > 65536 : expected!.bytes <= 65536));
  }
  return s;
}
export async function validateInspectionFile(v: unknown, summary: IntegrationInspectionSummary, expected: IntegrationInspectionEntry): Promise<IntegrationInspectionFile> {
  const o = object(v, "projectId candidateId mergeDigest inspectionDigest entry sides");
  const e = await entry(o.entry, summary.receipt.record.mergeDigest, summary.receipt.record.outcome === "clean");
  require(sameCandidate(e, expected));
  const s = object(o.sides, "baseline left right merged");
  const [baseline, left, right, merged] = await Promise.all([side(s.baseline, e.baseline), side(s.left, e.left), side(s.right, e.right), side(s.merged, e.merged)]);
  return { ...identity(o, inspectionIdentity(summary)), entry: e, sides: { baseline, left, right, merged } };
}

const destinationIssues = [
  "workingDiffersFromBaseline", "changedSinceCapture", "unselectedDirtyAtCapture",
  "pathCollision", "ancestorObstruction", "indexConflict", "indexDiffersFromBaseline",
] as const;
const destinationBlockers = [
  "currentInputsUnavailable", "headChanged", "indexConflicts",
  "affectedPathsNeedReview", "completeChecksUnavailable",
] as const;
const oid = (v: unknown): string =>
  typeof v === "string" && /^[0-9a-f]{40}$/.test(v) ? v : fail();
function ordered<T extends string>(v: unknown, choices: readonly T[]): T[] {
  const values = list(v, choices.length, v => choice(v, choices));
  values.forEach((value, i) => {
    if (i > 0) require(choices.indexOf(values[i - 1]) < choices.indexOf(value));
  });
  return values;
}
export function destinationRequest(receipt: IntegrationCandidateReceipt): IntegrationDestinationRequest {
  return {
    projectId: receipt.record.request.selection.expectedProjectId,
    candidateId: receipt.record.candidateId,
    expectedRevision: 1,
    expectedMergeDigest: receipt.record.mergeDigest,
  };
}
function readDestinationRequest(v: unknown): IntegrationDestinationRequest {
  const o = object(v, "projectId candidateId expectedRevision expectedMergeDigest");
  require(o.expectedRevision === 1);
  return {
    projectId: uuid(o.projectId), candidateId: uuid(o.candidateId),
    expectedRevision: 1, expectedMergeDigest: hash(o.expectedMergeDigest),
  };
}
export function destinationIdentity(s: IntegrationDestinationSummary): IntegrationDestinationIdentity {
  return {
    projectId: s.request.projectId, candidateId: s.request.candidateId,
    mergeDigest: s.request.expectedMergeDigest, observationDigest: s.observationDigest,
  };
}
export function validateDestinationSummary(
  value: unknown, receipt: IntegrationCandidateReceipt,
): IntegrationDestinationSummary {
  const o = object(value, "version request candidateSource observationDigest candidateContentDigest totalPaths issuePaths sourceHead observedHead headChanged indexHash indexEntryCount indexConflictPathCount indexComparedToCapture coverage limits currentInputsAtObservation blockers previewOnly atomic executionAvailable applicationAvailable");
  const limits = object(o.limits, "pageSize maxPaths maxFileBytes maxTotalBytes maxIndexBytes maxPathBytes");
  require(o.version === 1 && o.coverage === "affectedPathsAndIndex" && o.previewOnly === true);
  require(limits.pageSize === 64 && limits.maxPaths === 50000 && limits.maxFileBytes === 33554432
    && limits.maxTotalBytes === 268435456 && limits.maxIndexBytes === 16777216 && limits.maxPathBytes === 16777216);
  const result: IntegrationDestinationSummary = {
    version: 1, request: readDestinationRequest(o.request), candidateSource: source(o.candidateSource),
    observationDigest: hash(o.observationDigest), candidateContentDigest: hash(o.candidateContentDigest),
    totalPaths: integer(o.totalPaths, 0, 50000), issuePaths: integer(o.issuePaths, 0, 50000),
    sourceHead: nullable(o.sourceHead, oid), observedHead: nullable(o.observedHead, oid),
    headChanged: bool(o.headChanged), indexHash: nullable(o.indexHash, hash),
    indexEntryCount: integer(o.indexEntryCount, 0, 150000),
    indexConflictPathCount: integer(o.indexConflictPathCount, 0, 50000),
    indexComparedToCapture: inert(o.indexComparedToCapture), coverage: "affectedPathsAndIndex",
    limits: { pageSize: 64, maxPaths: 50000, maxFileBytes: 33554432, maxTotalBytes: 268435456, maxIndexBytes: 16777216, maxPathBytes: 16777216 },
    currentInputsAtObservation: bool(o.currentInputsAtObservation),
    blockers: ordered(o.blockers, destinationBlockers), previewOnly: true,
    atomic: inert(o.atomic), executionAvailable: inert(o.executionAvailable),
    applicationAvailable: inert(o.applicationAvailable),
  };
  require(receipt.record.outcome === "clean" && receipt.record.candidate !== null);
  require(sameCandidate(result.request, destinationRequest(receipt))
    && sameCandidate(result.candidateSource, receipt.source)
    && result.candidateContentDigest === receipt.record.candidate?.contentDigest);
  require(result.headChanged === (result.sourceHead !== result.observedHead)
    && result.issuePaths <= result.totalPaths
    && result.indexConflictPathCount <= result.indexEntryCount);
  require(result.indexHash !== null || (result.indexEntryCount === 0 && result.indexConflictPathCount === 0));
  const expected = destinationBlockers.filter(b =>
    b === "currentInputsUnavailable" ? !result.currentInputsAtObservation
      : b === "headChanged" ? result.headChanged
        : b === "indexConflicts" ? result.indexConflictPathCount > 0
          : b === "affectedPathsNeedReview" ? result.issuePaths > 0 : true);
  require(sameCandidate(result.blockers, expected));
  return result;
}
function destinationEntry(value: unknown): IntegrationDestinationEntry {
  const o = object(value, "path change baseline candidate destinationKind destination obstructionPath capturedWorkingObserved capturedWorkingFingerprint changedSinceCapture index issues");
  const entry: IntegrationDestinationEntry = {
    path: path(o.path), change: choice(o.change, ["added", "modified", "deleted", "modeOnly"]),
    baseline: nullable(o.baseline, fingerprint), candidate: nullable(o.candidate, fingerprint),
    destinationKind: choice(o.destinationKind, ["absent", "regular", "directory", "unsupported", "blocked"]),
    destination: nullable(o.destination, fingerprint), obstructionPath: nullable(o.obstructionPath, path),
    capturedWorkingObserved: bool(o.capturedWorkingObserved),
    capturedWorkingFingerprint: nullable(o.capturedWorkingFingerprint, hash),
    changedSinceCapture: nullable(o.changedSinceCapture, bool),
    index: list(o.index, 3, value => {
      const i = object(value, "stage gitObjectId executable assumeValid");
      return {
        stage: integer(i.stage, 0, 3) as 0 | 1 | 2 | 3, gitObjectId: oid(i.gitObjectId),
        executable: bool(i.executable), assumeValid: bool(i.assumeValid),
      };
    }),
    issues: ordered(o.issues, destinationIssues),
  };
  const expectedChange = !entry.baseline && entry.candidate ? "added"
    : entry.baseline && !entry.candidate ? "deleted"
      : entry.baseline && entry.candidate && entry.baseline.contentHash === entry.candidate.contentHash
        && entry.baseline.bytes === entry.candidate.bytes && entry.baseline.executable !== entry.candidate.executable
        ? "modeOnly" : "modified";
  require(entry.change === expectedChange && !sameCandidate(entry.baseline, entry.candidate));
  require((entry.destinationKind === "regular") === (entry.destination !== null));
  const obstructed = ["directory", "unsupported", "blocked"].includes(entry.destinationKind);
  require(obstructed === (entry.obstructionPath !== null));
  if (entry.obstructionPath !== null) require(entry.destinationKind === "blocked"
    ? entry.path.startsWith(`${entry.obstructionPath}/`) : entry.path === entry.obstructionPath);
  require(entry.capturedWorkingObserved ? entry.changedSinceCapture !== null
    : entry.changedSinceCapture === null && entry.capturedWorkingFingerprint === null);
  require(entry.issues.includes("changedSinceCapture") === (entry.changedSinceCapture === true));
  entry.index.forEach((value, i) => require(i === 0 || entry.index[i - 1].stage < value.stage));
  require(!entry.index.some(i => i.stage === 0) || entry.index.length === 1);
  require(entry.issues.includes("indexConflict") === entry.index.some(i => i.stage !== 0));
  require(entry.issues.includes("workingDiffersFromBaseline")
    === (obstructed || !sameCandidate(entry.baseline, entry.destination)));
  require(entry.issues.includes("pathCollision") === (["directory", "unsupported"].includes(entry.destinationKind)
    || entry.baseline === null && entry.destinationKind === "regular"));
  require(entry.issues.includes("ancestorObstruction") === (entry.destinationKind === "blocked"));
  const indexMatches = entry.baseline === null ? entry.index.length === 0
    : entry.index.length === 1 && entry.index[0].stage === 0
      && entry.index[0].gitObjectId === entry.baseline.gitObjectId
      && entry.index[0].executable === entry.baseline.executable;
  require(entry.issues.includes("indexDiffersFromBaseline") === !indexMatches);
  require(!entry.issues.includes("unselectedDirtyAtCapture") || entry.capturedWorkingObserved);
  return entry;
}
export function validateDestinationPage(
  value: unknown, summary: IntegrationDestinationSummary, after: number, previousPath?: string,
): IntegrationDestinationPage {
  const o = object(value, "projectId candidateId mergeDigest observationDigest after totalPaths entries nextAfter");
  const identity = {
    projectId: uuid(o.projectId), candidateId: uuid(o.candidateId),
    mergeDigest: hash(o.mergeDigest), observationDigest: hash(o.observationDigest),
  };
  require(sameCandidate(identity, destinationIdentity(summary)));
  const entries = unique(list(o.entries, 64, destinationEntry), e => e.path);
  const result: IntegrationDestinationPage = {
    ...identity, after: integer(o.after, 0, 50000), totalPaths: integer(o.totalPaths, 0, 50000),
    entries, nextAfter: nullable(o.nextAfter, v => integer(v, 1, 50000)),
  };
  require(result.after === after && result.totalPaths === summary.totalPaths
    && after + entries.length <= result.totalPaths && (entries.length > 0 || after === result.totalPaths));
  require(result.nextAfter === (after + entries.length < result.totalPaths ? after + entries.length : null));
  const encoder = new TextEncoder();
  const less = (a: string, b: string) => {
    const x = encoder.encode(a), y = encoder.encode(b);
    for (let i = 0; i < Math.min(x.length, y.length); i++) if (x[i] !== y[i]) return x[i] < y[i];
    return x.length < y.length;
  };
  entries.forEach((entry, i) => {
    const previous = i > 0 ? entries[i - 1].path : previousPath;
    if (previous !== undefined) require(less(previous, entry.path));
  });
  require(bytes(JSON.stringify(result)) <= 1048576);
  require(entries.filter(e => e.issues.length > 0).length <= summary.issuePaths);
  if (after === 0 && result.nextAfter === null) require(entries.filter(e => e.issues.length > 0).length === summary.issuePaths);
  return result;
}
export function validateDestinationStop(value: unknown, request: IntegrationDestinationRequest): IntegrationDestinationStop {
  const o = object(value, "request stopRequested"), original = readDestinationRequest(o.request);
  require(o.stopRequested === true && sameCandidate(original, request));
  return { request: original, stopRequested: true };
}
