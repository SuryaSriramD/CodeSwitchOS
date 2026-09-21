import { describe, expect, it } from "vitest";
import type { SetWorkerToolScope, WorkerToolScopeContext, WorkerToolScopeReceipt, WorkerToolScopeRules } from "@codeswitchos/shared";
import { validateToolScopeContext, validateToolScopeHistory, validateToolScopeLookup, validateToolScopeReceipt, validateToolScopeRequest,
  validateToolScopeRules, validateToolScopeStatus, sameToolScopeReceipt } from "./worker-tool-scope-validation";

// Synthetic boundary inputs only; actual producer compatibility has its own wire suite.
const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const digest = (n = 1) => n.toString(16).padStart(64, "0");
function contextFixture(): WorkerToolScopeContext {
  const identity = { jobId: id(1), projectId: id(2), conversationId: id(3), teamId: id(4), workspaceId: id(5),
    captureId: id(6), snapshotId: digest(6), captureDigest: digest(7), assignmentId: id(8), assignmentGeneration: 1,
    approvedPlanRevision: 2, approvedPlanHash: digest(9), provider: "codex" as const, originalJobDigest: digest(10) };
  return { request: { jobId: identity.jobId, expectedJobRevision: 3 }, identity,
    binding: { identity, observedJobRevision: 3, projectRevision: 2, selectionRevision: 1, teamRevision: 4,
      accountBindingId: null, accountGeneration: null, admissionPolicyRevision: null, digest: digest(11) },
    projectName: "Original project", conversationTitle: "Original conversation", assignmentTitle: "Implement parser",
    current: null, saveAvailable: true, revokeAvailable: false, unavailableReason: null,
    qualificationAvailable: false, executionAvailable: false };
}
const rules: WorkerToolScopeRules = { commands: { maxCommandBytes: 128 }, fileChanges: null };
function requestFixture(context = contextFixture(), command = 20): SetWorkerToolScope {
  if (!context.binding) throw new Error("synthetic binding required");
  return { commandId: id(command), binding: structuredClone(context.binding), expectedRevision: context.current?.record.revision ?? 0,
    operation: { kind: "set", rules: structuredClone(rules) } };
}
function receiptFixture(request = requestFixture()): WorkerToolScopeReceipt {
  const revision = request.expectedRevision + 1;
  return { record: { scopeId: request.binding.identity.workspaceId, revision, request: structuredClone(request),
    coreInstance: id(30), coreGeneration: 1, state: request.operation.kind === "set" ? "active" : "revoked" },
    source: { commandId: `worker-tool-scope:${request.binding.identity.workspaceId}:${request.commandId}`,
      eventId: id(40 + revision), eventSequence: revision + 100, revision },
    digest: digest(100 + revision), duplicate: false, executionAvailable: false };
}

describe("worker tool scope strict validation", () => {
  it("accepts conditional User choices and SHA snapshot identity without qualification", () => {
    const context = contextFixture();
    expect(validateToolScopeContext(context, context.request)).toEqual(context);
    expect(validateToolScopeRequest(requestFixture())).toEqual(requestFixture());
    expect(context.binding?.accountBindingId).toBeNull();
    expect(context.executionAvailable).toBe(false);
  });
  it("rejects UUID snapshot substitution and mismatched current identity", () => {
    const wrongSnapshot = contextFixture(); wrongSnapshot.identity.snapshotId = id(6);
    expect(() => validateToolScopeContext(wrongSnapshot, wrongSnapshot.request)).toThrow();
    const wrongReceipt = contextFixture(); wrongReceipt.current = receiptFixture();
    wrongReceipt.current.record.request.binding.identity.jobId = id(99);
    expect(() => validateToolScopeContext(wrongReceipt, wrongReceipt.request)).toThrow();
  });
  it("requires explicit null fields and rejects unknown authority fields", () => {
    const context = contextFixture();
    const missing = { ...context } as Partial<WorkerToolScopeContext>; delete missing.binding;
    expect(() => validateToolScopeContext(missing, context.request)).toThrow();
    expect(() => validateToolScopeContext({ ...context, nativeQualified: true }, context.request)).toThrow();
    expect(() => validateToolScopeContext({ ...context, qualificationAvailable: true }, context.request)).toThrow();
    expect(() => validateToolScopeContext({ ...context, executionAvailable: true }, context.request)).toThrow();
  });
  it("binds save availability to actual binding and requires bounded assignment label", () => {
    const context = contextFixture();
    for (const delta of [{ saveAvailable: false }, { binding: null }, { assignmentTitle: undefined }, { assignmentTitle: "界".repeat(86) }])
      expect(() => validateToolScopeContext({ ...context, ...delta }, context.request)).toThrow();
    expect(validateToolScopeContext({ ...context, assignmentTitle: "界".repeat(85) }, context.request).assignmentTitle).toHaveLength(85);
  });
  it("keeps revoke available for original active scope after eligibility loss", () => {
    const context = contextFixture(); context.current = receiptFixture(); context.binding = null;
    context.saveAvailable = false; context.revokeAvailable = true; context.unavailableReason = "Original scope only";
    expect(validateToolScopeContext(context, context.request).revokeAvailable).toBe(true);
    context.current.record.state = "revoked";
    expect(() => validateToolScopeContext(context, context.request)).toThrow();
  });
  it("rejects empty rules and enforces exact canonical file choices and byte bounds", () => {
    for (const candidate of [
      { commands: null, fileChanges: null }, { commands: { maxCommandBytes: 0 }, fileChanges: null },
      { commands: { maxCommandBytes: 32769 }, fileChanges: null },
      { commands: null, fileChanges: { allowed: ["update", "add"], maxFiles: 1, maxTotalDiffBytes: 1 } },
      { commands: null, fileChanges: { allowed: ["add", "add"], maxFiles: 1, maxTotalDiffBytes: 1 } },
      { commands: null, fileChanges: { allowed: ["symlink"], maxFiles: 1, maxTotalDiffBytes: 1 } },
      { commands: null, fileChanges: { allowed: ["add"], maxFiles: 33, maxTotalDiffBytes: 1 } },
      { commands: null, fileChanges: { allowed: ["add"], maxFiles: 1, maxTotalDiffBytes: 32769 } },
    ]) expect(() => validateToolScopeRules(candidate)).toThrow();
    const maximum = { commands: { maxCommandBytes: 32768 }, fileChanges: { allowed: ["add", "update", "delete"], maxFiles: 32, maxTotalDiffBytes: 32768 } };
    expect(validateToolScopeRules(maximum)).toEqual(maximum);
  });
  it("rejects unsafe counters and mismatched nullable account pairs", () => {
    const context = contextFixture();
    for (const binding of [{ ...context.binding!, teamRevision: Number.MAX_SAFE_INTEGER + 1 },
      { ...context.binding!, accountBindingId: id(50), accountGeneration: null },
      { ...context.binding!, accountBindingId: null, accountGeneration: 1 }]) {
      expect(() => validateToolScopeRequest({ ...requestFixture(), binding })).toThrow();
    }
  });
  it("binds receipt revision source and full original request without a lifetime64 cap", () => {
    const request = requestFixture(); request.expectedRevision = 1000;
    const receipt = receiptFixture(request);
    expect(validateToolScopeReceipt(receipt, request).record.revision).toBe(1001);
    for (const wrong of [
      { ...receipt, source: { ...receipt.source, commandId: request.commandId } },
      { ...receipt, source: { ...receipt.source, revision: 999 } },
      { ...receipt, record: { ...receipt.record, scopeId: id(77) } },
      { ...receipt, record: { ...receipt.record, state: "revoked" } },
    ]) expect(() => validateToolScopeReceipt(wrong, request)).toThrow();
    expect(() => validateToolScopeReceipt(receipt, { ...request, operation: { kind: "revoke" } })).toThrow();
  });
  it("reserves the final safe revision for revocation without imposing a lifetime count", () => {
    const request = requestFixture(); request.expectedRevision = Number.MAX_SAFE_INTEGER - 1;
    expect(() => validateToolScopeRequest(request)).toThrow();
    request.operation = { kind: "revoke" };
    const receipt = receiptFixture(request); receipt.source.eventId = id(90); receipt.source.eventSequence = Number.MAX_SAFE_INTEGER;
    expect(validateToolScopeReceipt(receipt, request).record.revision).toBe(Number.MAX_SAFE_INTEGER);
    request.expectedRevision = Number.MAX_SAFE_INTEGER;
    expect(() => validateToolScopeRequest(request)).toThrow();
  });
  it("allows duplicate annotation only while rejecting same-revision changed receipt", () => {
    const original = receiptFixture();
    expect(sameToolScopeReceipt(original, { ...original, duplicate: true })).toBe(true);
    const previous = { ...contextFixture(), current: original, revokeAvailable: true };
    const changed = { ...previous, current: { ...original, digest: digest(90) } };
    expect(() => validateToolScopeContext(changed, changed.request, previous)).toThrow();
    expect(() => validateToolScopeContext(contextFixture(), previous.request, previous)).toThrow();
  });
  it("requires literal null lookup absence and every native envelope field", () => {
    const request = requestFixture();
    expect(validateToolScopeLookup({ request, receipt: null, conflict: null, inFlight: false }, request).receipt).toBeNull();
    for (const receipt of [false, 0, undefined, {}])
      expect(() => validateToolScopeLookup({ request, receipt, conflict: null, inFlight: false }, request)).toThrow();
    expect(() => validateToolScopeLookup({ request, receipt: null, inFlight: false }, request)).toThrow();
    expect(() => validateToolScopeStatus({ request, operation: undefined }, request)).toThrow();
  });
  it("distinguishes authenticated same-command conflict from changed-request success", () => {
    const request = requestFixture(); const original = receiptFixture();
    request.operation = { kind: "set", rules: { commands: { maxCommandBytes: 200 }, fileChanges: null } };
    const lookup = { request, receipt: null, conflict: original, inFlight: false };
    expect(validateToolScopeLookup(lookup, request).conflict).toEqual(original);
    expect(() => validateToolScopeLookup({ ...lookup, receipt: original, conflict: null }, request)).toThrow();
    expect(() => validateToolScopeLookup({ ...lookup, conflict: receiptFixture(request) }, request)).toThrow();
    const other = structuredClone(original); other.record.request.binding.identity.jobId = id(99);
    expect(() => validateToolScopeLookup({ ...lookup, conflict: other }, request)).toThrow();
  });
  it("rejects verified absence paired with running receipt or conflict facts", () => {
    const request = requestFixture(), receipt = receiptFixture(request);
    const operation = { request, revision: 3, inFlight: false, receipt: null, conflict: null, verifiedAbsent: true };
    expect(validateToolScopeStatus({ request, operation }, request).operation?.verifiedAbsent).toBe(true);
    for (const delta of [{ inFlight: true }, { receipt }, { revision: 0 }])
      expect(() => validateToolScopeStatus({ request, operation: { ...operation, ...delta } }, request)).toThrow();
    expect(validateToolScopeStatus({ request, operation: { ...operation, verifiedAbsent: false, inFlight: true, receipt } }, request).operation?.inFlight).toBe(true);
  });
  it("validates original history pins and refuses cursor repetition or duplicate revisions", () => {
    const context = contextFixture(), receipt = receiptFixture();
    const request = { jobId: context.identity.jobId, after: null, limit: 8 };
    const page = { request, identity: context.identity, items: [receipt], nextCursor: "opaque", historicalDataOnly: true, executionAvailable: false };
    expect(validateToolScopeHistory(page, request, context.identity).items).toHaveLength(1);
    expect(() => validateToolScopeHistory({ ...page, items: [receipt, receipt] }, request, context.identity)).toThrow();
    const next = { ...request, after: "opaque" };
    expect(() => validateToolScopeHistory({ ...page, request: next }, next, context.identity)).toThrow();
    expect(() => validateToolScopeHistory({ ...page, identity: { ...context.identity, teamId: id(99) } }, request, context.identity)).toThrow();
  });
  it("rejects raw pages beyond requested row count and history-only authority flags", () => {
    const context = contextFixture(), request = { jobId: context.identity.jobId, after: null, limit: 1 };
    const page = { request, identity: context.identity, items: [], nextCursor: null, historicalDataOnly: true, executionAvailable: false };
    expect(() => validateToolScopeHistory({ ...page, historicalDataOnly: false }, request, context.identity)).toThrow();
    expect(() => validateToolScopeHistory({ ...page, items: [receiptFixture(), receiptFixture()] }, request, context.identity)).toThrow();
    expect(() => validateToolScopeHistory({ ...page, nextCursor: "x" }, request, context.identity)).toThrow();
  });
});
