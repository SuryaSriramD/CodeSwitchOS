import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { WorkerInputAnswerInput, WorkerInputAnswerReceipt, WorkerInputTurnView } from "@codeswitchos/shared";
import { WorkerInputRequests } from "./WorkerInputRequests";
import { validateWorkerInputAnswer, validateWorkerInputReceipt, validateWorkerInputTurns } from "./worker-input-validation";
import { inputApi } from "./worker-input-test-fixtures";

// Final-core original bytes from the passing encrypted managed-owner producer.
// All 15 owner cases passed; synthetic transport never qualifies a live profile.
const producerSha256 = "3b01216263afff1381cce2db983fd0760d29512f5607d6969e9876a74caa8be9";
type Sample = { name: string; turn: WorkerInputTurnView | null; input: WorkerInputAnswerInput | null; receipt: WorkerInputAnswerReceipt | null };
function wire(): Sample[] {
  const bytes = readFileSync(resolve(process.cwd(), "src/__fixtures__/worker-input-wire.json"));
  expect(createHash("sha256").update(bytes).digest("hex")).toBe(producerSha256);
  const value = JSON.parse(bytes.toString()) as { schemaVersion: number; sourceTest: string; provenance: unknown; cases: Sample[] };
  expect(value.schemaVersion).toBe(1);
  expect(value.sourceTest).toBe("native_dispatch::input_answers::original_managed_answer_wire_and_restart_history_are_actual_typed_data_only");
  expect(value.provenance).toEqual({ kind: "synthetic-managed-worker-encrypted-ledger", productionQualified: false, restoresOwner: false });
  expect(value.cases.map(sample => sample.name)).toEqual(["waiting", "persisted", "writtenContinued", "restartHistoricalReceipt", "stopped"]);
  return value.cases;
}

describe("actual Rust worker input wire", () => {
  it("decodes every actual turn and full original answer receipt with exact tagged native identity", () => {
    const samples = wire();
    for (const sample of samples) {
      if (sample.turn !== null) validateWorkerInputTurns([sample.turn]);
      if (sample.input !== null) validateWorkerInputAnswer(sample.input);
      if (sample.receipt !== null) {
        expect(sample.input).not.toBeNull();
        validateWorkerInputReceipt(sample.receipt, sample.input!);
      }
    }
    const waiting = samples[0].turn!;
    expect(waiting.requests[0].nativeIdentity!.requestId).toEqual({ kind: "number", value: "9007199254740993" });
    expect(waiting.requests[0].questions!.map(question => question.id)).toEqual(["direction", "notes"]);
    expect(samples[1].input!.expectedRevision).toBe(waiting.revision);
  });
  it("preserves exact saved answers deadline and written history across owner loss without replay", () => {
    const samples = wire();
    const waiting = samples[0].turn!; const saved = samples[1]; const written = samples[2]; const history = samples[3];
    expect(saved.receipt!.state).toBe("persisted");
    expect(written.receipt!.state).toBe("written");
    expect(history.turn).toBeNull();
    expect(history.receipt).toEqual(written.receipt);
    expect(saved.input).toEqual(written.input); expect(saved.input).toEqual(history.input);
    expect(saved.input!.answers).toEqual({ direction: ["Inspect"], notes: ["Exact \"User\" answer 🦀"] });
    expect(saved.turn!.requests[0].deadlineMs).toBe(waiting.requests[0].deadlineMs);
    expect(written.turn!.requests[0].deadlineMs).toBe(waiting.requests[0].deadlineMs);
    expect(written.turn!.requests[0].nativeResolved).toBe(true);
    expect(written.turn!.requests[0].phase).toBe("written");
    expect(written.turn!.live).toBe(false);
    expect(written.turn!.requests[0].answerAvailable).toBe(false);
  });
  it("renders actual written and stopped observations as read-only without qualification or automatic answers", async () => {
    const samples = wire(); const written = samples[2].turn!; const stopped = samples[4].turn!;
    const api = inputApi(written);
    api.getWorkerInputRequests.mockResolvedValue([written, stopped]);
    api.getWorkerTurns.mockResolvedValue([]);
    render(<WorkerInputRequests api={api} />);
    await screen.findByText(/Answer written to the original worker/);
    expect(screen.getAllByText(/Historical observation; no live owner/)).toHaveLength(2);
    expect(screen.getAllByText("9007199254740993").length).toBeGreaterThanOrEqual(1);
    for (const radio of screen.queryAllByRole("radio")) expect(radio).toBeDisabled();
    for (const submit of screen.queryAllByRole("button", { name: "Send answers" })) expect(submit).toBeDisabled();
    expect(api.answerWorkerInput).not.toHaveBeenCalled(); expect(api.stopWorkerTurn).not.toHaveBeenCalled();
  });
});
