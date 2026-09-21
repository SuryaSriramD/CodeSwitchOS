import { describe, expect, it, vi } from "vitest";
import { createWorkerInputApi } from "./worker-input-api";
import { answerInput } from "./worker-input-test-fixtures";

describe("worker input IPC adapter", () => {
  it("uses the two exact command wrappers and retains the original answer object", async () => {
    const invoke = vi.fn().mockResolvedValue(null);
    const api = createWorkerInputApi(invoke);
    const original = answerInput();
    await api.getWorkerInputRequests();
    await api.answerWorkerInput(original);
    await api.answerWorkerInput(original);
    expect(invoke.mock.calls).toEqual([["get_worker_input_requests"], ["answer_worker_input", { request: original }], ["answer_worker_input", { request: original }]]);
    expect(invoke.mock.calls[2][1].request).toBe(original);
  });
  it("propagates a native failure without fabricating a receipt", async () => {
    const error = new Error("unavailable");
    const api = createWorkerInputApi(vi.fn().mockRejectedValue(error));
    await expect(api.answerWorkerInput(answerInput())).rejects.toBe(error);
  });
  it("rejects both capabilities in browser preview", async () => {
    const api = createWorkerInputApi(null);
    await expect(api.getWorkerInputRequests()).rejects.toThrow("desktop app");
    await expect(api.answerWorkerInput(answerInput())).rejects.toThrow("desktop app");
  });
});
