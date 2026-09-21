import type { CheckDefinition, CheckDefinitionVersion, CheckStatus, ProjectCheckCatalogView, ProjectCheckHistoryPage, ProjectCheckMutationRequest, ProjectCheckReceipt } from "@codeswitchos/shared";

export const id = (n: number) => `00000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
export const project = id(1); export const checkId = id(2);
export const definition = (): CheckDefinition => ({ title: "Unit tests", purpose: "Check the package", kind: "test", program: "pnpm",
  args: ["test", "--", "path with spaces", ""], relativeCwd: ".", timeoutMs: 60_000, target: "worker", requiredEnvironmentNames: ["CI"], network: "denied" });
export const version = (revision = 1, catalogRevision = revision): CheckDefinitionVersion => ({ revision, hash: revision.toString(16).padStart(64, "0"), definition: definition(),
  proposedBy: { actor: "user", coreInstance: id(3), coreGeneration: 1 },
  source: { commandId: `project-check:${id(1000 + catalogRevision)}`, eventId: id(2000 + catalogRevision), eventSequence: catalogRevision * 10, revision: catalogRevision } });
export function catalog(status: CheckStatus | "empty" = "draft", revision = 1): ProjectCheckCatalogView {
  const catalogRevision = status === "empty" ? 0 : status === "approved" ? revision + 1 : status === "disabled" ? revision + 2 : status === "revoked" ? revision + 3 : revision;
  return { projectId: project, projectRevision: 7, catalogRevision, checks: status === "empty" ? [] : [{ checkId, status, authorizationGeneration: catalogRevision, version: version(revision),
    approval: status === "approved" ? { definitionRevision: revision, definitionHash: version(revision).hash, authorizationGeneration: catalogRevision,
      approvedBy: { actor: "user", coreInstance: id(3), coreGeneration: 1 },
      source: { commandId: `project-check:${id(1000 + catalogRevision)}`, eventId: id(2000 + catalogRevision), eventSequence: catalogRevision * 10, revision: catalogRevision } } : null }],
    limits: { checks: 32, versionsPerCheck: 64, historyPage: 16, definitionBytes: 8192 }, executionAvailable: false };
}
export function receipt(request: ProjectCheckMutationRequest, previousGeneration = 1): ProjectCheckReceipt {
  const op = request.operation; const proposed = op.kind === "propose"; const next = request.expectedCatalogRevision + 1;
  const def = proposed ? op.expectedDefinitionRevision + 1 : op.definitionRevision;
  return { commandId: request.commandId, projectId: request.expectedProjectId, checkId: op.checkId, catalogRevision: next,
    definitionRevision: def, definitionHash: proposed ? version(def).hash : op.definitionHash, authorizationGeneration: previousGeneration + 1,
    status: proposed ? "draft" : op.kind === "approve" ? "approved" : op.kind === "disable" ? "disabled" : "revoked", operation: op.kind,
    source: { commandId: `project-check:${request.commandId}`, eventId: id(3000 + next), eventSequence: next * 10, revision: next }, duplicate: false, executionAvailable: false };
}
export function history(before = 2, current = before - 1): ProjectCheckHistoryPage {
  const revisions = Array.from({ length: Math.min(16, before - 1) }, (_, n) => before - 1 - n); const last = revisions.at(-1)!;
  return { projectId: project, checkId, items: revisions.map(n => ({ version: version(n), revoked: false, current: n === current })),
    nextBeforeRevision: last > 1 ? last : null, executionAvailable: false };
}
