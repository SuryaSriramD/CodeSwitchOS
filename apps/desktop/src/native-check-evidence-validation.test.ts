import { describe, expect, it } from "vitest";
import type { NativeCheckEvidenceReadResult, NativeCheckEvidenceSearchResult } from "@codeswitchos/shared";
import { exact, id, request, results } from "./native-check-evidence-test-fixtures";
import { validateNativeCheckRead, validateNativeCheckSearch } from "./native-check-evidence-validation";

describe("native check evidence response boundary", () => {
  it("returns an independent validated copy with original provenance and explicit omissions", () => {
    const raw = results(), found = validateNativeCheckSearch(raw, request);
    raw.matches[0].preview = "changed later";
    expect(found.matches[0].preview).toBe("Retained merged input check");
    const record = exact(), read = validateNativeCheckRead(record, found.matches[0], 0);
    record.arguments[0] = "changed";
    expect(read.arguments[0]).toBe("-c");
    expect(read.executionAvailable).toBe(false);
    expect(read.result.candidateValidated).toBe(false);
  });
  const badSearch: [string, (v: NativeCheckEvidenceSearchResult) => void][] = [
    ["foreign project", v => { v.matches[0].reference.projectId = id(99); }],
    ["duplicate event", v => { v.matches.push(structuredClone(v.matches[0])); }],
    ["missing omissions", v => { v.omissions = []; }],
    ["unbounded preview", v => { v.matches[0].preview = "x".repeat(4801); }],
    ["contradictory paging", v => { v.hasMore = true; }],
    ["unknown outcome", v => { Object.assign(v.matches[0], { outcome: "providerSaysPassed" }); }],
    ["authority", v => { Object.assign(v.matches[0], { executionAvailable: true }); }],
    ["missing field", v => { Reflect.deleteProperty(v.matches[0], "syntheticRuntime"); }],
    ["extra private field", v => { Object.assign(v.matches[0], { privateText: "omit" }); }],
    ["unknown format", v => { Object.assign(v.matches[0].reference, { format: 2 }); }],
    ["wrong original command", v => { v.matches[0].reference.commandId = id(44); }],
    ["unsafe event number", v => { v.matches[0].reference.eventSequence = Number.MAX_SAFE_INTEGER + 1; }],
  ];
  it.each(badSearch)("rejects search %s", (_, mutate) => { const raw = results(); mutate(raw); expect(() => validateNativeCheckSearch(raw, request)).toThrow(); });
  it("rejects native results outside the selected batch and outcome filters", () => {
    expect(() => validateNativeCheckSearch(results(), { ...request, batchId: id(99) })).toThrow();
    expect(() => validateNativeCheckSearch(results(), { ...request, outcome: "unknown" })).toThrow();
  });
  const badRead: [string, (v: NativeCheckEvidenceReadResult) => void][] = [
    ["changed lifecycle", v => { v.lifecycleGeneration++; }],
    ["changed original digest", v => { v.reference.sourceDigest = "c".repeat(64); }],
    ["changed result", v => { v.result.outcome = "unknown"; }],
    ["changed runtime class", v => { v.syntheticRuntime = false; }],
    ["changed title", v => { v.title = "Another check"; }],
    ["missing exit status", v => { v.result.exitCode = null; }],
    ["negative exit status", v => { v.result.exitCode = -1; }],
    ["invented result index", v => { v.result.index = 1; }],
    ["unknown termination reason", v => { Object.assign(v.result, { reason: "assumeDone" }); }],
    ["malformed output reference", v => { v.result.output!.hash = "missing"; }],
    ["authority", v => { Object.assign(v, { executionAvailable: true }); }],
    ["unknown transcript", v => { Object.assign(v, { transcript: "invented" }); }],
  ];
  it.each(badRead)("rejects exact read %s", (_, mutate) => { const raw = exact(); mutate(raw); expect(() => validateNativeCheckRead(raw, results().matches[0], 0)).toThrow(); });
});
