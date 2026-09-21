import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import wire from "./__fixtures__/application-run-desktop-wire.json";
import type { ApplicationRunReadView, ApplicationRunHistorySummary, ApplicationRunStepPage } from "@codeswitchos/shared";
import { validateRunRead, validateRunStepPage } from "./application-runs-validation";

describe("actual encrypted journal to desktop Rust wire", () => {
  it("retains exact raw producer bytes and distinct native mapping provenance", () => {
    const raw = readFileSync(resolve(process.cwd(), "src-tauri/fixtures/application-run-core-wire.json"));
    expect(createHash("sha256").update(raw).digest("hex")).toBe("8291eb42c7c4aa77615cd73f684ba7c758db6e2304648dbdadef29216ff28dc6");
    expect(wire.mapping).toEqual({ kind: "rustDesktopMapperOfActualCoreWire", coreSha256: "8291eb42c7c4aa77615cd73f684ba7c758db6e2304648dbdadef29216ff28dc6", nativeIpcExecuted: false, readIdsAndTimesAreAdapterLabels: true });
    expect(wire.provenance).toEqual({ kind: "privateEncryptedTemporaryCheckout", productionApplyAvailable: false, restoresOwner: false, claimsChecksConsentOrQuiescence: false });
    expect(wire.cases).toHaveLength(11);
  });
  it("distinguishes claim-before-entry and actual unsaved observation without inventing durable effects", () => {
    const result = [];
    for (const name of ["claimSavedBeforeTokenEntry", "actualStageObservationNotCommitted"]) {
      const c = wire.cases.find(c => c.name === name)!;
      const history = c.history as unknown as ApplicationRunReadView;
      const h = (validateRunRead(history, history, "runHistory").result as { summary: ApplicationRunHistorySummary; }).summary;
      const steps = c.steps as unknown as ApplicationRunReadView, page = c.stepPage as unknown as ApplicationRunStepPage;
      const request = { ...steps, historyReadId: h.historyReadId, after: 0 };
      const read = validateRunRead(steps, request, "runSteps", h); if (read.result?.kind !== "runSteps") throw new Error("actual steps");
      const entry = validateRunStepPage(page, request, h, read.result.summary).entries[0];
      expect(entry.observationPending).toBe(true); expect(entry.observation).toBeNull(); result.push(entry);
    }
    expect(result[0].claim).not.toBeNull(); expect(result[1].claim).not.toBeNull();
  });
  it("retains observed created-directory metadata and honest created-path Unknown", () => {
    const c = wire.cases.find(c => c.name === "completedDisplaceAndParents")!;
    const page = c.stepPage as unknown as ApplicationRunStepPage;
    const parents = page.entries.filter(e => e.claim?.kind === "createParent"); expect(parents.length).toBeGreaterThan(0);
    for (const entry of parents) { const observed = entry.observation!.openedDirectoryMetadata!; expect(observed).not.toBeNull(); expect(typeof observed.identity.inode).toBe("string"); expect(observed.mode).toBeGreaterThan(0); expect(Number.isInteger(observed.uid)).toBe(true); expect(entry.observation!.directoryCreationIdentityProven).toBe(false); }
    const comparison = c.classificationPage as unknown as { entries: { kind: string; }[]; canResume: boolean; provesEffectExecution: boolean; };
    expect(comparison.entries.some(e => e.kind === "unknown")).toBe(true); expect(comparison.canResume).toBe(false); expect(comparison.provesEffectExecution).toBe(false);
  });
});
