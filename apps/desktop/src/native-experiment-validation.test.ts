import { describe, expect, it } from "vitest";
import { retainNativeExperimentView, validateNativeExperimentHistory, validateNativeExperimentView, validatePositiveRequest, validatePrepareRequest, validateRestrictedRequest, validateStopRequest } from "./native-experiment-validation";
import { digest, history, id, stage, view } from "./native-experiment-test-fixtures";

describe("native experiment wire validation", () => {
  it("accepts all exact request forms and rejects extra authority/path fields and noncanonical IDs", () => {
    const prepare = { commandId: id(1), expectedCapacityRevision: 0 };
    const positive = { experimentId: id(2), commandId: id(3), expectedIntentRevision: 1, expectedIntentDigest: digest(10) };
    expect(validatePrepareRequest(prepare)).toEqual(prepare); expect(validatePositiveRequest(positive)).toEqual(positive);
    expect(validateRestrictedRequest({ ...positive, expectedPositiveRevision: 2, expectedPositiveDigest: digest(12) }).expectedPositiveRevision).toBe(2);
    expect(validateStopRequest({ experimentId: id(2) })).toEqual({ experimentId: id(2) });
    for (const extra of [{ actor: "user" }, { path: "/native" }, { argv: [] }]) expect(() => validatePrepareRequest({ ...prepare, ...extra })).toThrow();
    expect(() => validatePrepareRequest({ ...prepare, commandId: "00000000-0000-0000-0000-000000000000" })).toThrow();
    expect(() => validatePrepareRequest({ ...prepare, expectedCapacityRevision: 1 })).toThrow();
    expect(() => validatePositiveRequest({ ...positive, expectedIntentDigest: "f".repeat(65) })).toThrow();
    expect(() => validateRestrictedRequest({ ...positive, expectedPositiveRevision: 1, expectedPositiveDigest: digest(12) })).toThrow();
    expect(() => validateStopRequest({ experimentId: id(2), commandId: id(9) })).toThrow();
  });
  it("validates fixed six-slot source bounds, known phases, safe numbers and exact no-authority flags", () => {
    expect(validateNativeExperimentView(view())).toEqual(view());
    for (const change of [
      (v: ReturnType<typeof view>) => { v.revision = Number.MAX_SAFE_INTEGER + 1; },
      (v: ReturnType<typeof view>) => { v.evidence.intent!.revision = 3; },
      (v: ReturnType<typeof view>) => { v.evidence.preparation!.revision = 9; },
      (v: ReturnType<typeof view>) => { v.evidence.configuration!.revision = 5; },
      (v: ReturnType<typeof view>) => { v.evidence.intent!.commandId = "x".repeat(257); },
      (v: ReturnType<typeof view>) => { v.evidence.intent!.eventSequence = 0; },
      (v: ReturnType<typeof view>) => { v.evidence.intent!.eventId = v.evidence.reservation!.eventId; },
      (v: ReturnType<typeof view>) => { v.evidence.intent!.recordDigest = "A".repeat(64); },
    ]) { const bad = view(); change(bad); expect(() => validateNativeExperimentView(bad)).toThrow(); }
    expect(() => validateNativeExperimentView({ ...view(), executionAvailable: true })).toThrow();
    expect(() => validateNativeExperimentView({ ...view(), volumeId: id(80) })).toThrow();
    expect(() => validateNativeExperimentView({ ...view(), phase: "qualified" })).toThrow();
    expect(() => validateNativeExperimentView({ ...view(), issue: "raw native error" })).toThrow();
  });
  it("requires phase-specific receipts/owner and correlated active command identity", () => {
    const positive = view("positiveObserved", 7); expect(validateNativeExperimentView(positive)).toEqual(positive);
    expect(() => validateNativeExperimentView({ ...positive, ownerRetained: false })).toThrow();
    expect(() => validateNativeExperimentView({ ...positive, evidence: { ...positive.evidence, positive: null } })).toThrow();
    expect(() => validateNativeExperimentView({ ...view("positiveRunning", 6), activeCommandId: id(99) })).toThrow();
    expect(() => validateNativeExperimentView({ ...view(), running: true })).toThrow();
    expect(() => validateNativeExperimentView({ ...view(), positiveCommandId: id(3) })).toThrow();
    expect(() => validateNativeExperimentView({ ...view("restrictedObserved", 9), restrictedCommandId: null })).toThrow();
  });
  it("rejects different experiment/prepare IDs, lower or conflicting control revision and phase/source regressions", () => {
    const previous = view();
    for (const next of [{ ...previous, experimentId: id(99) }, { ...previous, prepare: { ...previous.prepare, commandId: id(99) } }, { ...previous, revision: 4 }, { ...previous, issue: "persistence" as const }, view("checking", 10)]) expect(() => retainNativeExperimentView(previous, next)).toThrow();
    const newer = view("positiveRunning", 6); expect(retainNativeExperimentView(previous, newer)).toBe(newer);
    expect(() => retainNativeExperimentView(newer, { ...view("positiveObserved", 7), positiveCommandId: id(90) })).toThrow();
    expect(() => retainNativeExperimentView(previous, { ...view("positiveRunning", 6), evidence: { ...newer.evidence, intent: null } })).toThrow();
    const altered = structuredClone(newer); altered.evidence.intent!.recordDigest = digest(90); expect(() => retainNativeExperimentView(previous, altered)).toThrow();
  });
  it("allows exact pending acknowledgment retry while preserving sticky Stop and never revives a lost owner", () => {
    const pending = { ...view("positiveRunning", 6), phase: "persistencePending" as const, running: false, activeCommandId: null, persistencePending: true, issue: "persistence" as const };
    const retry = { ...view("positiveRunning", 7), persistencePending: true }; expect(retainNativeExperimentView(pending, retry)).toBe(retry);
    const stopped = { ...view("positiveRunning", 8), stopRequested: true };
    expect(() => retainNativeExperimentView(stopped, view("positiveObserved", 9))).toThrow();
    const lost = { ...stopped, phase: "historyOnly" as const, revision: 9, ownerRetained: false, running: false, activeCommandId: null };
    expect(() => retainNativeExperimentView(lost, { ...stopped, revision: 10 })).toThrow();
  });
  it("accepts only the native same-revision sticky Stop overlay and never clears it", () => {
    const original = view(), stopped = { ...original, stopRequested: true };
    expect(validateNativeExperimentView(stopped)).toEqual(stopped);
    expect(retainNativeExperimentView(original, stopped)).toBe(stopped);
    expect(() => retainNativeExperimentView(stopped, original)).toThrow();
    expect(() => retainNativeExperimentView(original, { ...stopped, issue: "stopped" })).toThrow();
  });
  it("normalizes reordered wire objects without changing same-revision identity", () => {
    const reorder = (value: unknown): unknown => value && typeof value === "object"
      ? Object.fromEntries(Object.entries(value).reverse().map(([key, child]) => [key, reorder(child)])) : value;
    const original = validateNativeExperimentView(view());
    const reordered = validateNativeExperimentView(reorder(view()));
    expect(retainNativeExperimentView(original, reordered)).toBe(original);
    const saved = validateNativeExperimentHistory(history(view()));
    expect(JSON.stringify(validateNativeExperimentHistory(reorder(saved), saved))).toBe(JSON.stringify(saved));
  });
  it("keeps original versus reader identity separate and rejects orphan, disappearance, cross-experiment and old-core history", () => {
    const previous = history(view()); expect(validateNativeExperimentHistory(previous)).toEqual(previous);
    expect(validateNativeExperimentHistory({ ...previous, readCore: id(91), readGeneration: 2 }, previous).originatingCore).toBe(id(50));
    expect(() => validateNativeExperimentHistory({ ...history(), evidence: { ...history().evidence, intent: stage(1, "intent", 10) } })).toThrow();
    for (const next of [history(), { ...previous, experimentId: id(91) }, { ...previous, originatingCore: id(91) }, { ...previous, readCore: id(91) }, { ...previous, readOnly: false }]) expect(() => validateNativeExperimentHistory(next, previous)).toThrow();
    expect(() => validateNativeExperimentHistory({ ...previous, evidence: { ...previous.evidence, intent: null } }, previous)).toThrow();
  });
  it("permits later original preparation reconciliation without claiming the independent stages are atomic", () => {
    const previous = history(view("positiveObserved", 7)); const next = structuredClone(previous);
    next.evidence.preparation = stage(6, "reconciliationRequired", 15);
    expect(validateNativeExperimentHistory(next, previous)).toEqual(next);
    expect(() => validateNativeExperimentHistory(previous, next)).toThrow();
  });
});
