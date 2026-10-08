import { describe, expect, it } from "vitest";
import type { FileEvidenceSearchResult } from "@codeswitchos/shared";
import { exact, id, request, results } from "./file-evidence-test-fixtures";
import { validateFileEvidenceSearch, validateFileEvidenceRead } from "./file-evidence-validation";
describe("file evidence boundaries", () => {
  it("returns bounded inert copies bound to the complete original observation", () => {
    const raw = results(), found = validateFileEvidenceSearch(raw, request); raw.matches[0].path = "changed";
    expect(found.matches[0].path).toBe("result.txt"); expect(validateFileEvidenceRead(exact(), found.matches[0], 0).executionAvailable).toBe(false);
  });
  const malformed: [string, (v: FileEvidenceSearchResult) => void][] = [
    ["foreign scope", v => { v.matches[0].reference.projectId = id(9); }],
    ["wrong original", v => { v.matches[0].reference.requestId = id(9); }],
    ["invented phase", v => { (v.matches[0] as unknown as Record<string, unknown>).phase = "settled"; }],
    ["positive authority", v => { (v as unknown as Record<string, unknown>).executionAvailable = true; }],
    ["unknown fields", v => { (v.matches[0] as unknown as Record<string, unknown>).permit = {}; }],
    ["duplicate event", v => { v.matches.push(structuredClone(v.matches[0])); }],
    ["partial reference", v => { (v.matches[0].reference as unknown as Record<string, unknown>).sourceDigest = "missing"; }],
    ["unexpected destination", v => { v.matches[0].destination = "other.txt"; }],
    ["unbounded path", v => { v.matches[0].path = "x".repeat(4097); }],
  ];
  it.each(malformed)("refuses %s before showing private evidence", (_, mutate) => { const raw = results(); mutate(raw); expect(() => validateFileEvidenceSearch(raw, request)).toThrow(); });
  it("binds filters and exact lifecycle/content to the selected original", () => {
    expect(() => validateFileEvidenceSearch(results(), { ...request, requestId: id(99) })).toThrow();
    expect(() => validateFileEvidenceSearch(results(), { ...request, phase: "unknown" })).toThrow();
    const bad = exact(); bad.lifecycleGeneration++; expect(() => validateFileEvidenceRead(bad, results().matches[0], 0)).toThrow();
    const changed = exact(); changed.observation.path = "later.txt"; expect(() => validateFileEvidenceRead(changed, results().matches[0], 0)).toThrow();
  });
});
