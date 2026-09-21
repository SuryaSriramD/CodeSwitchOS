import { describe, expect, it } from "vitest";
import broker from "./__fixtures__/supervisor-dispatch-broker.json";
import selectionWire from "./__fixtures__/supervisor-review-selection.json";
import type { SupervisorReviewSelectionPage } from "@codeswitchos/shared";
import registry from "./__fixtures__/supervisor-dispatch-registry.json";
import {
  mergeSupervisorDispatch, mergeSupervisorTurn, validateSupervisorDispatch,
  validateSupervisorRequest, validateSupervisorRequests, validateSupervisorTurn,
  validateSupervisorTurns, validateSupervisorSelectionPage,
} from "./supervisor-dispatch-validation";

describe("supervisor strict response validation", () => {
  it("accepts the actual blocked broker response and explicit Stop without claiming readiness", () => {
    const request = validateSupervisorRequest(broker.prepareRequest);
    expect(validateSupervisorDispatch(broker.blocked, request).live).toBe(false);
    expect(validateSupervisorDispatch(broker.blockedAfterStop, request).stopRequested).toBe(true);
    expect(validateSupervisorRequests(broker.requests)).toHaveLength(1);
    expect(validateSupervisorTurns(broker.turns)).toEqual([]);
  });
  it("accepts separately labelled synthetic registry confirmation facts", () => {
    expect(registry.synthetic).toBe(true);
    expect(validateSupervisorTurn(registry.turnWaiting).confirmAvailable).toBe(true);
    expect(validateSupervisorTurn(registry.turnConfirming).confirmation).toEqual(registry.confirmationInput);
    expect(validateSupervisorTurn(registry.turnAfterStop).quiescenceVerified).toBe(false);
  });
  it.each(["actor", "profileId", "input", "recipient"])("rejects renderer %s authority fields", field => {
    expect(() => validateSupervisorRequest({ ...broker.prepareRequest, [field]: "forged" })).toThrow();
  });
  it("rejects request revision and purpose substitution", () => {
    const other = structuredClone(broker.blocked); ++other.request.expectedTeamRevision;
    expect(() => validateSupervisorDispatch(other, validateSupervisorRequest(broker.prepareRequest))).toThrow();
    expect(() => validateSupervisorRequest({ ...broker.prepareRequest, purpose: { type: "review", triggerId: "", expectedDecisionRevision: 0 } })).toThrow();
  });
  it.each(["requestId", "projectId", "teamId", "runnerInstance"])("rejects malformed turn %s identity", key => {
    const value = structuredClone(registry.turnWaiting);
    (value.request as Record<string, unknown>)[key] = "not-a-uuid";
    expect(() => validateSupervisorTurn(value)).toThrow();
  });
  it("accepts full safe timestamp range but refuses unsafe integers", () => {
    expect(validateSupervisorTurn({ ...registry.turnWaiting, expiresAtMs: Number.MAX_SAFE_INTEGER }).expiresAtMs).toBe(Number.MAX_SAFE_INTEGER);
    expect(() => validateSupervisorTurn({ ...registry.turnWaiting, expiresAtMs: Number.MAX_SAFE_INTEGER + 1 })).toThrow();
  });
  it.each([
    { quiescenceVerified: true }, { confirmAvailable: true, stopRequested: true },
    { confirmAvailable: true, chargeExposure: "metered" }, { confirmationAcknowledged: true },
    { inputBytes: 65537 }, { executionAvailable: true },
  ])("rejects impossible or extra turn flags %j", delta => {
    expect(() => validateSupervisorTurn({ ...registry.turnWaiting, ...delta })).toThrow();
  });
  it("supports truthful setup failure without inventing input digests", () => {
    const value = { ...registry.turnWaiting, phase: "reconciliationRequired", reviewDigest: "", frameDigest: "", inputPreview: "", inputBytes: 0, expiresAtMs: 0, confirmAvailable: false };
    expect(validateSupervisorTurn(value).reviewDigest).toBe("");
    expect(() => validateSupervisorTurn({ ...value, inputBytes: 1 })).toThrow();
  });
  it("rejects changed confirmation and duplicate or oversized histories", () => {
    expect(() => validateSupervisorTurn({ ...registry.turnConfirming, confirmation: { ...registry.confirmationInput, reviewDigest: "a".repeat(64) } })).toThrow();
    expect(() => validateSupervisorRequests([broker.blocked, broker.blocked])).toThrow();
    expect(() => validateSupervisorTurns(Array(65).fill(registry.turnWaiting))).toThrow();
  });
  it("preserves phase, Stop and acknowledgment across late earlier replies", () => {
    const stopped = validateSupervisorTurn({ ...registry.turnAfterStop, confirmationAcknowledged: true });
    const merged = mergeSupervisorTurn(stopped, validateSupervisorTurn(registry.turnWaiting));
    expect(merged.phase).toBe("reconciliationRequired");
    expect(merged.stopRequested).toBe(true);
    expect(merged.confirmationAcknowledged).toBe(true);
    expect(merged.confirmAvailable).toBe(false);
    expect(mergeSupervisorDispatch(validateSupervisorDispatch(broker.blockedAfterStop), validateSupervisorDispatch(broker.blocked)).stopRequested).toBe(true);
  });
  it("rejects altered immutable input even in a later status", () => {
    const waiting = validateSupervisorTurn(registry.turnWaiting);
    expect(() => mergeSupervisorTurn(waiting, validateSupervisorTurn({ ...registry.turnConfirming, inputPreview: "substituted" }))).toThrow();
  });
});

// Synthetic structural mutations of the prior real page. Actual dependency
// producer bytes are tested separately in supervisor-dispatch-wire.test.ts.
describe("dependency review reason structure", () => {
  const reasons = ["requiredInputSelectedObserved", "selectedProducerSupersededObserved", "dependencySelectionReaffirmedObserved", "requiredInputWithdrawnObserved", "requiredInputInvalidatedObserved"] as const;
  it.each(reasons)("accepts %s only as observed original dependency evidence", reason => {
    const page = structuredClone(selectionWire.page) as SupervisorReviewSelectionPage;
    page.entries[0].evidence[0].reason = reason;
    page.entries[0].evidence[0].source.eventKind = "artifactDependencyChanged";
    const accepted = validateSupervisorSelectionPage(page, page.request, page.recipient);
    expect(accepted.entries[0].evidence[0].reason).toBe(reason);
    expect(accepted.executionAvailable).toBe(false);
    expect(accepted.readOnly).toBe(true);
    page.entries[0].evidence[0].source.eventKind = "nativeDispatchObserved";
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient)).toThrow();
  });
  it("keeps legacy backfill backlog independent of the monotonic fresh cursor", () => {
    const page = structuredClone(selectionWire.page) as SupervisorReviewSelectionPage;
    page.triggerProgress.hasMore = true;
    page.triggerProgress.observedQueueBound = page.triggerProgress.scannedThrough;
    expect(validateSupervisorSelectionPage(page, page.request, page.recipient).triggerProgress.hasMore).toBe(true);
  });
  it.each(["dependencyValidated", "dependencyRefreshed", "dependencyReady", "requiredInputSelected"])("rejects invented %s outcome authority", reason => {
    const page = structuredClone(selectionWire.page);
    page.entries[0].evidence[0].reason = reason;
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient as SupervisorReviewSelectionPage["recipient"])).toThrow();
  });
});

// Explicit synthetic structural mutations, not producer or execution evidence.
describe("check-command review reason structure", () => {
  it.each(["checkCommandExitZeroObserved", "checkCommandFailedObserved", "checkCommandInterruptedObserved", "checkCommandUnknownObserved"] as const)("accepts %s only with the exact check source kind", reason => {
    const page = structuredClone(selectionWire.page) as SupervisorReviewSelectionPage;
    const evidence = page.entries[0].evidence[0];
    evidence.reason = reason; evidence.source.eventKind = "integrationCheckProgress";
    evidence.source.projectionKey = "integration.check.batch.v1.11111111-1111-4111-8111-111111111111";
    evidence.source.commandId = "integration-check:11111111-1111-4111-8111-111111111111:003";
    expect(validateSupervisorSelectionPage(page, page.request, page.recipient).entries[0].evidence[0].reason).toBe(reason);
    evidence.source.eventKind = "artifactDependencyChanged";
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient)).toThrow();
  });
  it.each(["checksPassed", "candidateValidated", "checkCommandExitZero", "workerQuestionObserved"])("rejects invented %s authority or unavailable producer", reason => {
    const page = structuredClone(selectionWire.page); page.entries[0].evidence[0].reason = reason;
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient as SupervisorReviewSelectionPage["recipient"])).toThrow();
  });
});

// Synthetic structural changes to a real page; original worker/session producer
// behavior is covered by encrypted Rust service fixtures, not this page clone.
describe("worker input request observation structure", () => {
  it("accepts only an observed native source with no execution authority", () => {
    const page = structuredClone(selectionWire.page) as SupervisorReviewSelectionPage;
    const evidence = page.entries[0].evidence[0];
    evidence.reason = "workerInputRequestedObserved";
    evidence.source.eventKind = "nativeDispatchObserved";
    const read = validateSupervisorSelectionPage(page, page.request, page.recipient);
    expect(read.entries[0].evidence[0].reason).toBe("workerInputRequestedObserved");
    expect(read.readOnly).toBe(true);
    expect(read.executionAvailable).toBe(false);
    evidence.source.eventKind = "integrationCheckProgress";
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient)).toThrow();
  });
  it.each(["workerQuestionAnswered", "permissionGranted", "workerResumed"])("rejects invented %s result", reason => {
    const page = structuredClone(selectionWire.page);
    page.entries[0].evidence[0].reason = reason;
    expect(() => validateSupervisorSelectionPage(page, page.request, page.recipient as SupervisorReviewSelectionPage["recipient"])).toThrow();
  });
});
