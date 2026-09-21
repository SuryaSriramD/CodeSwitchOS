import { describe, expect, it } from "vitest";
import type { IntegrationCheckSelectionOperation, IntegrationCheckSelectionReadRequest, SelectIntegrationChecks } from "@codeswitchos/shared";
import wire from "./__fixtures__/integration-check-selection-desktop-wire.json";
import { checkSelectionBinding, checkSelectionRequest, newerSelectionStatus, validateCheckSelectionLookup,
  validateCheckSelectionOperation, validateCheckSelectionRead, validateCheckSelectionReceipt } from "./integration-check-selection-validation";
const clone = <T,>(x: T): T => structuredClone(x), j = wire.journey;
const request = j.request as SelectIntegrationChecks;
const readRequest = j.contextRequest as IntegrationCheckSelectionReadRequest;
describe("strict required-check metadata validation", () => {
  it("accepts the actual native request, saved receipt, context and eligibility shapes", async () => {
    expect(checkSelectionRequest(request)).toEqual(request); expect(validateCheckSelectionOperation(j.saved, request)).toEqual(j.saved);
    expect(validateCheckSelectionLookup(j.lookup, request)).toEqual(j.lookup);
    expect(await validateCheckSelectionRead(j.context, readRequest)).toEqual(j.context);
    expect(await validateCheckSelectionRead(j.inspection, j.inspectRequest as IntegrationCheckSelectionReadRequest)).toEqual(j.inspection);
  });
  it("requires nullable fields explicitly and rejects unknown output fields", async () => {
    const missing = clone(j.saved) as Record<string, unknown>; delete missing.receipt; expect(() => validateCheckSelectionOperation(missing, request)).toThrow();
    expect(() => validateCheckSelectionOperation({ ...j.saved, canApply: false }, request)).toThrow();
    const read = clone(j.retired) as Record<string, unknown>; delete read.result; await expect(validateCheckSelectionRead(read, readRequest)).rejects.toThrow();
    expect(() => validateCheckSelectionLookup({ ...j.lookup, cancelAvailable: false }, request)).toThrow();
  });
  it("distinguishes required-list revision from the nested original team selection revision", () => {
    expect(request.expectedSelectionRevision).toBe(0); expect(request.selection.expectedSelectionRevision).toBeGreaterThan(0);
    const bad = clone(j.saved); bad.receipt.record.request.expectedSelectionRevision = request.selection.expectedSelectionRevision;
    expect(() => validateCheckSelectionOperation(bad, request)).toThrow();
  });
  it("rejects unsafe integers and an unrepresentable next selection revision", () => {
    expect(() => checkSelectionRequest({ ...request, expectedProjectRevision: Number.MAX_SAFE_INTEGER + 1 })).toThrow();
    expect(() => checkSelectionRequest({ ...request, expectedSelectionRevision: Number.MAX_SAFE_INTEGER })).toThrow();
    expect(() => checkSelectionBinding({ ...j.saved.receipt.binding, revision: 1.5 })).toThrow();
  });
  it("requires one to thirty-two unique ordered checks from one catalog revision", () => {
    expect(() => checkSelectionRequest({ ...request, checks: [] })).toThrow();
    expect(() => checkSelectionRequest({ ...request, checks: Array(33).fill(request.checks[0]) })).toThrow();
    expect(() => checkSelectionRequest({ ...request, checks: [request.checks[0], request.checks[0]] })).toThrow();
    const bad = clone(request); bad.checks[1].catalogRevision += 1; expect(() => checkSelectionRequest(bad)).toThrow();
    expect(checkSelectionRequest({ ...request, checks: [...request.checks].reverse() }).checks).toEqual([...request.checks].reverse());
  });
  it("rejects mismatched immutable request, project, candidate and command bindings", () => {
    for (const field of ["projectId", "candidateId", "commandId"] as const) {
      const bad = clone(j.saved.receipt); bad.binding[field] = "10000000-0000-4000-8000-000000000099";
      expect(() => validateCheckSelectionReceipt(bad, request)).toThrow();
    }
    const bad = clone(j.saved.receipt); bad.record.request.checks.reverse(); expect(() => validateCheckSelectionReceipt(bad, request)).toThrow();
  });
  it("rejects invented execution availability at every authority-neutral level", async () => {
    expect(() => validateCheckSelectionOperation({ ...j.saved, executionAvailable: true }, request)).toThrow();
    const bad = clone(j.saved.receipt); bad.record.executionAvailable = true; expect(() => validateCheckSelectionReceipt(bad)).toThrow();
    await expect(validateCheckSelectionRead({ ...j.context, executionAvailable: true }, readRequest)).rejects.toThrow();
  });
  it("rejects Worker definitions or missing exact User approval provenance", () => {
    const worker = clone(j.saved.receipt); worker.record.definitions[0].definition.target = "worker"; expect(() => validateCheckSelectionReceipt(worker)).toThrow();
    const actor = clone(j.saved.receipt); actor.record.definitions[0].approvedBy.actor = "supervisor"; expect(() => validateCheckSelectionReceipt(actor)).toThrow();
    const absent = clone(j.saved.receipt) as unknown as { record: { definitions: Record<string, unknown>[] } }; delete absent.record.definitions[0].approvalSource;
    expect(() => validateCheckSelectionReceipt(absent)).toThrow();
  });
  it("authenticates candidate payload and original request in a context response", async () => {
    const bad = clone(j.context); bad.result.context.candidate.record.request.commandId = "10000000-0000-4000-8000-000000000099";
    await expect(validateCheckSelectionRead(bad, readRequest)).rejects.toThrow();
    const altered = clone(j.context); altered.result.context.candidate.record.mergeDigest = "f".repeat(64);
    await expect(validateCheckSelectionRead(altered, readRequest)).rejects.toThrow();
  });
  it("rejects context catalog, project and scope revision mismatches", async () => {
    const catalog = clone(j.context); catalog.result.context.catalog.projectRevision += 1; await expect(validateCheckSelectionRead(catalog, readRequest)).rejects.toThrow();
    const scope = clone(j.context); scope.result.context.scope!.expectedProjectRevision += 1; await expect(validateCheckSelectionRead(scope, readRequest)).rejects.toThrow();
    const unknown = clone(j.context) as unknown as { result: { context: { catalog: Record<string, unknown> } } }; unknown.result.context.catalog.ready = true;
    await expect(validateCheckSelectionRead(unknown, readRequest)).rejects.toThrow();
  });
  it("accepts terminal retired identity only at revision three with no result", async () => {
    expect(await validateCheckSelectionRead(j.retired, readRequest)).toEqual(j.retired);
    await expect(validateCheckSelectionRead({ ...j.retired, revision: 2 }, readRequest)).rejects.toThrow();
    await expect(validateCheckSelectionRead({ ...j.retired, result: j.context.result }, readRequest)).rejects.toThrow();
    await expect(validateCheckSelectionRead({ ...j.retired, inFlight: true }, readRequest)).rejects.toThrow();
  });
  it("requires exact tagged read identity and exact eligibility binding", async () => {
    const changed = clone(j.retired); changed.request.request.readId = "10000000-0000-4000-8000-000000000099";
    await expect(validateCheckSelectionRead(changed, readRequest)).rejects.toThrow();
    const inspect = clone(j.inspection); inspect.result.receipt.binding.digest = "f".repeat(64);
    await expect(validateCheckSelectionRead(inspect, j.inspectRequest as IntegrationCheckSelectionReadRequest)).rejects.toThrow();
  });
  it("rejects saved-with-null, running-with-receipt and unseen-with-operation states", () => {
    expect(() => validateCheckSelectionOperation({ ...j.saved, receipt: null }, request)).toThrow();
    expect(() => validateCheckSelectionOperation({ ...j.saved, phase: "saving", inFlight: true }, request)).toThrow();
    expect(() => validateCheckSelectionLookup({ ...j.lookup, receipt: null }, request)).toThrow();
    expect(() => validateCheckSelectionLookup({ ...j.lookup, attempt: "unseen" }, request)).toThrow();
  });
  it("local monotonic revisions ignore older status and reject equal-revision mutations", () => {
    const previous = j.saved as IntegrationCheckSelectionOperation;
    expect(newerSelectionStatus(previous, { ...previous, revision: previous.revision - 1 })).toBe(false);
    expect(() => newerSelectionStatus(previous, { ...previous, phase: "unconfirmed", receipt: null, retryAvailable: true })).toThrow();
    expect(newerSelectionStatus(previous, { ...clone(previous), receipt: { ...previous.receipt!, duplicate: !previous.receipt!.duplicate } })).toBe(false);
  });
});
