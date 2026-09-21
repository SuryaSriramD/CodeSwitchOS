import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import type { InboxRecipient, ProductionPlanView, SupervisorReviewSelectionPage, SupervisorReviewSelectionRequest } from "@codeswitchos/shared";
import broker from "./__fixtures__/supervisor-dispatch-broker.json";
import registry from "./__fixtures__/supervisor-dispatch-registry.json";
import { validateSupervisorDispatch, validateSupervisorRequests, validateSupervisorTurns, validateSupervisorTurn, validateSupervisorSelectionPage } from "./supervisor-dispatch-validation";

describe("actual supervisor Rust serialization", () => {
  it.each([
    ["broker", 2634, "afbe0bd21ff088b5bea66e32e0d89aaed963494b1ae099c5d7886b15dd8de160"],
    ["registry", 4317, "4f1e295ca0cab4ffde0b86e805b5194b22173147ca42cc64341a9e66b204893a"],
  ])("preserves exact %s producer bytes", (name, length, hash) => {
    const bytes = readFileSync(resolve(process.cwd(), `src/__fixtures__/supervisor-dispatch-${name}.json`));
    expect(bytes.byteLength).toBe(length);
    expect(createHash("sha256").update(bytes).digest("hex")).toBe(hash);
  });
  it("reads actual empty-registration blocked history and same-command Stop recovery", () => {
    expect(broker.provenance).toBe("actual-empty-registration-broker");
    const first = validateSupervisorDispatch(broker.blocked);
    const retry = validateSupervisorDispatch(broker.blockedExactRetry, first.request);
    expect(retry.requestId).toBe(first.requestId);
    expect(retry.stopRequested).toBe(true);
    expect(validateSupervisorRequests(broker.requests)).toEqual([retry]);
    expect(validateSupervisorTurns(broker.turns)).toEqual([]);
  });
  it("keeps registry confirmation wire explicitly synthetic without native qualification", () => {
    expect(registry.synthetic).toBe(true);
    expect(registry.provenance).toBe("private-registry-fixture-no-native-owner");
    const waiting = validateSupervisorTurn(registry.turnWaiting), confirming = validateSupervisorTurn(registry.turnConfirming), stopped = validateSupervisorTurn(registry.turnAfterStop);
    expect(waiting.request).toEqual(confirming.request);
    expect(confirming.confirmation).toEqual(registry.confirmationInput);
    expect(stopped.stopRequested).toBe(true);
    expect(stopped.quiescenceVerified).toBe(false);
  });
  it("consumes the actual encrypted selection reader output against its independent current plan", () => {
    // This file is copied only after the real Rust service test emits it. No
    // placeholder data or Python-composed producer envelope is accepted.
    const wire = selectionWire();
    const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-review-selection.json"));
    expect(bytes.byteLength).toBe(9604);
    expect(createHash("sha256").update(bytes).digest("hex")).toBe("886e9ac4d9ad2b630290dcaeda8b872b64c0a7aa15c04ce0e399c3c798d317f7");
    expect(wire.syntheticRuntimeEvidence).toBe(true);
    const page = validateSupervisorSelectionPage(wire.page, wire.request, selectionRecipient(wire.plan));
    expect(page.entries).toHaveLength(1);
    expect(page.entries[0].evidence).toHaveLength(2);
    expect(page.entries[0].unresolvedSequences).toHaveLength(2);
    expect(page.executionAvailable).toBe(false);
    expect(page.readOnly).toBe(true);
    expect(page.request.selection.expectedProjectId).toBe(wire.plan.projectId);
    expect(page.request.expectedTeamRevision).toBe(wire.plan.team?.revision);
  });
  it("rejects source-shaped recipient and evidence substitutions in the real selection page", () => {
    const wire = selectionWire(), recipient = selectionRecipient(wire.plan);
    const generation = structuredClone(wire.page); ++generation.recipient.generation;
    expect(() => validateSupervisorSelectionPage(generation, wire.request, recipient)).toThrow();
    const source = structuredClone(wire.page); source.entries[0].evidence[0].source.eventDigest = "not-a-digest";
    expect(() => validateSupervisorSelectionPage(source, wire.request, recipient)).toThrow();
    const ordinal = structuredClone(wire.page); ++ordinal.entries[0].ordinal;
    expect(() => validateSupervisorSelectionPage(ordinal, wire.request, recipient)).toThrow();
    expect(wire.page.entries[0].ordinal).toBe(1);
  });
});

function selectionWire() {
  return JSON.parse(readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-review-selection.json"), "utf8")) as {
    syntheticRuntimeEvidence: boolean; plan: ProductionPlanView;
    request: SupervisorReviewSelectionRequest; page: SupervisorReviewSelectionPage;
  };
}
function selectionRecipient(plan: ProductionPlanView): InboxRecipient {
  const team = plan.team!, approved = team.approved!;
  return { projectId: team.projectId, conversationId: team.conversationId, teamId: team.teamId, approvedPlanRevision: approved.revision, approvedPlanHash: approved.contentHash, role: "supervisor", agentId: team.supervisorId, generation: team.supervisorGeneration, assignmentId: null, parentAgentId: null, parentGeneration: null };
}

// Populated only by the opt-in successful encrypted Rust service test. The
// verification driver pins the copied bytes in its complete source manifest.
describe("actual dependency-trigger Rust serialization", () => {
  function dependencyWire() {
    const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-dependency-triggers.json"));
    expect(bytes.byteLength).toBeLessThan(256 * 1024);
    return JSON.parse(bytes.toString("utf8")) as {
      provenance: string; nativeQualification: boolean; executionAvailable: boolean;
      plan: ProductionPlanView; request: SupervisorReviewSelectionRequest; page: SupervisorReviewSelectionPage;
      receipt: { created: { evidence: SupervisorReviewSelectionPage["entries"][number]["evidence"]; executionAvailable: boolean } };
      dependencyEntries: { sequence: number; update: { updateId: string; source: unknown; evidenceKind: string } }[];
    };
  }
  it("reads all five original dependency command reasons without creating execution claims", () => {
    const wire = dependencyWire();
    expect(wire.provenance).toBe("encrypted-dependency-receipts-synthetic-filesystem-no-native-provider");
    expect(wire.nativeQualification).toBe(false); expect(wire.executionAvailable).toBe(false);
    const page = validateSupervisorSelectionPage(wire.page, wire.request, selectionRecipient(wire.plan));
    const evidence = page.entries[0].evidence;
    expect([...new Set(evidence.map(e => e.reason))].sort()).toEqual([
      "dependencySelectionReaffirmedObserved", "requiredInputInvalidatedObserved", "requiredInputSelectedObserved", "requiredInputWithdrawnObserved", "selectedProducerSupersededObserved",
    ]);
    expect(evidence).toHaveLength(6);
    expect(evidence).toEqual(wire.receipt.created.evidence);
    expect(page.readOnly).toBe(true); expect(page.executionAvailable).toBe(false);
    expect(wire.receipt.created.executionAvailable).toBe(false); expect(page.entries[0].latestAttempt).toBeNull();
  });
  it("retains exact original typed inbox sources and unresolved sequence membership", () => {
    const wire = dependencyWire(), page = validateSupervisorSelectionPage(wire.page, wire.request, selectionRecipient(wire.plan));
    const evidence = page.entries[0].evidence;
    expect(page.entries[0].unresolvedSequences).toEqual(wire.dependencyEntries.map(e => e.sequence));
    for (const [i, e] of evidence.entries()) {
      expect({ sequence: e.sequence, updateId: e.updateId, source: e.source }).toEqual({ sequence: wire.dependencyEntries[i].sequence, updateId: wire.dependencyEntries[i].update.updateId, source: wire.dependencyEntries[i].update.source });
      expect(wire.dependencyEntries[i].update.evidenceKind).toBe("observed");
      expect(e.source.eventKind).toBe("artifactDependencyChanged");
    }
  });
  it("rejects synthetic validation or execution substitutions in the real dependency page", () => {
    const wire = dependencyWire(), changed = structuredClone(wire.page);
    (changed.entries[0].evidence[0] as { reason: string }).reason = "dependencyValidated";
    expect(() => validateSupervisorSelectionPage(changed, wire.request, selectionRecipient(wire.plan))).toThrow();
    expect(() => validateSupervisorSelectionPage({ ...wire.page, executionAvailable: true }, wire.request, selectionRecipient(wire.plan))).toThrow();
  });
});

// File is supplied only by the successful encrypted fixed-child Rust exporter.
// Its hash and original logs are pinned by the component's frontend checkpoint.
describe("actual check-command observation serialization", () => {
  it("consumes all four real outcomes without positive check or runtime authority", () => {
    const wire = JSON.parse(readFileSync(resolve(process.cwd(), "src/__fixtures__/supervisor-check-observations.json"), "utf8"));
    expect(wire.provenance).toBe("encrypted-original-check-journals-fixed-child-synthetic-runtime-no-native-qualification");
    expect(wire.nativeQualification).toBe(false); expect(wire.executionAvailable).toBe(false);
    expect(wire.cases).toHaveLength(4);
    const reasons = ["checkCommandExitZeroObserved", "checkCommandFailedObserved", "checkCommandInterruptedObserved", "checkCommandUnknownObserved"];
    wire.cases.forEach((c: { page: SupervisorReviewSelectionPage; selectionRequest: SupervisorReviewSelectionRequest; recipient: InboxRecipient; record: { results: { candidateValidated: boolean; descendantQuiescenceVerified: boolean; workspaceReconciled: boolean }[] }; entry: { update: { source: unknown } }; discovery: { checkDiscovery: { scannedKeys: number; disposition: string }; executionAvailable: boolean } }, i: number) => {
      const page = validateSupervisorSelectionPage(c.page, c.selectionRequest, c.recipient);
      const evidence = page.entries.flatMap(e => e.evidence).filter(e => e.source.eventKind === "integrationCheckProgress");
      expect(evidence).toHaveLength(1); expect(evidence[0].reason).toBe(reasons[i]);
      expect(evidence[0].source).toEqual(c.entry.update.source);
      expect(page.executionAvailable).toBe(false); expect(page.readOnly).toBe(true);
      expect(c.record.results).toHaveLength(1); expect(c.record.results[0].candidateValidated).toBe(false);
      expect(c.record.results[0].descendantQuiescenceVerified).toBe(false); expect(c.record.results[0].workspaceReconciled).toBe(false);
      expect(c.discovery.checkDiscovery.scannedKeys).toBe(1); expect(c.discovery.checkDiscovery.disposition).toBe("routed");
    });
  });
});
