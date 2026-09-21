import { describe, expect, it } from "vitest";
import type { WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputAnswers, WorkerInputTurnView } from "@codeswitchos/shared";
import { answerInput, answerReceipt, id, inputRequest, inputTurn, stopReceipt } from "./worker-input-test-fixtures";
import {
  sameWorkerInputAnswer, unavailableInputReason, validateInputStopReceipt, validateWorkerInputAnswer,
  validateWorkerInputAnswers, validateWorkerInputReceipt, validateWorkerInputTurns,
} from "./worker-input-validation";

describe("worker input wire validation", () => {
  it("preserves signed decimal native IDs beyond JavaScript integer precision", () => {
    const view = inputTurn();
    const native = view.requests[0].nativeIdentity!;
    native.requestId = { kind: "number", value: "-9223372036854775808" };
    expect(validateWorkerInputTurns([view])[0].requests[0].nativeIdentity!.requestId.value).toBe("-9223372036854775808");
    native.requestId.value = "9223372036854775808";
    expect(() => validateWorkerInputTurns([view])).toThrow();
  });
  it("rejects native number coercion and noncanonical decimal spelling", () => {
    for (const value of [9007199254740992, "01", "-0"]) {
      const view = inputTurn();
      Object.assign(view.requests[0].nativeIdentity!.requestId, { value });
      expect(() => validateWorkerInputTurns([view])).toThrow();
    }
  });
  it("requires all DTO fields including explicit nullable receipt message", () => {
    const omitted = { ...answerReceipt() } as Partial<WorkerInputAnswerReceipt>;
    delete omitted.message;
    expect(() => validateWorkerInputReceipt(omitted as WorkerInputAnswerReceipt)).toThrow();
    expect(validateWorkerInputReceipt(answerReceipt()).message).toBeNull();
    expect(() => validateWorkerInputAnswer({ ...answerInput(), actor: "User" } as WorkerInputAnswerInput)).toThrow();
  });
  it("rejects missing extra and duplicate question answer bindings", () => {
    const questions = inputRequest().questions!;
    expect(() => validateWorkerInputAnswers({ other: ["Local"] }, questions)).toThrow();
    expect(() => validateWorkerInputAnswers({ choice: ["Local"], other: ["Local"] }, questions)).toThrow();
    expect(() => validateWorkerInputAnswers({ choice: ["Local", "Local"] }, questions)).toThrow();
  });
  it("accepts exact fixed choices and refuses invented choices", () => {
    const questions = inputRequest().questions!;
    expect(validateWorkerInputAnswers({ choice: ["Remote", "Local"] }, questions)).toEqual({ choice: ["Remote", "Local"] });
    expect(() => validateWorkerInputAnswers({ choice: ["Maybe"] }, questions)).toThrow();
  });
  it("permits explicit other text without trimming meaningful bytes", () => {
    const questions = inputRequest().questions!;
    questions[0].isOther = true;
    const original = { choice: ["  A separate destination  "] };
    expect(validateWorkerInputAnswers(original, questions)).toBe(original);
    expect(original.choice[0]).toBe("  A separate destination  ");
  });
  it("rejects whitespace-only NUL and oversized UTF-8 answers", () => {
    for (const value of [" ", "\n\t", "ok\0", "é".repeat(1025)]) {
      expect(() => validateWorkerInputAnswers({ choice: [value] })).toThrow();
    }
    expect(validateWorkerInputAnswers({ choice: ["é".repeat(1024)] }).choice[0]).toHaveLength(1024);
  });
  it("enforces eight values and total encoded map bound", () => {
    expect(validateWorkerInputAnswers({ choice: Array.from({ length: 8 }, (_, n) => `answer-${n}`) }).choice).toHaveLength(8);
    expect(() => validateWorkerInputAnswers({ choice: Array.from({ length: 9 }, (_, n) => `answer-${n}`) })).toThrow();
    expect(() => validateWorkerInputAnswers({ choice: Array.from({ length: 8 }, (_, n) => `${n}${"x".repeat(2047)}`) })).toThrow();
  });
  it("compares canonical answer keys while preserving answer array order", () => {
    const a = answerInput({ answers: { b: ["one"], a: ["two", "three"] } });
    const b = answerInput({ answers: { a: ["two", "three"], b: ["one"] } });
    expect(sameWorkerInputAnswer(a, b)).toBe(true);
    b.answers.a.reverse();
    expect(sameWorkerInputAnswer(a, b)).toBe(false);
  });
  it("binds recovered receipts to every original answer field", () => {
    const original = answerInput();
    for (const change of [{ expectedRevision: 6 }, { inputId: id(40) }, { dispatchId: id(41) },
      { requestDigest: "e".repeat(64) }, { commandId: "different" }, { answers: { choice: ["Remote"] } }]) {
      expect(() => validateWorkerInputReceipt(answerReceipt({ ...original, ...change }), original)).toThrow();
    }
  });
  it("allows historical persisted receipts without a current request row", () => {
    const view = inputTurn({ revision: 6, requests: [], live: false, phase: "finished", commands: [answerReceipt(answerInput(), "persisted")] });
    expect(validateWorkerInputTurns([view])[0].commands[0].state).toBe("persisted");
  });
  it("rejects written receipts without an authenticated later ledger revision", () => {
    expect(() => validateWorkerInputReceipt(answerReceipt(answerInput(), "written", 0))).toThrow();
    expect(() => validateWorkerInputReceipt(answerReceipt(answerInput(), "written", 5))).toThrow();
    expect(validateWorkerInputReceipt(answerReceipt(answerInput(), "written", 6)).revision).toBe(6);
  });
  it("rejects invented ledger revisions on process-local answer states", () => {
    for (const state of ["queued", "applying", "rejected", "retryRequired"] as const) {
      expect(() => validateWorkerInputReceipt(answerReceipt(answerInput(), state, 999))).toThrow();
      expect(validateWorkerInputReceipt(answerReceipt(answerInput(), state, 0)).revision).toBe(0);
    }
    expect(() => validateWorkerInputReceipt(answerReceipt(answerInput(), "reconciliationRequired", 5))).toThrow();
    expect(validateWorkerInputReceipt(answerReceipt(answerInput(), "reconciliationRequired", 0)).revision).toBe(0);
    expect(validateWorkerInputReceipt(answerReceipt(answerInput(), "reconciliationRequired", 6)).revision).toBe(6);
  });
  it("rejects changed dispatch binding and unsafe integer revisions", () => {
    const view = inputTurn(); view.requests[0].binding.dispatchId = id(88);
    expect(() => validateWorkerInputTurns([view])).toThrow();
    expect(() => validateWorkerInputAnswer(answerInput({ expectedRevision: Number.MAX_SAFE_INTEGER + 1 }))).toThrow();
  });
  it("keeps record last-change revision distinct from the turn ledger head", () => {
    const view = inputTurn({ revision: 7 });
    expect(validateWorkerInputTurns([view])[0].requests[0].revision).toBe(2);
    view.requests[0].revision = 8;
    expect(() => validateWorkerInputTurns([view])).toThrow();
  });
  it("rejects unavailable content claiming answerability", () => {
    for (const content of ["unavailableSensitive", "unavailableSize"] as const) {
      const view = inputTurn({ requests: [inputRequest({ content, questions: null, nativeIdentity: null })] });
      expect(() => validateWorkerInputTurns([view])).toThrow();
      view.requests[0].answerAvailable = false;
      expect(validateWorkerInputTurns([view])[0].requests[0].questions).toBeNull();
    }
  });
  it("never treats secret or duplicate-label questions as answerable", () => {
    const request = inputRequest(); request.questions![0].isSecret = true;
    expect(unavailableInputReason(request)).toContain("Secret");
    expect(() => validateWorkerInputTurns([inputTurn({ requests: [request] })])).toThrow();
    request.questions![0].isSecret = false;
    request.questions![0].options![1].label = "Local";
    expect(unavailableInputReason(request)).toContain("ambiguous");
    expect(() => validateWorkerInputAnswers({ choice: ["Local"] }, request.questions!)).toThrow();
  });
  it("enforces input turn row and command collection bounds", () => {
    const turn = inputTurn();
    expect(() => validateWorkerInputTurns(Array.from({ length: 17 }, (_, n) => ({ ...turn, dispatchId: id(100 + n) })))).toThrow();
    expect(() => validateWorkerInputTurns([inputTurn({ requests: Array.from({ length: 9 }, (_, n) => inputRequest({ inputId: id(100 + n) })) })])).toThrow();
    expect(() => validateWorkerInputTurns([inputTurn({ commands: Array.from({ length: 17 }, (_, n) => answerReceipt(answerInput({ commandId: `command-${n}` }))) })])).toThrow();
  });
  it("rejects false or undefined collections and receipts rather than inferring absence", () => {
    for (const invalid of [false, undefined, null, 0]) {
      expect(() => validateWorkerInputTurns(invalid as unknown as WorkerInputTurnView[])).toThrow();
      expect(() => validateWorkerInputReceipt(invalid as unknown as WorkerInputAnswerReceipt)).toThrow();
      expect(() => validateWorkerInputAnswers(invalid as unknown as WorkerInputAnswers)).toThrow();
    }
  });
  it("requires independent Stop receipt to match its exact WorkerTurn revision", () => {
    const original = { dispatchId: id(1), commandId: "stop-original", expectedRevision: 23 };
    expect(validateInputStopReceipt(stopReceipt(original), original).request.expectedRevision).toBe(23);
    expect(() => validateInputStopReceipt(stopReceipt({ ...original, expectedRevision: 5 }), original)).toThrow();
  });
  it("requires the Stop cancellation flag to agree with the native state", () => {
    const request = { dispatchId: id(1), commandId: "original-stop", expectedRevision: 23 };
    for (const state of ["requested", "alreadyEnded", "reconciliationRequired"] as const) {
      expect(() => validateInputStopReceipt({ request, state, cancellationRequested: state !== "requested" })).toThrow();
      expect(validateInputStopReceipt({ request, state, cancellationRequested: state === "requested" }).state).toBe(state);
    }
  });
});
