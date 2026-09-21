import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { reviewWire as wire } from "./application-reviews-wire-fixtures";
import {
  acceptNewerReceipt, validateClassificationPage, validateReviewHistory,
  validateReviewOperation, validateReviewPage, validateReviewRead, validateReviewReceipt,
} from "./application-reviews-validation";

const expected = (value: typeof wire.open) => ({ request: value.request, readId: value.readId });
const ready = wire.ready.receipt!;
const manifest = ready.manifestDigest!;

describe("actual saved-review native wire", () => {
  it("preserves the exact producer envelope bytes and eleven fields", () => {
    const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/application-review-desktop.json"));
    expect(bytes.byteLength).toBe(17_079);
    expect(createHash("sha256").update(bytes).digest("hex")).toBe("63e7a4cf512ca576f66c7c96fa4935c7a5f778d1841c895f72c1faa5cdb7910a");
    expect(Object.keys(wire).sort()).toEqual([
      "classification", "classificationPage", "history", "inspection", "intent", "missingInspection",
      "open", "page", "planned", "ready", "request",
    ]);
  });
  it("authenticates actual Intent, Planned and Ready identities without synthesizing phases", () => {
    const intent = validateReviewReceipt(wire.intent, wire.request);
    const planned = validateReviewReceipt(wire.planned, wire.request);
    const finished = validateReviewOperation(wire.ready, wire.request);
    expect([intent.revision, planned.revision, finished.receipt?.revision]).toEqual([1, 2, 3]);
    expect(acceptNewerReceipt(intent, planned)).toEqual(wire.planned);
    expect(acceptNewerReceipt(planned, finished.receipt)).toEqual(ready);
    expect(finished.ownerRetained).toBe(false);
    expect(finished.applicationAvailable).toBe(false);
  });
  it("reads complete and genuinely missing source blobs without confusing planned-stream authentication", () => {
    const complete = validateReviewRead(wire.inspection, expected(wire.inspection), "inspect", manifest);
    const missing = validateReviewRead(wire.missingInspection, expected(wire.missingInspection), "inspect", manifest);
    if (complete.result?.kind !== "inspect" || missing.result?.kind !== "inspect") throw new Error("wrong actual inspection kind");
    expect(complete.result.inspection.blobs.every(b => b.status === "verified")).toBe(true);
    expect(missing.result.inspection.blobs.filter(b => b.status === "missing")).toHaveLength(1);
    // The producer removed a source-capture blob; the separate planned streams
    // remain authenticated. Do not rewrite that true flag to fit a UI fixture.
    expect(missing.result.inspection.plannedStreamsAuthenticated).toBe(true);
    expect(missing.result.inspection.ownerAvailable).toBe(false);
  });
  it("accepts actual metadata, decimal identities and caller-accessible attribute framing", () => {
    const opened = validateReviewRead(wire.open, expected(wire.open), "open", manifest);
    const page = validateReviewPage(wire.page, { request: wire.request, manifestDigest: manifest, after: 0 }, ready);
    expect(opened.result?.kind === "open" && opened.result.summary.currentInputsAvailable).toBe(true);
    expect(page.changes.map(c => c.path)).toEqual(["app.txt", "new.bin"]);
    expect(page.changes[0].before?.identity).toEqual(wire.page.changes[0].before?.identity);
    expect(typeof page.changes[0].before?.identity.inode).toBe("string");
    expect(page.changes[0].before?.callerAccessibleXattrs).toEqual(wire.page.changes[0].before?.callerAccessibleXattrs);
    expect(page.changes[1].before).toBeNull();
    expect(page.nextAfter).toBeNull();
  });
  it("accepts actual frozen classification with no effect or resume permission", () => {
    const value = validateReviewRead(wire.classification, expected(wire.classification), "classify", manifest);
    if (value.result?.kind !== "classify") throw new Error("wrong actual classification kind");
    const summary = value.result.summary;
    const page = validateClassificationPage(wire.classificationPage, {
      request: wire.request, manifestDigest: manifest, readId: wire.classification.readId, after: 0,
    }, summary);
    expect(summary.counts.before).toBe(2);
    expect(page.entries.map(e => e.kind)).toEqual(["before", "before"]);
    expect(page.entries[1].target).toBeNull();
    expect(page.canResume).toBe(false);
    expect(page.provesEffectExecution).toBe(false);
  });
  it("discovers the actual original request from authenticated project history", () => {
    const page = validateReviewHistory(wire.history, { projectId: wire.request.projectId, cursorToken: null, limit: 16 });
    expect(page.entries[0].receipt).toEqual(ready);
    expect(page.entries[0].receipt?.request).toEqual(wire.request);
    expect(page.scannedKeys).toBe(1);
    expect(page.nonAtomic).toBe(true);
  });
  it("rejects source-shaped substitutions without changing the retained original wire", () => {
    const page = structuredClone(wire.page);
    page.changes[0].before!.identity.inode = "060562292";
    expect(() => validateReviewPage(page, { request: wire.request, manifestDigest: manifest, after: 0 }, ready)).toThrow();
    const comparison = structuredClone(wire.classificationPage);
    comparison.readId = wire.open.readId;
    if (wire.classification.result?.kind !== "classify") throw new Error("wrong actual classification kind");
    const summary = wire.classification.result.summary;
    expect(() => validateClassificationPage(comparison, {
      request: wire.request, manifestDigest: manifest, readId: wire.classification.readId, after: 0,
    }, summary)).toThrow();
    expect(wire.page.changes[0].before!.identity.inode).not.toBe(page.changes[0].before!.identity.inode);
  });
});
