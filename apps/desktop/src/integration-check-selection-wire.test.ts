import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import type { IntegrationCheckSelectionReadRequest, SelectIntegrationChecks } from "@codeswitchos/shared";
import wire from "./__fixtures__/integration-check-selection-desktop-wire.json";
import { validateCheckSelectionLookup, validateCheckSelectionOperation, validateCheckSelectionRead, validateCheckSelectionReceipt } from "./integration-check-selection-validation";

describe("actual Rust required-check selection wire", () => {
  it("preserves both original raw producer files byte-for-byte with separate provenance", () => {
    const cases = [
      ["supersession", "96e567460b821561016fa9841a982d93d400e13394a1f82d63da13cca3581d12"],
      ["revocation", "09c8b703e3d49e9374815211720448cb01ba208d4ce484a40eee3ab3a4461af3"],
    ];
    for (const [kind, expected] of cases) {
      const bytes = readFileSync(resolve(process.cwd(), `src-tauri/fixtures/integration-check-selection-core-${kind}.json`));
      expect(createHash("sha256").update(bytes).digest("hex")).toBe(expected);
      const raw = JSON.parse(bytes.toString()); expect(raw.schemaVersion).toBe(1); expect(raw.sourceTest).toBeTruthy(); expect(raw.provenance).toBeTruthy();
      const mapped = wire.mapped[kind as keyof typeof wire.mapped];
      for (const [key, view] of Object.entries(mapped)) {
        expect(view.receipt).toEqual(raw[key]); expect(validateCheckSelectionReceipt(raw[key])).toEqual(raw[key]);
        expect(validateCheckSelectionOperation(view, view.request as SelectIntegrationChecks)).toEqual(view);
      }
    }
  });
  it("consumes actual native context save lookup eligibility and terminal retired read output", async () => {
    const j = wire.journey;
    expect(wire.schemaVersion).toBe(1); expect(wire.provenance.executionAvailable).toBe(false);
    expect(wire.provenance.mapping).toBe("actualCoreProducerReceiptsNativeDtoSerialization");
    expect(wire.provenance.journey).toBe("actualEncryptedServiceAndNativeBrokerWithSyntheticVolumeBackend");
    expect(await validateCheckSelectionRead(j.context, j.contextRequest as IntegrationCheckSelectionReadRequest)).toEqual(j.context);
    expect(validateCheckSelectionOperation(j.saved, j.request as SelectIntegrationChecks)).toEqual(j.saved);
    expect(validateCheckSelectionLookup(j.lookup, j.request as SelectIntegrationChecks)).toEqual(j.lookup);
    expect(await validateCheckSelectionRead(j.inspection, j.inspectRequest as IntegrationCheckSelectionReadRequest)).toEqual(j.inspection);
    expect(await validateCheckSelectionRead(j.retired, j.contextRequest as IntegrationCheckSelectionReadRequest)).toEqual(j.retired);
  });
  it("keeps superseded and revoked historical order distinct from current eligibility", () => {
    const s = wire.mapped.supersession, r = wire.mapped.revocation;
    expect(s.firstReceipt.receipt.record).toEqual(s.reopenedOldReceipt.receipt.record);
    expect(s.firstReceipt.receipt.record.request.checks.map(p => p.checkId)).toEqual([...s.secondReceipt.receipt.record.request.checks].reverse().map(p => p.checkId));
    expect(s.currentHead.receipt.record).toEqual(s.secondReceipt.receipt.record);
    expect(r.originalReceipt.receipt.record).toEqual(r.historicalAckAfterDisableAndStop.receipt.record);
    const raw = JSON.parse(readFileSync(resolve(process.cwd(), "src-tauri/fixtures/integration-check-selection-core-revocation.json"), "utf8"));
    expect(raw.disabledInspectionError.sampleKind).toBe("actualError"); expect(raw.stoppedInspectionError.sampleKind).toBe("actualError");
    expect(r.savedHeadAfterDisableAndStop.executionAvailable).toBe(false);
  });
});
