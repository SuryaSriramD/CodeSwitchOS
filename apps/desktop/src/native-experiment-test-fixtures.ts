import { vi } from "vitest";
import type { NativeExperimentApi, NativeExperimentEvidence, NativeExperimentHistory, NativeExperimentView } from "@codeswitchos/shared";
export const id = (n: number) => `11111111-1111-4111-8111-${n.toString().padStart(12, "0")}`;
export const digest = (n: number) => n.toString(16).padStart(64, "0");
export const emptyEvidence = (): NativeExperimentEvidence => ({ reservation: null, preparation: null, configuration: null, intent: null, positive: null, restricted: null });
export const stage = (revision: number, phase: NonNullable<NativeExperimentEvidence["intent"]>["phase"], sequence: number) => ({ revision, phase, commandId: `experiment-stage:${sequence}`, eventId: id(100 + sequence), eventSequence: sequence, recordDigest: digest(sequence) });
export function view(phase: NativeExperimentView["phase"] = "prepared", revision = 5): NativeExperimentView {
  const evidence = emptyEvidence();
  if (phase !== "checking") {
    evidence.reservation = stage(1, "reserved", 1); evidence.preparation = stage(5, "prepared", 6);
    evidence.configuration = stage(3, "staged", 9); evidence.intent = stage(1, "intent", 10);
  }
  const positive = ["positiveRunning", "positiveObserved", "restrictedRunning", "restrictedObserved"].includes(phase);
  const restricted = ["restrictedRunning", "restrictedObserved"].includes(phase);
  if (positive) evidence.positive = stage(phase === "positiveRunning" ? 1 : 2, phase === "positiveRunning" ? "claimed" : "observed", phase === "positiveRunning" ? 11 : 12);
  if (restricted) evidence.restricted = stage(phase === "restrictedRunning" ? 1 : 2, phase === "restrictedRunning" ? "claimed" : "observed", phase === "restrictedRunning" ? 13 : 14);
  const running = ["checking", "preparing", "positiveRunning", "restrictedRunning"].includes(phase);
  return { version: 1, revision, prepare: { commandId: id(1), expectedCapacityRevision: 0 }, experimentId: id(2), phase,
    running, ownerRetained: phase !== "checking" && phase !== "historyOnly", stopRequested: phase === "stopped" || phase === "historyOnly", activeCommandId: running ? restricted ? id(4) : positive ? id(3) : id(1) : null,
    positiveCommandId: positive ? id(3) : null, restrictedCommandId: restricted ? id(4) : null,
    persistencePending: phase === "persistencePending", issue: phase === "persistencePending" ? "persistence" : null, evidence, executionAvailable: false };
}
export function history(source: NativeExperimentView | null = null): NativeExperimentHistory {
  return { version: 1, readCore: id(50), readGeneration: 1, experimentId: source?.experimentId ?? null,
    volumeId: source ? id(51) : null, workspaceId: source ? id(52) : null, originatingCore: source ? id(50) : null,
    originatingGeneration: source ? 1 : null, evidence: source ? structuredClone(source.evidence) : emptyEvidence(), readOnly: true, executionAvailable: false };
}
export const api = () => ({
  transport: "native" as const,
  prepareNativeExperiment: vi.fn<NativeExperimentApi["prepareNativeExperiment"]>().mockResolvedValue(view("checking", 1)),
  runExperimentPositiveControl: vi.fn<NativeExperimentApi["runExperimentPositiveControl"]>().mockResolvedValue(view("positiveRunning", 6)),
  runExperimentRestrictedCanary: vi.fn<NativeExperimentApi["runExperimentRestrictedCanary"]>().mockResolvedValue(view("restrictedRunning", 8)),
  getNativeExperimentStatus: vi.fn<NativeExperimentApi["getNativeExperimentStatus"]>().mockResolvedValue(null),
  getNativeExperimentHistory: vi.fn<NativeExperimentApi["getNativeExperimentHistory"]>().mockResolvedValue(history()),
  stopNativeExperiment: vi.fn<NativeExperimentApi["stopNativeExperiment"]>().mockResolvedValue({ ...view("stopped", 10), stopRequested: true }),
});
export function deferred<T>() { let resolve!: (value: T) => void, reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
