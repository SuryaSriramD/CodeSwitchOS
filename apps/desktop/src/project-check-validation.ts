import type { ProjectCheckMutationRequest, CheckCatalogItem, CheckDefinition, CheckDefinitionVersion, CheckProvenance, CheckSource, ProjectCheckCatalogView, ProjectCheckHistoryPage, ProjectCheckHistoryRequest, ProjectCheckReceipt } from "@codeswitchos/shared";

const bytes = (v: string) => new TextEncoder().encode(v).length;
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const integer = (v: unknown, min = 0, max = Number.MAX_SAFE_INTEGER): v is number => Number.isSafeInteger(v) && Number(v) >= min && Number(v) <= max;
const hash = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const text = (v: unknown, max: number): v is string => typeof v === "string" && v.length <= max && bytes(v) <= max && !/[\u0000-\u001f\u007f-\u009f]/.test(v);
const statuses = ["draft", "approved", "disabled", "revoked"];
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
function valid(ok: unknown): asserts ok { if (!ok) throw new Error("Check records could not be verified"); }

export function validateCheckDefinition(d: CheckDefinition): CheckDefinition {
  valid(d && text(d.title, 120) && d.title.length > 0 && d.title.trim() === d.title && text(d.purpose, 2000)
    && ["build", "test", "lint", "custom"].includes(d.kind) && text(d.program, 512) && d.program.length > 0 && d.program.trim() === d.program
    && Array.isArray(d.args) && d.args.length <= 64 && d.args.every(a => text(a, 1024))
    && text(d.relativeCwd, 512) && (d.relativeCwd === "." || d.relativeCwd.split("/").every(p => p !== "" && p !== "." && p !== ".."))
    && integer(d.timeoutMs, 1000, 3_600_000) && ["worker", "integration"].includes(d.target) && d.network === "denied"
    && Array.isArray(d.requiredEnvironmentNames) && d.requiredEnvironmentNames.length <= 32
    && d.requiredEnvironmentNames.every(n => typeof n === "string" && /^[A-Z_][A-Z0-9_]{0,63}$/.test(n))
    && new Set(d.requiredEnvironmentNames).size === d.requiredEnvironmentNames.length);
  const result: CheckDefinition = { title: d.title, purpose: d.purpose, kind: d.kind, program: d.program, args: [...d.args],
    relativeCwd: d.relativeCwd, timeoutMs: d.timeoutMs, target: d.target, requiredEnvironmentNames: [...d.requiredEnvironmentNames], network: "denied" };
  valid(bytes(JSON.stringify(result)) <= 8192); return result;
}
function provenance(p: CheckProvenance): CheckProvenance {
  valid(p && p.actor === "user" && uuid(p.coreInstance) && integer(p.coreGeneration, 1));
  return { actor: "user", coreInstance: p.coreInstance, coreGeneration: p.coreGeneration };
}
function source(s: CheckSource): CheckSource {
  valid(s && typeof s.commandId === "string" && s.commandId.length === 50 && s.commandId.startsWith("project-check:") && uuid(s.commandId.slice(14))
    && uuid(s.eventId) && integer(s.eventSequence, 1) && integer(s.revision, 1));
  return { commandId: s.commandId, eventId: s.eventId, eventSequence: s.eventSequence, revision: s.revision };
}
function version(v: CheckDefinitionVersion): CheckDefinitionVersion {
  valid(v && integer(v.revision, 1, 64) && hash(v.hash));
  return { revision: v.revision, hash: v.hash, definition: validateCheckDefinition(v.definition), proposedBy: provenance(v.proposedBy), source: source(v.source) };
}
function item(raw: CheckCatalogItem, catalogRevision: number): CheckCatalogItem {
  valid(raw && uuid(raw.checkId) && statuses.includes(raw.status) && integer(raw.authorizationGeneration, 1, catalogRevision)
    && ((raw.status === "approved") === (raw.approval !== null)));
  const v = version(raw.version); valid(v.source.revision <= catalogRevision && v.source.revision >= v.revision && raw.authorizationGeneration >= v.revision);
  let approval: CheckCatalogItem["approval"] = null;
  if (raw.approval !== null) {
    const a = raw.approval; const s = source(a.source); const actor = provenance(a.approvedBy);
    valid(a.definitionRevision === v.revision && a.definitionHash === v.hash && a.authorizationGeneration === raw.authorizationGeneration
      && s.revision > v.source.revision && s.revision <= catalogRevision && s.eventSequence > v.source.eventSequence && s.eventId !== v.source.eventId
      && actor.coreGeneration >= v.proposedBy.coreGeneration && (actor.coreGeneration !== v.proposedBy.coreGeneration || actor.coreInstance === v.proposedBy.coreInstance));
    approval = { definitionRevision: a.definitionRevision, definitionHash: a.definitionHash, authorizationGeneration: a.authorizationGeneration, approvedBy: actor, source: s };
  }
  return { checkId: raw.checkId, status: raw.status, authorizationGeneration: raw.authorizationGeneration, version: v, approval };
}
export function validateCheckCatalog(raw: ProjectCheckCatalogView, projectId: string, projectRevision: number, previous: ProjectCheckCatalogView | null): ProjectCheckCatalogView {
  valid(raw && raw.projectId === projectId && uuid(raw.projectId) && raw.projectRevision === projectRevision && integer(raw.projectRevision)
    && integer(raw.catalogRevision) && raw.executionAvailable === false && raw.limits?.checks === 32 && raw.limits.versionsPerCheck === 64
    && raw.limits.historyPage === 16 && raw.limits.definitionBytes === 8192 && Array.isArray(raw.checks) && raw.checks.length <= 32
    && ((raw.catalogRevision === 0) === (raw.checks.length === 0)));
  const checks = raw.checks.map(c => item(c, raw.catalogRevision)); valid(new Set(checks.map(c => c.checkId)).size === checks.length);
  const result: ProjectCheckCatalogView = { projectId, projectRevision, catalogRevision: raw.catalogRevision, checks,
    limits: { checks: 32, versionsPerCheck: 64, historyPage: 16, definitionBytes: 8192 }, executionAvailable: false };
  if (previous && previous.projectId === projectId) {
    valid(result.catalogRevision >= previous.catalogRevision);
    if (result.catalogRevision === previous.catalogRevision) valid(same(result.checks, previous.checks));
    else for (const old of previous.checks) {
      const current = checks.find(c => c.checkId === old.checkId);
      valid(current && current.version.revision >= old.version.revision && current.authorizationGeneration >= old.authorizationGeneration);
      if (current.version.revision === old.version.revision) {
        valid(same(current.version, old.version));
        if (old.status === "revoked") valid(current.status === "revoked");
      } else valid(current.version.source.revision > previous.catalogRevision && current.version.source.eventSequence > old.version.source.eventSequence);
      if (!same(current, old)) valid(current.authorizationGeneration > old.authorizationGeneration);
      if (current.approval && !same(current.approval, old.approval)) {
        valid(current.approval.source.revision > previous.catalogRevision);
        if (old.approval) valid(current.approval.source.eventSequence > old.approval.source.eventSequence
          && current.approval.source.commandId !== old.approval.source.commandId && current.approval.source.eventId !== old.approval.source.eventId);
      }
    }
  }
  return result;
}
export function validateCheckReceipt(raw: ProjectCheckReceipt, request: ProjectCheckMutationRequest, previousGeneration: number): ProjectCheckReceipt {
  const op = request.operation; const status = op.kind === "propose" ? "draft" : op.kind === "approve" ? "approved" : op.kind === "disable" ? "disabled" : "revoked";
  valid(raw && raw.commandId === request.commandId && raw.projectId === request.expectedProjectId && raw.checkId === op.checkId
    && [raw.commandId, raw.projectId, raw.checkId].every(uuid) && raw.operation === op.kind && raw.status === status
    && raw.catalogRevision === request.expectedCatalogRevision + 1 && integer(raw.catalogRevision, 1)
    && raw.authorizationGeneration === previousGeneration + 1 && integer(raw.authorizationGeneration, 1)
    && raw.definitionRevision === (op.kind === "propose" ? op.expectedDefinitionRevision + 1 : op.definitionRevision)
    && integer(raw.definitionRevision, 1, 64) && hash(raw.definitionHash)
    && (op.kind === "propose" || raw.definitionHash === op.definitionHash)
    && typeof raw.duplicate === "boolean" && raw.executionAvailable === false);
  const s = source(raw.source); valid(s.commandId === `project-check:${raw.commandId}` && s.revision === raw.catalogRevision);
  return { commandId: raw.commandId, projectId: raw.projectId, checkId: raw.checkId, catalogRevision: raw.catalogRevision,
    definitionRevision: raw.definitionRevision, definitionHash: raw.definitionHash, authorizationGeneration: raw.authorizationGeneration,
    status: raw.status, operation: raw.operation, source: s, duplicate: raw.duplicate, executionAvailable: false };
}
export function validateCheckHistory(raw: ProjectCheckHistoryPage, request: ProjectCheckHistoryRequest, pinned: CheckCatalogItem): ProjectCheckHistoryPage {
  const firstRevision = (request.beforeRevision ?? pinned.version.revision + 1) - 1;
  valid(raw && raw.projectId === request.projectId && raw.checkId === request.checkId && raw.checkId === pinned.checkId
    && raw.executionAvailable === false && integer(request.limit, 1, 16) && integer(firstRevision, 1, pinned.version.revision)
    && Array.isArray(raw.items) && raw.items.length === Math.min(request.limit, firstRevision));
  const items = raw.items.map(i => {
    valid(typeof i.revoked === "boolean" && typeof i.current === "boolean"); const v = version(i.version);
    valid(v.revision < (request.beforeRevision ?? pinned.version.revision + 1) && v.revision <= pinned.version.revision
      && (!i.current || v.revision === pinned.version.revision));
    if (v.revision === pinned.version.revision) valid(same(v, pinned.version) && (pinned.status !== "revoked" || i.revoked));
    return { version: v, revoked: i.revoked, current: i.current };
  });
  valid(items.every((i, n) => i.version.revision === firstRevision - n)
    && items.filter(i => i.current).length <= 1);
  const last = items.at(-1)!.version.revision;
  valid(raw.nextBeforeRevision === (last > 1 ? last : null));
  return { projectId: raw.projectId, checkId: raw.checkId, items, nextBeforeRevision: raw.nextBeforeRevision, executionAvailable: false };
}
