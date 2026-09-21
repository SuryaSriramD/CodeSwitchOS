import { describe, expect, it } from "vitest";
import type { ApplicationRunReadView, ApplicationRunHistorySummary, ApplicationRunStepsSummary, ApplicationRunStepsRequest, ApplicationRunStepPage, ApplicationRunClassificationSummary } from "@codeswitchos/shared";
import wire from "./__fixtures__/application-run-desktop-wire.json";
import { validateRunRead, validateRunStepPage, validateRunClassificationPage, acceptRunRead } from "./application-runs-validation";
import { request, receipt, readId } from "./application-reviews-test-fixtures";
import { id } from "./integration-candidates-test-fixtures";

type Sample = { name: string; history: ApplicationRunReadView; steps: ApplicationRunReadView | null; stepPage: ApplicationRunStepPage | null; inspection: ApplicationRunReadView | null; classification: ApplicationRunReadView | null; classificationPage: unknown; };
const samples = wire.cases as unknown as Sample[];
const sample = (name = "completedExchangeAndAdd") => structuredClone(samples.find(c => c.name === name)!);
function saved(c: Sample): ApplicationRunHistorySummary {
  const result = validateRunRead(c.history, c.history, "runHistory").result;
  if (result?.kind !== "runHistory") throw new Error("fixture history");
  return result.summary;
}
function stepArgs(c = sample()): [ApplicationRunStepPage, ApplicationRunStepsRequest, ApplicationRunHistorySummary, ApplicationRunStepsSummary] {
  const h = saved(c), r = c.steps!, expected = { request: r.request, readId: r.readId, historyReadId: h.historyReadId, after: c.stepPage!.after };
  const result = validateRunRead(r, expected, "runSteps", h).result;
  if (result?.kind !== "runSteps") throw new Error("fixture steps");
  return [c.stepPage!, expected, h, result.summary];
}

describe("application journal strict wire validation", () => {
  for (const name of ["readyNoRun", "reservedNoClaims", "claimSavedBeforeTokenEntry", "actualStageObservationNotCommitted", "stoppedActualObservationPersisted", "missingRetainedMetadataBlob", "restartedDataOnlyHistory", "completedExchangeAndAdd", "olderUnverifiableSlot", "completedDisplaceAndParents", "enteredCallbackUncertainty"]) {
    it(`accepts the actual mapped Rust ${name} sample`, () => {
      const c = sample(name), h = saved(c);
      if (c.steps) expect(validateRunStepPage(...stepArgs(c))).toEqual(c.stepPage);
      if (c.inspection) expect(validateRunRead(c.inspection, { ...c.inspection, historyReadId: h.historyReadId }, "runInspect", h)).toEqual(c.inspection);
      if (c.classification) {
        const r = validateRunRead(c.classification, { ...c.classification, historyReadId: h.historyReadId }, "runClassify", h);
        const summary = (r.result as { summary: ApplicationRunClassificationSummary; }).summary;
        expect(validateRunClassificationPage(c.classificationPage, { ...r, historyReadId: h.historyReadId, manifestDigest: summary.manifestDigest, after: 0 }, summary)).toEqual(c.classificationPage);
      }
      expect(h.history?.productionAuthorized ?? false).toBe(false);
    });
  }
  it("accepts authentic saved review with no run and rejects a different original identity", () => {
    const c = sample("readyNoRun"); expect(saved(c).history).toBeNull();
    expect(() => validateRunRead(c.history, { ...c.history, request: { ...c.history.request, commandId: id(999) } }, "runHistory")).toThrow();
  });
  it("rejects positive authority and false history counters", () => {
    for (const [key, value] of [["productionAuthorized", true], ["canResume", true], ["revision", 999], ["observationCount", 999]] as const) {
      const c = sample(); if (c.history.result?.kind !== "runHistory") throw new Error("fixture");
      Object.assign(c.history.result.summary.history!, { [key]: value }); expect(() => saved(c)).toThrow();
    }
  });
  it("requires the full history token on every later read", () => {
    const c = sample(), h = saved(c);
    expect(() => validateRunRead(c.steps, { ...c.steps!, historyReadId: id(9090), after: 0 }, "runSteps", h)).toThrow();
    expect(() => validateRunRead(c.steps, { ...c.steps!, historyReadId: h.historyReadId, after: 1 }, "runSteps", h)).toThrow();
  });
  it("rejects missing nullable fields while preserving explicit null", () => {
    const base = stepArgs();
    for (const key of ["retainedName", "original", "staged", "after", "installedMode"]) {
      const args = structuredClone(base); delete (args[0].entries[0].claim as unknown as Record<string, unknown>)[key]; expect(() => validateRunStepPage(...args)).toThrow();
    }
    for (const key of ["namespaceReturnedSuccess", "openedDirectory", "openedDirectoryMetadata", "target", "retained", "failure"]) {
      const args = structuredClone(base); delete (args[0].entries[0].observation as unknown as Record<string, unknown>)[key]; expect(() => validateRunStepPage(...args)).toThrow();
    }
    expect(validateRunStepPage(...stepArgs(sample("claimSavedBeforeTokenEntry"))).entries[0].observation).toBeNull();
  });
  it("preserves full u64 decimal identities and rejects rounded numbers", () => {
    for (const invalid of [9007199254740992, "18446744073709551616", "01", "-1"]) {
      const args = stepArgs(); Object.assign(args[0].entries[0].claim!.parent, { device: invalid }); expect(() => validateRunStepPage(...args)).toThrow();
    }
    const args = stepArgs(); const entry = args[0].entries[0]; entry.claim!.parent = { device: "18446744073709551615", inode: "9007199254740993" }; entry.observation!.claim = structuredClone(entry.claim!);
    expect(validateRunStepPage(...args).entries[0].claim!.parent).toEqual(entry.claim!.parent);
  });
  it("preserves 0640 and 0600 plus execute toggles instead of assuming 0644 or 0755", () => {
    for (const mode of [0o640, 0o600, 0o740, 0o777]) { const args = stepArgs(), entry = args[0].entries[0]; entry.claim!.installedMode = mode; entry.observation!.claim = structuredClone(entry.claim!); expect(validateRunStepPage(...args).entries[0].claim!.installedMode).toBe(mode); }
    const args = stepArgs(); args[0].entries[0].claim!.installedMode = 0o1000; expect(() => validateRunStepPage(...args)).toThrow();
  });
  it("preserves unavailable slots and rejects fabricated pending observations", () => {
    const unavailable = validateRunStepPage(...stepArgs(sample("olderUnverifiableSlot"))).entries[0];
    expect(unavailable.claim).toBeNull(); expect(unavailable.observation).toBeNull(); expect(unavailable.issues).toEqual(["unverifiableClaim", "unverifiableObservation"]);
    const args = stepArgs(sample("claimSavedBeforeTokenEntry")); args[0].entries[0].observation = stepArgs()[0].entries[0].observation; expect(() => validateRunStepPage(...args)).toThrow();
  });
  it("keeps synthetic independent observations but authenticates their own claim", () => {
    // This adversarial compatibility shape is not produced by the current core.
    const args = stepArgs(), entry = args[0].entries[0]; entry.claim = null; entry.issues = ["unverifiableClaim"];
    expect(validateRunStepPage(...args).entries[0].observation).not.toBeNull();
    entry.observation!.claim.operationId = id(999); expect(() => validateRunStepPage(...args)).toThrow();
  });
  it("rejects mismatched observation claims and invented directory ownership", () => {
    const args = stepArgs(); args[0].entries[0].observation!.claim.path = "other.txt"; expect(() => validateRunStepPage(...args)).toThrow();
    const fresh = stepArgs(); Object.assign(fresh[0].entries[0].observation!, { directoryCreationIdentityProven: true }); expect(() => validateRunStepPage(...fresh)).toThrow();
  });
  it("rejects missing sequence slots and unsupported unknown fields", () => {
    const args = stepArgs(); args[0].entries.shift(); expect(() => validateRunStepPage(...args)).toThrow();
    const fresh = stepArgs(); Object.assign(fresh[0].entries[0].claim!, { rawXattrs: { secret: "not a display field" } }); expect(() => validateRunStepPage(...fresh)).toThrow();
  });
  it("accepts full safe timestamp range and rejects unsafe timestamps", () => {
    const c = sample(); if (c.history.result?.kind !== "runHistory") throw new Error("fixture");
    c.history.result.summary.completedAtUnixMs = Number.MAX_SAFE_INTEGER; expect(saved(c).completedAtUnixMs).toBe(Number.MAX_SAFE_INTEGER);
    c.history.result.summary.completedAtUnixMs = Number.MAX_SAFE_INTEGER + 1; expect(() => saved(c)).toThrow();
  });
  it("keeps terminal evidence sticky against stale or contradictory read views", () => {
    const c = sample(), finished = c.history;
    const running = { ...finished, revision: 1, phase: "running" as const, inFlight: true, result: null }; expect(acceptRunRead(finished, running)).toEqual(finished);
    expect(() => acceptRunRead(finished, { ...running, revision: finished.revision + 1 })).toThrow();
    expect(() => acceptRunRead(finished, { ...finished, stopRequested: true })).toThrow();
  });
  it("keeps existing saved-review strict result tags separate", () => {
    const value = { request, readId, kind: "runHistory", revision: 2, phase: "complete", inFlight: false, stopRequested: false, errorCode: null, applicationAvailable: false, result: { kind: "open", summary: { receipt: receipt(), currentInputsAvailable: false, ownerAvailable: false, applicationAvailable: false } } };
    expect(() => validateRunRead(value, { request, readId }, "runHistory")).toThrow();
  });
});
