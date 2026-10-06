import { describe, expect, it } from "vitest";
import type { NativeProcessEvidenceReadResult, NativeProcessEvidenceSearchResult } from "@codeswitchos/shared";
import { exact, id, request, results } from "./native-process-evidence-test-fixtures";
import { validNativeProcessQuery, validateNativeProcessRead, validateNativeProcessSearch } from "./native-process-evidence-validation";

describe("native process evidence validation", () => {
  it("projects intent and observed exit independently without current-head assumptions", () => {
    for (const role of ["intent", "observation"] as const) {
      const raw = exact(role), result = results(role), search = validateNativeProcessSearch(result, request);
      const read = validateNativeProcessRead(raw, search.matches[0], 0);
      expect(read).toEqual(raw); expect(read).not.toBe(raw);
      result.matches[0].preview = "changed"; raw.reference.requestDigest = "f".repeat(64);
      expect(search.matches[0].preview).not.toBe("changed"); expect(read.reference.requestDigest).toBe("a".repeat(64));
    }
  });
  it("permits clock rollback and separate monotonic duration", () => {
    const value = exact(), data = value.batch.observation!.data;
    if (data.kind !== "leaderExited") throw new Error("fixture");
    data.endedAtMs = 100; data.durationMs = 500;
    expect(validateNativeProcessRead(value, results().matches[0], 0).batch.observation?.data).toEqual(data);
  });
  it("accepts named task provenance and signal exits without claiming a command check", () => {
    const launch = exact("intent");
    Object.assign(launch.batch.intent!.descriptor, { kind: "namedTask", definition: { taskId: "typecheck", version: "b".repeat(64) }, nativeServiceSessionId: id(10) });
    expect(validateNativeProcessRead(launch, results("intent").matches[0], 0).batch.intent?.descriptor.kind).toBe("namedTask");
    const exit = exact(); Object.assign(exit.batch.observation!, { source: "packagedTaskHost", data: { kind: "leaderExited", startedAtMs: 100, endedAtMs: 200, durationMs: 100, exitCode: null, signal: "SIGTERM" } });
    expect(validateNativeProcessRead(exit, results().matches[0], 0).batch.observation?.source).toBe("packagedTaskHost");
  });
  const badSearch: [string, (value: NativeProcessEvidenceSearchResult) => void][] = [
    ["wrong project", v => { v.projectId = id(90); }], ["foreign hit", v => { v.matches[0].reference.projectId = id(90); }],
    ["invalid hash", v => { v.matches[0].reference.requestDigest = "secret payload"; }], ["nil run", v => { v.matches[0].reference.processRunId = "00000000-0000-0000-0000-000000000000"; }],
    ["unsafe revision", v => { v.matches[0].reference.projectSequence = Number.MAX_SAFE_INTEGER + 1; }], ["wrong role", v => { v.matches[0].role = "intent"; }],
    ["missing event", v => { v.matches[0].reference.eventId = null; }], ["wrong observation command", v => { v.matches[0].reference.commandId = id(9); }],
    ["unbounded preview", v => { v.matches[0].preview = "雪".repeat(683); }], ["malformed date", v => { v.matches[0].recordedAt = "yesterday"; }],
    ["duplicate hit", v => { v.matches.push(structuredClone(v.matches[0])); }], ["sparse hits", v => { v.matches.length = 2; }],
    ["extra field", v => { Object.assign(v.matches[0], { secret: "never render" }); }], ["execution claim", v => { Object.assign(v, { executionAvailable: true }); }],
    ["missing omission", v => { Object.assign(v.matches[0], { outputOmitted: false }); }], ["descendant claim", v => { Object.assign(v.matches[0], { descendantUnverified: false }); }],
    ["short page claiming more", v => { v.hasMore = true; }], ["empty page claiming more", v => { v.matches = []; v.hasMore = true; }],
    ["conflicting same run revision", v => { v.matches.push({ ...structuredClone(v.matches[0]), reference: { ...v.matches[0].reference, commandId: id(9), eventId: id(9), projectSequence: 5 } }); }],
  ];
  it.each(badSearch)("rejects search %s without exposing malformed fields", (_name, mutate) => {
    const value = results(); mutate(value);
    expect(() => validateNativeProcessSearch(value, request)).toThrow("Saved process evidence could not be verified.");
  });
  it("enforces caller filters and hit bounds before exposing any preview", () => {
    expect(() => validateNativeProcessSearch(results(), { ...request, role: "intent" })).toThrow();
    expect(() => validateNativeProcessSearch(results(), { ...request, processRunId: id(90) })).toThrow();
    const value = results(); value.matches.push({ ...structuredClone(value.matches[0]), reference: { ...value.matches[0].reference, commandId: id(9), eventId: id(9), projectSequence: 5 } });
    expect(() => validateNativeProcessSearch(value, { ...request, limit: 1 })).toThrow();
  });
  it.each(["projectId", "processRunId", "commandId", "eventId", "projectSequence", "revision", "requestDigest"] as const)("binds exact %s to the selected search reference", key => {
    const value = exact();
    Object.assign(value.reference, { [key]: key === "requestDigest" ? "b".repeat(64) : key === "revision" ? 5 : key === "projectSequence" ? 9 : id(90) });
    expect(() => validateNativeProcessRead(value, results().matches[0], 0)).toThrow();
  });
  const badRead: [string, (value: NativeProcessEvidenceReadResult) => void][] = [
    ["lifecycle", v => { v.lifecycleGeneration++; }], ["project", v => { v.projectId = id(9); }], ["role", v => { v.role = "intent"; }],
    ["duplicate receipt", v => { v.batch.receipt.duplicate = true; }], ["receipt digest", v => { v.batch.receipt.requestDigest = "b".repeat(64); }],
    ["receipt authority", v => { Object.assign(v.batch.receipt, { executionAvailable: true }); }], ["batch format", v => { v.batch.format = 2; }],
    ["two payloads", v => { v.batch.intent = exact("intent").batch.intent; }], ["no payload", v => { v.batch.observation = null; }],
    ["event identity", v => { v.batch.observation!.eventId = id(9); }], ["sequence", v => { v.batch.observation!.sequence = 4; }],
    ["observation time", v => { v.batch.observation!.observedAtMs = 0; }], ["unknown source", v => { Object.assign(v.batch.observation!, { source: "model" }); }],
    ["launcher exit", v => { v.batch.observation!.source = "nativeLauncher"; }], ["wait launch", v => { v.batch.observation!.data = { kind: "launchIssued" }; }],
    ["task launch", v => { v.batch.observation!.source = "packagedTaskHost"; v.batch.observation!.data = { kind: "launchIssued" }; }],
    ["duration", v => { Object.assign(v.batch.observation!.data, { durationMs: -1 }); }], ["two exits", v => { Object.assign(v.batch.observation!.data, { signal: "SIGTERM" }); }],
    ["negative code", v => { Object.assign(v.batch.observation!.data, { exitCode: -1 }); }], ["unknown detail", v => { Object.assign(v.batch.observation!.data, { rawSecret: "never render" }); }],
    ["output claim", v => { Object.assign(v.batch.observation!, { outputCoverage: "complete" }); }], ["descendant claim", v => { Object.assign(v, { descendantUnverified: false }); }],
  ];
  it.each(badRead)("rejects exact %s", (_name, mutate) => {
    const value = exact(); mutate(value); expect(() => validateNativeProcessRead(value, results().matches[0], 0)).toThrow("Saved process evidence could not be verified.");
  });
  it.each(["request", "copy", "digest", "args", "task", "size"])("rejects inconsistent intent %s", mode => {
    const value = exact("intent"), intent = value.batch.intent!;
    if (mode === "request") intent.descriptor.requestId = id(9);
    if (mode === "copy") intent.descriptor.binding.projectId = id(9);
    if (mode === "digest") intent.originalDescriptorDigest = "b".repeat(64);
    if (mode === "args") intent.descriptor.args.length = 3;
    if (mode === "task") intent.descriptor.kind = "namedTask";
    if (mode === "size") intent.descriptor.args = Array(256).fill("x".repeat(129));
    expect(() => validateNativeProcessRead(value, results("intent").matches[0], 0)).toThrow();
  });
  it("bounds search input without normalizing its meaning", () => {
    expect(validNativeProcessQuery("雪".repeat(1024))).toBe(true);
    expect(validNativeProcessQuery("x".repeat(1025))).toBe(false);
    expect(validNativeProcessQuery("\0secret")).toBe(false); expect(validNativeProcessQuery("  ")).toBe(false);
    expect(() => validateNativeProcessSearch(results(), { ...request, query: "x".repeat(1025) })).toThrow();
  });
});
