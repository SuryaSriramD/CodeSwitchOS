import { describe, expect, it } from "vitest";
import { clean, conflict, limits, pages } from "./integration-candidates-test-fixtures";
import { validateCandidateReceipt, validateInspectionSummary, validateInspectionPage, validateInspectionFile } from "./integration-candidates-validation";

describe("actual encrypted core candidate inspection wire", () => {
  for (const [name, wire] of Object.entries({ clean, conflict, limits, pages })) {
    it(`authenticates exact ${name} receipt and inspection envelope`, async () => {
      expect(await validateCandidateReceipt(wire.summary.receipt)).toEqual(wire.summary.receipt);
      expect(await validateInspectionSummary(wire.summary, wire.summary.receipt)).toEqual(wire.summary);
    });
  }
  it("verifies every clean changed path digest and exact BOM/CRLF text bytes", async () => {
    expect(await validateInspectionPage(clean.page, clean.summary, 0)).toEqual(clean.page);
    const value = await validateInspectionFile(clean.textFile, clean.summary, clean.textFile.entry);
    expect(value).toEqual(clean.textFile);
    expect(value.sides.merged.text).toContain("\ufeff");
    expect(value.sides.merged.text).toContain("\r\n");
    expect(value.sides.merged.text).toContain("λ");
  });
  it("exposes binary fingerprints without inventing text", async () => {
    const value = await validateInspectionFile(clean.binaryFile, clean.summary, clean.binaryFile.entry);
    expect(value).toEqual(clean.binaryFile);
    expect(value.sides.merged.kind).toBe("binary");
    expect(value.sides.merged.text).toBeNull();
  });
  it("keeps conflict and independent changed paths without a partial combined tree", async () => {
    expect(await validateInspectionPage(conflict.page, conflict.summary, 0)).toEqual(conflict.page);
    for (const f of [conflict.conflictFile, conflict.independentFile]) {
      expect(await validateInspectionFile(f, conflict.summary, f.entry)).toEqual(f);
      expect(f.sides.merged.kind).toBe("absent");
    }
    expect(conflict.conflictFile.entry.change).toBe("conflict");
  });
  it("distinguishes exact 64 KiB, oversized and control-containing content", async () => {
    for (const f of [limits.limitFile, limits.largeFile, limits.controlFile]) {
      expect(await validateInspectionFile(f, limits.summary, f.entry)).toEqual(f);
    }
    expect(limits.limitFile.sides.merged.kind).toBe("text");
    expect(limits.largeFile.sides.merged.kind).toBe("tooLarge");
    expect(limits.controlFile.sides.merged.kind).toBe("binary");
  });
  it("binds consecutive pages to the exact frozen digest and UTF-8 path order", async () => {
    expect(await validateInspectionPage(pages.first, pages.summary, 0)).toEqual(pages.first);
    expect(await validateInspectionPage(pages.last, pages.summary, pages.first.nextAfter!, pages.first.entries.at(-1)?.path)).toEqual(pages.last);
    expect(pages.first.entries).toHaveLength(64);
    expect(pages.last.nextAfter).toBeNull();
  });
});
