import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { WorkerInputAnswerReceipt, WorkerInputTurnView, WorkerTurnStopReceipt, WorkerTurnView } from "@codeswitchos/shared";
import { WorkerInputRequests } from "./WorkerInputRequests";
import { WorkerInputOwner, workerInputOwner } from "./worker-input-owner";
import { answerInput, answerReceipt, deferred, id, inputApi, inputRequest, inputTurn, stopReceipt, stopView } from "./worker-input-test-fixtures";

afterEach(() => vi.useRealTimers());
async function ready(api = inputApi()) {
  const owner = new WorkerInputOwner(api);
  await owner.readInputs(); await owner.readWorkers();
  const turn = owner.turns[0]; const request = turn.requests[0];
  owner.setDraft(turn, request, "choice", "Local", "option");
  return { api, owner, turn, request };
}
const originalAnswer = (owner: WorkerInputOwner) => [...owner.answers.values()][0];

describe("original worker input recovery", () => {
  it("submits the turn ledger revision rather than the row or Stop revision", async () => {
    const { api, owner, turn, request } = await ready();
    await owner.submit(turn, request);
    expect(api.answerWorkerInput).toHaveBeenCalledOnce();
    expect(api.answerWorkerInput.mock.calls[0][0]).toEqual({ commandId: expect.any(String), dispatchId: id(1), inputId: id(5),
      expectedRevision: 5, requestDigest: "a".repeat(64), answers: { choice: ["Local"] } });
    expect(request.revision).toBe(2);
    expect(owner.workers.get(id(1))!.revision).toBe(23);
  });
  it("keeps independent Stop and exact answer recovery available during a hung answer", async () => {
    const { api, owner, turn, request } = await ready();
    const pending = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(pending.promise).mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "written")));
    void owner.submit(turn, request);
    await owner.stop(turn);
    expect(api.stopWorkerTurn.mock.calls[0][0].expectedRevision).toBe(23);
    await owner.recoverAnswer(originalAnswer(owner));
    expect(api.answerWorkerInput.mock.calls[1][0]).toBe(api.answerWorkerInput.mock.calls[0][0]);
    expect(originalAnswer(owner).receipt?.state).toBe("written");
    expect(owner.canAnswer(turn, request)).toBe(false);
  });
  it("retains the full answer after live absence without inventing a receipt", async () => {
    const { api, owner, turn, request } = await ready();
    api.answerWorkerInput.mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise);
    void owner.submit(turn, request);
    const retained = originalAnswer(owner);
    api.getWorkerInputRequests.mockResolvedValue([]); await owner.readInputs();
    expect(retained.receipt).toBeNull(); expect(retained.lane.primary).toBe(true);
    expect(owner.canRecoverAnswer(retained)).toBe(true);
    api.answerWorkerInput.mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "persisted")));
    await owner.recoverAnswer(retained);
    expect(retained.receipt?.state).toBe("persisted");
    expect(api.answerWorkerInput.mock.calls[1][0]).toEqual(retained.input);
  });
  it("keeps the first valid receipt when an older answer response arrives late", async () => {
    const { api, owner, turn, request } = await ready();
    const pending = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(pending.promise).mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "written")));
    const initial = owner.submit(turn, request);
    await owner.recoverAnswer(originalAnswer(owner));
    pending.resolve(answerReceipt(originalAnswer(owner).input, "queued")); await initial;
    expect(originalAnswer(owner).receipt?.state).toBe("written");
    expect(originalAnswer(owner).error).toBeNull();
  });
  it("ignores late original error after exact status confirms persisted intent", async () => {
    const { api, owner, turn, request } = await ready();
    const pending = deferred<WorkerInputAnswerReceipt>(); api.answerWorkerInput.mockReturnValueOnce(pending.promise);
    const initial = owner.submit(turn, request); const retained = originalAnswer(owner);
    api.getWorkerInputRequests.mockResolvedValue([{ ...turn, revision: 6, commands: [answerReceipt(retained.input, "persisted")] }]);
    await owner.readInputs(); pending.reject(new Error("late private error")); await initial;
    expect(retained.receipt?.state).toBe("persisted"); expect(retained.error).toBeNull();
    expect(retained.lane.primary || retained.lane.recovery).toBe(false);
  });
  it("rejects changed answers in a recovery response without retiring the original wait", async () => {
    const { api, owner, turn, request } = await ready();
    api.answerWorkerInput.mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise)
      .mockImplementationOnce(input => Promise.resolve(answerReceipt({ ...input, answers: { choice: ["Remote"] } }, "written")));
    void owner.submit(turn, request); const retained = originalAnswer(owner);
    await owner.recoverAnswer(retained);
    expect(retained.receipt).toBeNull(); expect(retained.error).toContain("unknown");
    expect(retained.input.answers).toEqual({ choice: ["Local"] }); expect(retained.lane.primary).toBe(true);
  });
  it("allows only one additional recovery while both answer calls are unresolved", async () => {
    const { api, owner, turn, request } = await ready();
    api.answerWorkerInput.mockReturnValue(deferred<WorkerInputAnswerReceipt>().promise);
    void owner.submit(turn, request); const retained = originalAnswer(owner);
    void owner.recoverAnswer(retained); await owner.recoverAnswer(retained); await owner.submit(turn, request);
    expect(api.answerWorkerInput).toHaveBeenCalledTimes(2);
    expect(owner.canRecoverAnswer(retained)).toBe(false);
  });
  it("does not let a malformed high queue revision suppress later authenticated persistence", async () => {
    const { api, owner, turn, request } = await ready();
    api.answerWorkerInput.mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "queued", 999)))
      .mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "persisted", 6)));
    await owner.submit(turn, request); const retained = originalAnswer(owner);
    expect(retained.receipt).toBeNull(); expect(retained.error).not.toBeNull();
    await owner.recoverAnswer(retained);
    expect(retained.receipt?.state).toBe("persisted"); expect(retained.receipt?.revision).toBe(6);
  });
  it("permits a bounded new recovery when the other answer lane rejects", async () => {
    const { api, owner, turn, request } = await ready();
    const primary = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(primary.promise).mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise)
      .mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "written")));
    const initial = owner.submit(turn, request); const retained = originalAnswer(owner);
    void owner.recoverAnswer(retained); primary.reject(new Error("lost reply")); await initial;
    expect(owner.canRecoverAnswer(retained)).toBe(true);
    await owner.recoverAnswer(retained); expect(retained.receipt?.state).toBe("written");
    expect(api.answerWorkerInput.mock.calls.every(([input]) => input === retained.input)).toBe(true);
  });
  it("refreshes a healthy input endpoint while independent Stop status is hung", async () => {
    const { api, owner, turn } = await ready();
    api.getWorkerTurns.mockReturnValue(deferred<WorkerTurnView[]>().promise);
    void owner.readWorkers();
    await owner.readInputs();
    api.getWorkerInputRequests.mockResolvedValue([{ ...turn, revision: 6, phase: "stopping", requests: turn.requests.map(request => ({ ...request, answerAvailable: false })) }]);
    owner.refresh(true);
    await Promise.resolve(); await Promise.resolve();
    expect(owner.turns[0].revision).toBe(6); expect(owner.turns[0].phase).toBe("stopping");
    expect(owner.workerStatus.primary && owner.workerStatus.recovery).toBe(true);
  });
  it("refreshes healthy Stop facts while input status is hung", async () => {
    const { api, owner, turn } = await ready();
    api.getWorkerInputRequests.mockReturnValue(deferred<WorkerInputTurnView[]>().promise);
    void owner.readInputs();
    api.getWorkerTurns.mockResolvedValue([stopView({ revision: 24 })]);
    owner.refresh(true); await Promise.resolve(); await Promise.resolve();
    await owner.stop(turn);
    expect(api.stopWorkerTurn.mock.calls[0][0].expectedRevision).toBe(24);
  });
  it("does not clear a pending status retry when its primary fails", async () => {
    const { api, owner } = await ready();
    const first = deferred<WorkerInputTurnView[]>(); const second = deferred<WorkerInputTurnView[]>();
    api.getWorkerInputRequests.mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const primary = owner.readInputs(); const retry = owner.readInputs(true);
    first.reject(new Error("unknown")); await primary;
    expect(owner.inputStatus.recovery).toBe(true); expect(owner.inputError).not.toBeNull();
    second.resolve([]); await retry;
    expect(owner.inputStatus.primary || owner.inputStatus.recovery).toBe(false); expect(owner.inputError).toBeNull();
  });
  it("does not clear a pending primary when its status recovery fails", async () => {
    const { api, owner } = await ready();
    const first = deferred<WorkerInputTurnView[]>();
    api.getWorkerInputRequests.mockReturnValueOnce(first.promise).mockRejectedValueOnce(new Error("unknown"));
    const primary = owner.readInputs(); await owner.readInputs(true);
    expect(owner.inputStatus.primary).toBe(true);
    first.resolve([]); await primary;
    expect(owner.inputError).toBeNull(); expect(owner.inputStatus.primary).toBe(false);
  });
  it("retires both status waits and ignores a late original collection", async () => {
    const { api, owner, turn } = await ready();
    const first = deferred<WorkerInputTurnView[]>();
    api.getWorkerInputRequests.mockReturnValueOnce(first.promise).mockResolvedValueOnce([]);
    const primary = owner.readInputs(); await owner.readInputs(true);
    first.resolve([turn]); await primary;
    expect(owner.turns).toEqual([]); expect(owner.inputStatus.primary || owner.inputStatus.recovery).toBe(false);
  });
  it("rejects a same-dispatch project change and preserves the original answer identity", async () => {
    const { api, owner, turn, request } = await ready();
    await owner.submit(turn, request);
    api.getWorkerInputRequests.mockResolvedValue([{ ...turn, projectId: id(90) }]);
    await owner.readInputs();
    expect(owner.inputError).not.toBeNull(); expect(owner.turns[0].projectId).toBe(id(2));
    expect(originalAnswer(owner).original.projectId).toBe(id(2));
    expect(owner.canAnswer(turn, request)).toBe(false);
  });
  it("keeps higher historical revision facts without restoring stale answerability", async () => {
    const { api, owner, turn, request } = await ready();
    api.getWorkerInputRequests.mockResolvedValue([{ ...turn, revision: 4 }]); await owner.readInputs();
    expect(owner.turns[0].revision).toBe(5); expect(owner.turns[0].live).toBe(false);
    expect(owner.canAnswer(turn, request)).toBe(false);
  });
  it("accepts historical status receipts after request rows are gone", async () => {
    const api = inputApi(inputTurn({ requests: [], live: false, phase: "finished", revision: 6,
      commands: [answerReceipt(answerInput(), "persisted")] }));
    const owner = new WorkerInputOwner(api); await owner.readInputs();
    expect(originalAnswer(owner).question).toBeNull();
    expect(originalAnswer(owner).receipt?.state).toBe("persisted");
    await owner.recoverAnswer(originalAnswer(owner));
    expect(api.answerWorkerInput).toHaveBeenCalledExactlyOnceWith(answerInput());
    expect(originalAnswer(owner).receipt?.state).toBe("persisted");
  });
  it("retries a hung original Stop with identical command and ignores its late failure", async () => {
    const { api, owner, turn, request } = await ready();
    const pending = deferred<WorkerTurnStopReceipt>();
    api.stopWorkerTurn.mockReturnValueOnce(pending.promise).mockImplementationOnce(input => Promise.resolve(stopReceipt(input)));
    const initial = owner.stop(turn); expect(owner.canAnswer(turn, request)).toBe(false);
    await owner.stop(turn);
    expect(api.stopWorkerTurn.mock.calls[1][0]).toBe(api.stopWorkerTurn.mock.calls[0][0]);
    pending.reject(new Error("late")); await initial;
    expect(owner.stops.get(turn.dispatchId)!.receipt?.state).toBe("requested");
    expect(owner.stops.get(turn.dispatchId)!.error).toBeNull();
  });
  it("accepts Stop acknowledgment from independent status while both Stop replies hang", async () => {
    const { api, owner, turn } = await ready();
    api.stopWorkerTurn.mockReturnValue(deferred<WorkerTurnStopReceipt>().promise);
    void owner.stop(turn); void owner.stop(turn); const retained = owner.stops.get(turn.dispatchId)!;
    api.getWorkerTurns.mockResolvedValue([stopView({ revision: 24, stops: [stopReceipt(retained.input)] })]);
    await owner.readWorkers();
    expect(retained.receipt?.cancellationRequested).toBe(true);
    expect(retained.lane.primary || retained.lane.recovery).toBe(false);
    expect(api.stopWorkerTurn).toHaveBeenCalledTimes(2);
  });
  it("refuses Stop for a different original project even with matching dispatch", async () => {
    const { api, owner, turn } = await ready();
    api.getWorkerTurns.mockResolvedValue([stopView({ projectId: id(99) })]); await owner.readWorkers();
    await owner.stop(turn); expect(api.stopWorkerTurn).not.toHaveBeenCalled();
  });
  it("retains exact prototype-like question IDs as data", async () => {
    const view = inputTurn(); view.requests[0].questions![0].id = "__proto__";
    const api = inputApi(view); const owner = new WorkerInputOwner(api); await owner.readInputs();
    owner.setDraft(view, view.requests[0], "__proto__", "Local", "option");
    await owner.submit(view, view.requests[0]);
    expect(Object.keys(api.answerWorkerInput.mock.calls[0][0].answers)).toEqual(["__proto__"]);
    expect(api.answerWorkerInput.mock.calls[0][0].answers.__proto__).toEqual(["Local"]);
  });
});

describe("worker input controls", () => {
  it("starts with no selected answers and sends only after an explicit User submit", async () => {
    const api = inputApi(); render(<WorkerInputRequests api={api} />);
    const local = await screen.findByRole("radio", { name: /Local/ });
    expect(local).not.toBeChecked(); expect(screen.getByRole("radio", { name: /Remote/ })).not.toBeChecked();
    expect(screen.getByRole("button", { name: "Send answers" })).toBeDisabled();
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
    await userEvent.click(local);
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    await screen.findByText(/Answer queued/);
    expect(api.answerWorkerInput.mock.calls[0][0].answers).toEqual({ choice: ["Local"] });
    expect(screen.getByRole("heading", { name: "Worker input requests" })).toHaveFocus();
    expect(screen.getByText(/can approve a provider, app, or MCP action/)).toBeInTheDocument();
  });
  it("uses explicit other text and rejects blank input without trimming a valid answer", async () => {
    const view = inputTurn(); view.requests[0].questions![0].isOther = true;
    const api = inputApi(view); render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: "Write another answer" }));
    const box = screen.getByRole("textbox", { name: /Destination answer/ });
    fireEvent.change(box, { target: { value: " \n " } });
    expect(screen.getByRole("button", { name: "Send answers" })).toBeDisabled();
    fireEvent.change(box, { target: { value: "  a deliberate alternative  " } });
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    expect(api.answerWorkerInput.mock.calls[0][0].answers.choice).toEqual(["  a deliberate alternative  "]);
  });
  it("never makes sensitive unavailable or ambiguous requests answerable", async () => {
    const hidden = inputRequest({ questions: null, nativeIdentity: null, content: "unavailableSensitive", answerAvailable: false });
    const ambiguous = inputRequest({ inputId: id(60), answerAvailable: false });
    ambiguous.questions![0].options![1].label = "Local";
    const api = inputApi(inputTurn({ requests: [hidden, ambiguous] }));
    render(<WorkerInputRequests api={api} />);
    await screen.findByText(/contains sensitive details/); await screen.findByText(/ambiguous option labels/);
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Send answers" })).not.toBeInTheDocument();
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
  });
  it("retains the exact submitted answer through unmount and owner disappearance", async () => {
    const api = inputApi(); const pending = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(pending.promise).mockImplementationOnce(input => Promise.resolve(answerReceipt(input, "written")));
    const first = render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const original = api.answerWorkerInput.mock.calls[0][0];
    first.unmount(); api.getWorkerInputRequests.mockResolvedValue([]); render(<WorkerInputRequests api={api} />);
    await screen.findByText(/absent from the current live view/);
    await userEvent.click(screen.getByRole("button", { name: `Recover same answer for input ${id(5)}` }));
    await screen.findByText(/Answer written to the original worker/);
    expect(api.answerWorkerInput.mock.calls[1][0]).toBe(original);
    expect(screen.getByText(id(2))).toBeInTheDocument();
  });
  it("keeps Stop and status controls enabled while an answer Promise never settles", async () => {
    const api = inputApi(); api.answerWorkerInput.mockReturnValue(deferred<WorkerInputAnswerReceipt>().promise);
    render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    expect(screen.getByRole("button", { name: "Refresh input and Stop status" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: `Stop original task ${id(4)}` }));
    await screen.findByText(/Stop requested/);
    expect(api.stopWorkerTurn.mock.calls[0][0].expectedRevision).toBe(23);
  });
  it("shows written separately from native resolution and does not claim resumed work", async () => {
    const view = inputTurn(); view.requests[0] = { ...view.requests[0], nativeResolved: true, phase: "resolved", answerAvailable: false };
    view.commands = [answerReceipt(answerInput(), "persisted")]; view.revision = 6;
    const api = inputApi(view); render(<WorkerInputRequests api={api} />);
    await screen.findByText(/provider reported this request resolved/);
    expect(screen.getByText(/Answer saved; delivery/)).toBeInTheDocument();
    expect(screen.queryByText(/Answer written to the original worker/)).not.toBeInTheDocument();
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
  });
  it("expires a displayed request without submitting or renewing its deadline", async () => {
    vi.useFakeTimers(); const api = inputApi(); const originalDeadline = api.getWorkerInputRequests.getMockImplementation()!;
    render(<WorkerInputRequests api={api} />); await act(async () => {});
    fireEvent.click(screen.getByRole("radio", { name: /Local/ }));
    expect(screen.getByRole("button", { name: "Send answers" })).toBeEnabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(60_750); });
    expect(screen.getByRole("button", { name: "Send answers" })).toBeDisabled();
    expect(screen.getByText(/Expired/)).toBeInTheDocument();
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
    expect(api.getWorkerInputRequests.getMockImplementation()).toBe(originalDeadline);
  });
  it("exposes browser capability absence without making any native calls", () => {
    const api = { ...inputApi(), transport: "browser-preview" as const };
    render(<WorkerInputRequests api={api} />);
    expect(screen.getByText(/unavailable in browser preview/)).toBeInTheDocument();
    expect(api.getWorkerInputRequests).not.toHaveBeenCalled(); expect(api.getWorkerTurns).not.toHaveBeenCalled();
    expect(api.answerWorkerInput).not.toHaveBeenCalled(); expect(api.stopWorkerTurn).not.toHaveBeenCalled();
  });
  it("does not transfer focus on a background status update", async () => {
    const api = inputApi(); render(<><button>Outside action</button><WorkerInputRequests api={api} /></>);
    await screen.findByRole("radio", { name: /Local/ });
    const outside = screen.getByRole("button", { name: "Outside action" }); outside.focus();
    await act(async () => { await workerInputOwner(api).readInputs(); });
    expect(outside).toHaveFocus();
  });
  it("restores heading focus only when explicit recovery removes its focused button", async () => {
    const api = inputApi();
    const result = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise).mockReturnValueOnce(result.promise);
    render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const recover = screen.getByRole("button", { name: `Recover same answer for input ${id(5)}` });
    await userEvent.click(recover);
    expect(recover).toHaveFocus();
    await act(async () => { result.resolve(answerReceipt(api.answerWorkerInput.mock.calls[0][0], "written")); });
    expect(recover).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Worker input requests" })).toHaveFocus();
  });
  it("does not restore recovery focus after the User moves away and back", async () => {
    const api = inputApi(); const result = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockImplementationOnce(input => Promise.resolve(answerReceipt(input))).mockReturnValueOnce(result.promise);
    render(<><button>Outside recovery</button><WorkerInputRequests api={api} /></>);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const recover = screen.getByRole("button", { name: `Recover same answer for input ${id(5)}` });
    await userEvent.click(recover);
    screen.getByRole("button", { name: "Outside recovery" }).focus();
    recover.focus();
    expect(recover).toHaveFocus();
    await act(async () => { result.resolve(answerReceipt(api.answerWorkerInput.mock.calls[0][0], "written")); });
    expect(recover).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Worker input requests" })).not.toHaveFocus();
  });
  it("does not restore focus when background status removes a recovery control", async () => {
    const view = inputTurn(); const api = inputApi(view); const recovery = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise).mockReturnValueOnce(recovery.promise);
    render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const recover = screen.getByRole("button", { name: `Recover same answer for input ${id(5)}` });
    await userEvent.click(recover);
    const receipt = answerReceipt(api.answerWorkerInput.mock.calls[0][0], "written");
    api.getWorkerInputRequests.mockResolvedValue([{ ...view, revision: 6, commands: [receipt] }]);
    await act(async () => { await workerInputOwner(api).readInputs(); });
    expect(recover).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Worker input requests" })).not.toHaveFocus();
    await act(async () => { recovery.resolve(receipt); });
    expect(screen.getByRole("heading", { name: "Worker input requests" })).not.toHaveFocus();
  });
  it("does not move focus after a failed explicit recovery", async () => {
    const api = inputApi(); const recovery = deferred<WorkerInputAnswerReceipt>();
    api.answerWorkerInput.mockReturnValueOnce(deferred<WorkerInputAnswerReceipt>().promise).mockReturnValueOnce(recovery.promise);
    render(<WorkerInputRequests api={api} />);
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const recover = screen.getByRole("button", { name: `Recover same answer for input ${id(5)}` });
    await userEvent.click(recover);
    await act(async () => { recovery.reject(new Error("private error")); });
    expect(recover).toHaveFocus(); expect(recover).toBeEnabled();
    expect(screen.getByRole("heading", { name: "Worker input requests" })).not.toHaveFocus();
  });
  it("keeps separate questions and answer forms bound to their original inputs", async () => {
    const first = inputRequest(); const second = inputRequest({ inputId: id(66), requestDigest: "f".repeat(64) });
    const api = inputApi(inputTurn({ requests: [first, second] })); render(<WorkerInputRequests api={api} />);
    const secondForm = await screen.findByRole("form", { name: `Answer input request ${id(66)}` });
    await userEvent.click(within(secondForm).getByRole("radio", { name: /Remote/ }));
    await userEvent.click(within(secondForm).getByRole("button", { name: "Send answers" }));
    await waitFor(() => expect(api.answerWorkerInput).toHaveBeenCalledOnce());
    expect(api.answerWorkerInput.mock.calls[0][0].inputId).toBe(id(66));
    expect(within(screen.getByRole("form", { name: `Answer input request ${id(5)}` })).getByRole("radio", { name: /Local/ })).not.toBeChecked();
  });
});
