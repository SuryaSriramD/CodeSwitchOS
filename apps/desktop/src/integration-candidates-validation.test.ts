import { describe, expect, it } from "vitest";
import { clean, conflict, inputs, request, creation, project, artifacts, id, receipt } from "./integration-candidates-test-fixtures";
import {
  validateCandidateInputs, validateCandidateArtifacts, validateCandidateReceipt, validateCandidateCreation,
  validateCandidateLookup, validateCandidateHistory, validateInspectionSummary, validateInspectionPage, validateInspectionFile,
} from "./integration-candidates-validation";

describe("candidate boundaries", () => {
  it("preserves approved plan titles with LF/TAB and Unicode but rejects other controls", () => {
    const v = inputs(); expect(validateCandidateInputs(v, project)).toEqual(v);
    v.assignments[0].title += "\u0000"; expect(() => validateCandidateInputs(v, project)).toThrow();
  });
  it("rejects a retargeted project, scope or unknown readiness field", () => {
    expect(() => validateCandidateInputs(inputs(), id(80))).toThrow();
    const v = inputs(); v.scope!.selection.expectedProjectId = id(80);
    expect(() => validateCandidateInputs(v, project)).toThrow();
    expect(() => validateCandidateInputs({ ...inputs(), ready: true }, project)).toThrow();
  });
  it("requires contiguous exact versions and matching producer workspace", () => {
    const i = inputs(), a = i.assignments[0], r = { scope: i.scope!, assignmentId: a.assignmentId, assignmentGeneration: a.assignmentGeneration, beforeRevision: null };
    const page = artifacts(r); expect(validateCandidateArtifacts(page, r, a)).toEqual(page);
    page.items[1].workspaceId = id(80); expect(() => validateCandidateArtifacts(page, r, a)).toThrow();
  });
  it("rejects changed request hash and clean/conflict contradictions", async () => {
    const v = structuredClone(clean.summary.receipt); v.record.request.expectedTeamRevision++;
    await expect(validateCandidateReceipt(v)).rejects.toThrow();
    const bad = structuredClone(conflict.summary.receipt); bad.record.outcome = "clean";
    await expect(validateCandidateReceipt(bad)).rejects.toThrow();
  });
  it("requires original command provenance before a saved receipt", async () => {
    const v = structuredClone(clean.summary.receipt); v.source.commandId = `integration-candidate:${id(80)}:${request.commandId}`;
    await expect(validateCandidateReceipt(v)).rejects.toThrow();
  });
  it("rejects impossible saved/live and pending-without-owner states", async () => {
    const saved = creation(request, { phase: "saved", receipt: await receipt() });
    await expect(validateCandidateCreation(saved, request)).rejects.toThrow();
    await expect(validateCandidateCreation(creation(request, { phase: "persistencePending", inFlight: false, ownerRetained: false, error: "pending" }), request)).rejects.toThrow();
  });
  it("keeps Stop sticky and terminal owners non-reactivatable", async () => {
    const stopped = creation(request, { revision: 2, stopRequested: true });
    await expect(validateCandidateCreation(creation(request, { revision: 3 }), request, stopped)).rejects.toThrow();
    const ended = creation(request, { revision: 2, phase: "failed", inFlight: false, ownerRetained: false, error: "failed" });
    await expect(validateCandidateCreation(creation(request, { revision: 3 }), request, ended)).rejects.toThrow();
  });
  it("allows Stop visibility during actual preparing or a pending save", async () => {
    const pending = creation(request, { phase: "persistencePending", inFlight: false, error: "pending", stopRequested: true });
    expect(await validateCandidateCreation(pending, request)).toEqual(pending);
  });
  it("rejects absence labelled terminal while the original owner remains retained", async () => {
    await expect(validateCandidateLookup({ request, attempt: "terminal", receipt: null, creation: creation() }, request)).rejects.toThrow();
  });
  it("binds history to the original project and exact pinned index", async () => {
    const r = { projectId: project, expectedIndexRevision: null, after: 0, limit: 16 };
    const page = { items: [await receipt()], indexRevision: 1, nextAfter: null };
    expect(await validateCandidateHistory(page, r)).toEqual(page);
    await expect(validateCandidateHistory(page, { ...r, projectId: id(80) })).rejects.toThrow();
    await expect(validateCandidateHistory(page, { ...r, expectedIndexRevision: 2 })).rejects.toThrow();
  });
  it("rejects optimistic execution and changed inspector receipt", async () => {
    await expect(validateInspectionSummary({ ...clean.summary, executionAvailable: true }, clean.summary.receipt)).rejects.toThrow();
    const v = structuredClone(clean.summary); v.receipt.record.mergeDigest = "a".repeat(64);
    await expect(validateInspectionSummary(v, clean.summary.receipt)).rejects.toThrow();
  });
  it("rejects path or mode changes even when the old entry ID is retained", async () => {
    const v = structuredClone(clean.page); v.entries[0].path = "other.txt";
    await expect(validateInspectionPage(v, clean.summary, 0)).rejects.toThrow();
    const f = structuredClone(clean.textFile); f.entry.merged!.executable = !f.entry.merged!.executable;
    await expect(validateInspectionFile(f, clean.summary, clean.textFile.entry)).rejects.toThrow();
  });
  it("rejects same-length text drift and text relabelled binary/oversized", async () => {
    const f = structuredClone(clean.textFile); f.sides.merged.text = f.sides.merged.text!.replace("updated", "Updated");
    await expect(validateInspectionFile(f, clean.summary, clean.textFile.entry)).rejects.toThrow();
    const bad = structuredClone(clean.binaryFile); bad.sides.merged.kind = "tooLarge";
    await expect(validateInspectionFile(bad, clean.summary, clean.binaryFile.entry)).rejects.toThrow();
  });
  it("rejects extra replies, stale digests, skipped pages and duplicate entries", async () => {
    await expect(validateInspectionPage({ ...clean.page, extra: 1 }, clean.summary, 0)).rejects.toThrow();
    await expect(validateInspectionPage({ ...clean.page, inspectionDigest: "a".repeat(64) }, clean.summary, 0)).rejects.toThrow();
    await expect(validateInspectionPage(clean.page, clean.summary, 1)).rejects.toThrow();
    const v = structuredClone(clean.page); v.entries.push(v.entries[0]);
    await expect(validateInspectionPage(v, clean.summary, 0)).rejects.toThrow();
  });
});
