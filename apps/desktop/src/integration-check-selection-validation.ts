import type {
  ApprovedIntegrationCheckPin, CheckProvenance, CheckSource, IntegrationCheckSelectionReceipt,
  IntegrationCheckSelectionBinding, IntegrationCheckSelectionOperation, IntegrationCheckSelectionLookup,
  IntegrationCheckSelectionReadRequest, IntegrationCheckSelectionReadView, IntegrationCheckSelectionContext,
  SelectIntegrationChecks, RequiredIntegrationCheckDefinition, CheckDefinition, ProjectCheckCatalogView,
} from "@codeswitchos/shared";
import { candidateRequest, candidateScope, sameCandidate, validateCandidateReceipt } from "./integration-candidates-validation";
import { validateCheckCatalog, validateCheckDefinition } from "./project-check-validation";

const fail = (): never => { throw new Error("Required check response is invalid or stale. The original request is retained."); };
function require(ok: unknown): asserts ok { if (!ok) fail(); }
function object(v: unknown, fields: string): Record<string, unknown> {
  require(v && typeof v === "object" && !Array.isArray(v)); const o = v as Record<string, unknown>, keys = fields.split(" ");
  require(Object.keys(o).length === keys.length && keys.every(k => Object.hasOwn(o, k))); return o;
}
const integer = (v: unknown, min = 1, max = Number.MAX_SAFE_INTEGER): number => { require(typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max); return v; };
const uuid = (v: unknown): string => { require(typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000"); return v; };
const hash = (v: unknown): string => { require(typeof v === "string" && /^[0-9a-f]{64}$/.test(v)); return v; };
const bool = (v: unknown): boolean => { require(typeof v === "boolean"); return v; };
const inert = (v: unknown): false => { require(v === false); return false; };
const option = <T>(v: unknown, read: (v: unknown) => T): T | null => v === null ? null : read(v);
const list = <T>(v: unknown, max: number, read: (v: unknown) => T): T[] => { require(Array.isArray(v) && v.length <= max); return v.map(read); };
const choice = <T extends string>(v: unknown, choices: readonly T[]): T => { require(typeof v === "string" && choices.includes(v as T)); return v as T; };
export const sameCheckSelection = sameCandidate;
function provenance(v: unknown): CheckProvenance { const o = object(v, "actor coreInstance coreGeneration"); require(o.actor === "user"); return { actor: "user", coreInstance: uuid(o.coreInstance), coreGeneration: integer(o.coreGeneration) }; }
function source(v: unknown, prefix: string): CheckSource {
  const o = object(v, "commandId eventId eventSequence revision"); require(typeof o.commandId === "string" && o.commandId.startsWith(prefix)); uuid(o.commandId.slice(prefix.length));
  return { commandId: o.commandId, eventId: uuid(o.eventId), eventSequence: integer(o.eventSequence), revision: integer(o.revision) };
}
function pin(v: unknown): ApprovedIntegrationCheckPin { const o = object(v, "checkId catalogRevision definitionRevision definitionHash authorizationGeneration"); return { checkId: uuid(o.checkId), catalogRevision: integer(o.catalogRevision), definitionRevision: integer(o.definitionRevision, 1, 64), definitionHash: hash(o.definitionHash), authorizationGeneration: integer(o.authorizationGeneration) }; }
export function checkSelectionRequest(v: unknown): SelectIntegrationChecks {
  const o = object(v, "commandId selection expectedProjectRevision expectedTeamRevision candidateId expectedCandidateRevision expectedMergeDigest expectedSelectionRevision checks");
  const s = object(o.selection, "expectedProjectId expectedSelectionRevision expectedTeamId"), checks = list(o.checks, 32, pin);
  require(checks.length > 0 && new Set(checks.map(c => c.checkId)).size === checks.length && checks.every(c => c.catalogRevision === checks[0].catalogRevision));
  return { commandId: uuid(o.commandId), selection: { expectedProjectId: uuid(s.expectedProjectId), expectedSelectionRevision: integer(s.expectedSelectionRevision), expectedTeamId: uuid(s.expectedTeamId) }, expectedProjectRevision: integer(o.expectedProjectRevision), expectedTeamRevision: integer(o.expectedTeamRevision), candidateId: uuid(o.candidateId), expectedCandidateRevision: integer(o.expectedCandidateRevision, 1, 1) as 1, expectedMergeDigest: hash(o.expectedMergeDigest), expectedSelectionRevision: integer(o.expectedSelectionRevision, 0, Number.MAX_SAFE_INTEGER - 1), checks };
}
function definition(v: unknown): RequiredIntegrationCheckDefinition {
  const o = object(v, "definition proposedBy proposalSource approvedBy approvalSource");
  const d = object(o.definition, "title purpose kind program args relativeCwd timeoutMs target requiredEnvironmentNames network");
  const result = { definition: validateCheckDefinition(d as unknown as CheckDefinition), proposedBy: provenance(o.proposedBy), proposalSource: source(o.proposalSource, "project-check:"), approvedBy: provenance(o.approvedBy), approvalSource: source(o.approvalSource, "project-check:") };
  require(result.definition.target === "integration" && result.approvalSource.eventSequence > result.proposalSource.eventSequence && result.approvalSource.revision > result.proposalSource.revision); return result;
}
export function checkSelectionBinding(v: unknown): IntegrationCheckSelectionBinding {
  const o = object(v, "projectId candidateId commandId revision digest source"); const result = { projectId: uuid(o.projectId), candidateId: uuid(o.candidateId), commandId: uuid(o.commandId), revision: integer(o.revision), digest: hash(o.digest), source: source(o.source, "integration-required-checks:") };
  require(result.source.commandId === `integration-required-checks:${result.commandId}` && result.source.revision === result.revision); return result;
}
export function validateCheckSelectionReceipt(v: unknown, request?: SelectIntegrationChecks): IntegrationCheckSelectionReceipt {
  const o = object(v, "record binding duplicate"), r = object(o.record, "revision request requestedBy candidateSource candidateDigest definitions executionAvailable");
  const saved = checkSelectionRequest(r.request), binding = checkSelectionBinding(o.binding);
  const candidateSource = source(r.candidateSource, `integration-candidate:${saved.selection.expectedProjectId}:`);
  const record = { revision: integer(r.revision), request: saved, requestedBy: provenance(r.requestedBy), candidateSource, candidateDigest: hash(r.candidateDigest), definitions: list(r.definitions, 32, definition), executionAvailable: inert(r.executionAvailable) };
  require((!request || sameCheckSelection(saved, request)) && record.revision === saved.expectedSelectionRevision + 1 && binding.revision === record.revision && binding.projectId === saved.selection.expectedProjectId && binding.candidateId === saved.candidateId && binding.commandId === saved.commandId);
  require(candidateSource.commandId.endsWith(`:${saved.candidateId}`) && candidateSource.revision === 1 && candidateSource.eventSequence < binding.source.eventSequence && record.definitions.length === saved.checks.length);
  record.definitions.forEach((d, i) => { const p = saved.checks[i]; require(d.approvalSource.revision <= p.catalogRevision && d.proposalSource.revision <= p.catalogRevision && d.approvalSource.eventSequence < binding.source.eventSequence && p.authorizationGeneration <= p.catalogRevision); });
  return { record, binding, duplicate: bool(o.duplicate) };
}
export function checkSelectionReadRequest(v: unknown): IntegrationCheckSelectionReadRequest {
  const o = object(v, "kind request");
  if (o.kind === "context") {
    const r = object(o.request, "readId candidateRequest candidateId expectedCandidateRevision expectedMergeDigest expectedProjectRevision");
    return { kind: "context", request: { readId: uuid(r.readId), candidateRequest: candidateRequest(r.candidateRequest), candidateId: uuid(r.candidateId), expectedCandidateRevision: integer(r.expectedCandidateRevision, 1, 1) as 1, expectedMergeDigest: hash(r.expectedMergeDigest), expectedProjectRevision: integer(r.expectedProjectRevision) } };
  }
  require(o.kind === "eligibility"); const r = object(o.request, "readId binding"); return { kind: "eligibility", request: { readId: uuid(r.readId), binding: checkSelectionBinding(r.binding) } };
}
function strictCatalog(v: unknown, project: string, revision: number): ProjectCheckCatalogView {
  const o = object(v, "projectId projectRevision catalogRevision checks limits executionAvailable"); object(o.limits, "checks versionsPerCheck historyPage definitionBytes");
  list(o.checks, 32, c => { const x = object(c, "checkId status authorizationGeneration version approval"), v = object(x.version, "revision hash definition proposedBy source"); object(v.definition, "title purpose kind program args relativeCwd timeoutMs target requiredEnvironmentNames network"); provenance(v.proposedBy); source(v.source, "project-check:"); if (x.approval !== null) { const a = object(x.approval, "definitionRevision definitionHash authorizationGeneration approvedBy source"); provenance(a.approvedBy); source(a.source, "project-check:"); } });
  return validateCheckCatalog(o as unknown as ProjectCheckCatalogView, project, revision, null);
}
async function context(v: unknown, request: IntegrationCheckSelectionReadRequest): Promise<IntegrationCheckSelectionContext> {
  require(request.kind === "context"); const r = request.request, o = object(v, "candidate scope catalog current nonAtomic executionAvailable");
  const candidate = await validateCandidateReceipt(o.candidate, r.candidateRequest);
  require(candidate.record.candidateId === r.candidateId && candidate.record.revision === r.expectedCandidateRevision && candidate.record.mergeDigest === r.expectedMergeDigest && candidate.record.outcome === "clean" && o.nonAtomic === true);
  const scope = option(o.scope, candidateScope), catalog = strictCatalog(o.catalog, candidate.record.request.selection.expectedProjectId, r.expectedProjectRevision), current = option(o.current, x => validateCheckSelectionReceipt(x));
  if (scope) require(scope.expectedProjectRevision === r.expectedProjectRevision && sameCheckSelection(scope.selection, candidate.record.request.selection) && scope.approvedPlanRevision === candidate.record.request.approvedPlanRevision && scope.approvedPlanHash === candidate.record.request.approvedPlanHash);
  if (current) require(current.binding.projectId === catalog.projectId && current.binding.candidateId === r.candidateId && current.record.request.expectedMergeDigest === r.expectedMergeDigest && sameCheckSelection(current.record.candidateSource, candidate.source));
  return { candidate, scope, catalog, current, nonAtomic: true, executionAvailable: inert(o.executionAvailable) };
}
export async function validateCheckSelectionRead(v: unknown, request: IntegrationCheckSelectionReadRequest): Promise<IntegrationCheckSelectionReadView> {
  const o = object(v, "request revision phase inFlight result executionAvailable"), actual = checkSelectionReadRequest(o.request); require(sameCheckSelection(actual, request));
  const phase = choice(o.phase, ["running", "complete", "unavailable", "retired"]), inFlight = bool(o.inFlight), revision = integer(o.revision);
  require(inFlight === (phase === "running") && (phase === "running" ? revision === 1 : phase === "retired" ? revision === 3 : revision === 2));
  let result: IntegrationCheckSelectionReadView["result"] = null;
  if (o.result !== null) {
    require(phase === "complete");
    if (request.kind === "context") { const x = object(o.result, "kind context"); require(x.kind === "context"); result = { kind: "context", context: await context(x.context, request) }; }
    else { const x = object(o.result, "kind receipt"); require(x.kind === "eligibility"); const receipt = validateCheckSelectionReceipt(x.receipt); require(sameCheckSelection(receipt.binding, request.request.binding)); result = { kind: "eligibility", receipt }; }
  }
  require((result !== null) === (phase === "complete")); return { request: actual, revision, phase, inFlight, result, executionAvailable: inert(o.executionAvailable) };
}
export function validateCheckSelectionOperation(v: unknown, request: SelectIntegrationChecks): IntegrationCheckSelectionOperation {
  const o = object(v, "request revision phase inFlight receipt retryAvailable executionAvailable"), actual = checkSelectionRequest(o.request); require(sameCheckSelection(actual, request));
  const phase = choice(o.phase, ["saving", "saved", "unconfirmed"]), receipt = option(o.receipt, x => validateCheckSelectionReceipt(x, request));
  const result = { request: actual, revision: integer(o.revision), phase, inFlight: bool(o.inFlight), receipt, retryAvailable: bool(o.retryAvailable), executionAvailable: inert(o.executionAvailable) };
  require(result.inFlight === (phase === "saving") && result.retryAvailable === (phase === "unconfirmed") && (receipt !== null) === (phase === "saved")); return result;
}
export function validateCheckSelectionLookup(v: unknown, request: SelectIntegrationChecks): IntegrationCheckSelectionLookup {
  const o = object(v, "request attempt operation receipt executionAvailable"), actual = checkSelectionRequest(o.request); require(sameCheckSelection(actual, request));
  const receipt = option(o.receipt, x => validateCheckSelectionReceipt(x, request)), attempt = choice(o.attempt, ["inFlight", "terminal", "unseen"]);
  const operation = option(o.operation, v => { const s = object(v, "revision phase inFlight retryAvailable"); return { revision: integer(s.revision), phase: choice(s.phase, ["saving", "saved", "unconfirmed"]), inFlight: bool(s.inFlight), retryAvailable: bool(s.retryAvailable) }; });
  require((operation !== null) === (attempt !== "unseen"));
  if (operation) require(operation.inFlight === (attempt === "inFlight") && operation.inFlight === (operation.phase === "saving") && operation.retryAvailable === (operation.phase === "unconfirmed") && (operation.phase !== "saved" || receipt !== null));
  return { request: actual, attempt, operation, receipt, executionAvailable: inert(o.executionAvailable) };
}
/** Local native status revisions never overwrite immutable core selection revisions. */
export function newerSelectionStatus<T extends { revision: number; inFlight: boolean }>(previous: T | null, next: T): boolean {
  if (!previous) return true;
  if (next.revision < previous.revision) return false;
  // Duplicate is historical ACK presentation, not a changed native status.
  const semantic = (v: unknown): unknown => Array.isArray(v) ? v.map(semantic) : v && typeof v === "object"
    ? Object.fromEntries(Object.entries(v).map(([k, x]) => [k, k === "duplicate" && typeof x === "boolean" ? false : semantic(x)])) : v;
  require(next.revision !== previous.revision || sameCheckSelection(semantic(previous), semantic(next)));
  return next.revision > previous.revision;
}
