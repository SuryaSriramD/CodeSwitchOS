import { vi } from "vitest";
import type {
  WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputRequestView, WorkerInputTurnView,
  WorkerTurnStopInput, WorkerTurnStopReceipt, WorkerTurnView,
} from "@codeswitchos/shared";
import { createDemoApi } from "./demo";

// Synthetic renderer fixtures. These do not attest native qualification or execution.
export const id = (n: number) => `10000000-0000-4000-8000-${n.toString(16).padStart(12, "0")}`;
export function inputRequest(fields: Partial<WorkerInputRequestView> = {}): WorkerInputRequestView {
  return { inputId: id(5), requestDigest: "a".repeat(64), identityDigest: "b".repeat(64), profileDigest: "c".repeat(64),
    revision: 2, binding: { coreInstance: id(6), coreGeneration: 1, runId: id(3), actionId: id(4),
      dispatchId: id(1), authorityDigest: "d".repeat(64) },
    nativeIdentity: { requestId: { kind: "number", value: "9007199254740993" }, nativeSessionId: "session-original",
      nativeTurnId: "turn-original", itemId: "item-original" },
    questions: [{ id: "choice", header: "Destination", question: "Which destination should this task use?",
      isOther: false, isSecret: false, options: [{ label: "Local", description: "Use this project only" },
        { label: "Remote", description: "Use the named remote action" }] }],
    content: "fullSafe", deadlineMs: Date.now() + 60_000, phase: "awaitingUser", answerAvailable: true,
    nativeResolved: false, answerCommandId: null, answerDigest: null, ...fields };
}
export function inputTurn(fields: Partial<WorkerInputTurnView> = {}): WorkerInputTurnView {
  return { dispatchId: id(1), projectId: id(2), runId: id(3), actionId: id(4), revision: 5,
    phase: "running", requests: [inputRequest()], commands: [], live: true, ...fields };
}
export function answerInput(fields: Partial<WorkerInputAnswerInput> = {}): WorkerInputAnswerInput {
  return { commandId: "original-answer", dispatchId: id(1), inputId: id(5), expectedRevision: 5,
    requestDigest: "a".repeat(64), answers: { choice: ["Local"] }, ...fields };
}
export function answerReceipt(request = answerInput(), state: WorkerInputAnswerReceipt["state"] = "queued",
  revision = state === "persisted" || state === "written" ? request.expectedRevision + 1 : 0): WorkerInputAnswerReceipt {
  return { commandId: request.commandId, request, revision, state, message: null };
}
export function stopView(fields: Partial<WorkerTurnView> = {}): WorkerTurnView {
  return { dispatchId: id(1), projectId: id(2), runId: id(3), actionId: id(4), teamId: id(7), assignmentId: id(8),
    assignmentGeneration: 2, workspaceId: id(9), title: "Synthetic worker task", approvedPlanRevision: 1,
    approvedPlanHash: "e".repeat(64), contextManifestHash: "e".repeat(64), contextInputHash: "e".repeat(64),
    nativeSessionId: "session-original", provider: "codex", accountLabel: null, runtimeVersion: "fixture",
    revision: 23, reviewDigest: "e".repeat(64), frameDigest: "e".repeat(64), inputPreview: "Synthetic original input",
    inputBytes: 24, inputTruncated: false, inputRedacted: false, chargeExposure: "unknown", chargeDisclosure: "Synthetic fixture",
    expiresAtMs: Date.now() + 60_000, phase: "running", live: true, confirmAvailable: false, stopAvailable: true,
    confirmations: [], stops: [], error: null, ...fields };
}
export const stopReceipt = (request: WorkerTurnStopInput): WorkerTurnStopReceipt => ({ request, state: "requested", cancellationRequested: true });
export function inputApi(view = inputTurn()) {
  return { ...createDemoApi(), transport: "native" as const,
    getWorkerInputRequests: vi.fn<() => Promise<WorkerInputTurnView[]>>().mockResolvedValue([view]),
    getWorkerTurns: vi.fn<() => Promise<WorkerTurnView[]>>().mockResolvedValue([stopView()]),
    answerWorkerInput: vi.fn<(request: WorkerInputAnswerInput) => Promise<WorkerInputAnswerReceipt>>(request => Promise.resolve(answerReceipt(request))),
    stopWorkerTurn: vi.fn<(request: WorkerTurnStopInput) => Promise<WorkerTurnStopReceipt>>(request => Promise.resolve(stopReceipt(request))),
  };
}
export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
