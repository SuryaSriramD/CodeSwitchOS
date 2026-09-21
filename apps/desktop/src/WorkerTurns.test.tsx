import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  WorkerTurnConfirmationInput, WorkerTurnConfirmationReceipt, WorkerTurnStopInput,
  WorkerTurnStopReceipt, WorkerTurnView,
  WorkerHistoryItem, WorkerHistoryPage,
} from "@codeswitchos/shared";
import { WorkerTurns } from "./WorkerTurns";

const turn = (fields: Partial<WorkerTurnView> = {}): WorkerTurnView => ({
  dispatchId: "dispatch-a", projectId: "project-a", teamId: "team-a", runId: "run-a", actionId: "action-a",
  assignmentId: "assignment-a", assignmentGeneration: 2, workspaceId: "workspace-a", title: "Implement search",
  approvedPlanRevision: 7, approvedPlanHash: "plan-hash", contextManifestHash: "manifest-hash",
  contextInputHash: "context-input-hash", nativeSessionId: "native-session-a", provider: "codex",
  accountLabel: "Test subscription", runtimeVersion: "fixture-1", revision: 3, reviewDigest: "review-digest",
  frameDigest: "frame-digest", inputPreview: "Implement the approved search assignment using the supplied context.",
  inputBytes: 512, inputTruncated: false, inputRedacted: false, chargeExposure: "subscriptionOnly",
  chargeDisclosure: "This qualified profile uses subscription allowance for this turn.",
  expiresAtMs: Date.now() + 60000, phase: "waitingConfirmation", live: true,
  confirmAvailable: true, stopAvailable: true, confirmations: [], stops: [], error: null, ...fields,
});
const confirmed = (request: WorkerTurnConfirmationInput, state: WorkerTurnConfirmationReceipt["state"] = "queued"): WorkerTurnConfirmationReceipt => ({ request, state, message: null });
const stopped = (request: WorkerTurnStopInput): WorkerTurnStopReceipt => ({ request, state: "requested", cancellationRequested: true });
const native = (view = turn()) => ({
  transport: "native" as const,
  getWorkerHistory: vi.fn().mockResolvedValue({ items: [], nextCursor: null }),
  getWorkerTurns: vi.fn<() => Promise<WorkerTurnView[]>>().mockResolvedValue([view]),
  confirmWorkerTurn: vi.fn<(input: WorkerTurnConfirmationInput) => Promise<WorkerTurnConfirmationReceipt>>((input) => Promise.resolve(confirmed(input))),
  stopWorkerTurn: vi.fn<(input: WorkerTurnStopInput) => Promise<WorkerTurnStopReceipt>>((input) => Promise.resolve(stopped(input))),
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
afterEach(() => vi.useRealTimers());

describe("native turn confirmation", () => {
  it("keeps live polling and Stop independent of a blocked initial history read", async () => {
    vi.useFakeTimers(); const api = native(); const history = deferred<WorkerHistoryPage>();
    api.getWorkerHistory.mockReturnValue(history.promise);
    render(<WorkerTurns api={api} />);
    await act(async () => {});
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeEnabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(api.getWorkerTurns.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(api.getWorkerHistory).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await act(async () => {});
    expect(api.stopWorkerTurn).toHaveBeenCalledOnce();
    expect(screen.getByText("Loading saved worker records…")).toBeInTheDocument();
  });

  it("keeps Run available while a later history page is blocked or fails", async () => {
    const api = native(); const history = deferred<WorkerHistoryPage>();
    api.getWorkerHistory.mockResolvedValueOnce({ items: [], nextCursor: "page-2" }).mockReturnValueOnce(history.promise);
    render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Next saved records" }));
    await userEvent.click(screen.getByRole("button", { name: "Run this turn" }));
    expect(api.confirmWorkerTurn).toHaveBeenCalledOnce();
    expect(api.getWorkerHistory.mock.calls[1][0]).toEqual({ projectId: null, after: "page-2", limit: 16 });
    await act(async () => { history.reject(new Error("private history failure")); });
    expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
    expect(screen.queryByText(/private history failure/)).not.toBeInTheDocument();
    expect(api.confirmWorkerTurn).toHaveBeenCalledOnce();
  });

  it("does not restore live actions from saved consent or poisoned saved review flags", async () => {
    const api = native(); api.getWorkerTurns.mockResolvedValue([]);
    const saved: WorkerHistoryItem = {
      id: "saved-review", kind: "review", projectId: "project-a", runId: "run-a", actionId: "action-a", dispatchId: "dispatch-a",
      sourceCoreInstance: "previous-core", sourceCoreGeneration: 1, state: "acknowledged", request: null,
      requestCommandId: null, review: turn() as NonNullable<WorkerHistoryItem["review"]>,
      confirmation: { dispatchId: "dispatch-a", expectedRevision: 3, reviewDigest: "review-digest", commandId: "saved-consent", acknowledgeChargeExposure: true },
      acknowledgmentId: "ack", acknowledgmentRecorded: true, outcome: null, sources: [], issue: null, executionAvailable: false,
    };
    api.getWorkerHistory.mockResolvedValue({ items: [saved], nextCursor: null });
    render(<WorkerTurns api={api} />);
    await screen.findByRole("article", { name: "Saved turn review" });
    expect(screen.getByText("No retained native turns")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run this turn" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
    expect(api.stopWorkerTurn).not.toHaveBeenCalled();
  });

  it("does not create fake turns or invoke native methods in browser preview", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    render(<WorkerTurns api={api} />);
    expect(screen.getByText(/Browser preview cannot prepare or run one/)).toBeInTheDocument();
    expect(api.getWorkerTurns).not.toHaveBeenCalled();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
  });

  it("shows an empty native registry without creating work", async () => {
    const api = native(); api.getWorkerTurns.mockResolvedValue([]);
    render(<WorkerTurns api={api} />);
    await screen.findByText("No retained native turns");
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
    expect(api.stopWorkerTurn).not.toHaveBeenCalled();
  });

  it("shows retained input, charge disclosure and exact immutable identities", async () => {
    const view = turn({ inputRedacted: true }); const api = native(view);
    render(<WorkerTurns api={api} />);
    await screen.findByText(view.inputPreview);
    expect(screen.getByText(view.chargeDisclosure)).toBeInTheDocument();
    await userEvent.click(screen.getByText("Exact turn identifiers"));
    for (const value of [view.approvedPlanHash, view.assignmentId, view.nativeSessionId, view.frameDigest,
      view.reviewDigest, view.contextManifestHash, view.contextInputHash, view.teamId]) {
      expect(screen.getByText(value)).toBeVisible();
    }
    expect(screen.getByText(/Sensitive values are redacted/)).toBeInTheDocument();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
  });

  it("sends only the exact typed confirmation and labels consent separately from delivery", async () => {
    const api = native(); api.confirmWorkerTurn.mockImplementation((input) => Promise.resolve(confirmed(input, "acknowledged")));
    render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run this turn" }));
    await screen.findByText("Consent saved. This does not establish that model input was sent.");
    expect(api.confirmWorkerTurn).toHaveBeenCalledExactlyOnceWith({
      dispatchId: "dispatch-a", expectedRevision: 3, reviewDigest: "review-digest",
      commandId: expect.any(String), acknowledgeChargeExposure: false,
    });
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled();
    expect(api.confirmWorkerTurn.mock.calls[0][0]).not.toHaveProperty("inputPreview");
    expect(api.confirmWorkerTurn.mock.calls[0][0]).not.toHaveProperty("actor");
    expect(api.confirmWorkerTurn.mock.calls[0][0]).not.toHaveProperty("configuration");
  });

  it("requires an explicit unknown-charge acknowledgment for the retained frame", async () => {
    const api = native(turn({ chargeExposure: "unknown", chargeDisclosure: "Charges cannot be determined for this exact turn." }));
    render(<WorkerTurns api={api} />);
    const run = await screen.findByRole("button", { name: "Run this turn" });
    expect(run).toBeDisabled();
    await userEvent.click(screen.getByRole("checkbox", { name: /I acknowledge unknown charge exposure/ }));
    expect(run).toBeEnabled();
    await userEvent.click(run);
    expect(api.confirmWorkerTurn.mock.calls[0][0].acknowledgeChargeExposure).toBe(true);
    expect(screen.getByRole("checkbox")).toBeDisabled();
  });

  it.each([
    { inputTruncated: true }, { chargeExposure: "metered" as const },
    { expiresAtMs: Date.now() - 1000 }, { confirmAvailable: false }, { error: "secret core error" },
  ])("refuses confirmation for unavailable review %j", async (fields) => {
    const api = native(turn(fields)); render(<WorkerTurns api={api} />);
    expect(await screen.findByRole("button", { name: "Run this turn" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
    expect(screen.queryByText("secret core error")).not.toBeInTheDocument();
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
  });

  it("retains the exact charge choice and command through a lost reply and navigation", async () => {
    const api = native(turn({ chargeExposure: "unknown" }));
    api.confirmWorkerTurn.mockRejectedValueOnce(new Error("private native detail"));
    const first = render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("checkbox"));
    await userEvent.click(screen.getByRole("button", { name: "Run this turn" }));
    await screen.findByRole("button", { name: "Retry same confirmation" });
    const original = api.confirmWorkerTurn.mock.calls[0][0];
    expect(screen.queryByText(/private native detail/)).not.toBeInTheDocument();
    first.unmount(); render(<WorkerTurns api={api} />);
    const retry = await screen.findByRole("button", { name: "Retry same confirmation" });
    expect(screen.getByRole("checkbox")).toBeChecked();
    await userEvent.click(retry);
    expect(api.confirmWorkerTurn.mock.calls[1][0]).toEqual(original);
    expect(original.acknowledgeChargeExposure).toBe(true);
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled();
  });

  it("keeps polling and Stop usable during a blocked confirmation, including navigation", async () => {
    vi.useFakeTimers(); const api = native(); const reply = deferred<WorkerTurnConfirmationReceipt>();
    api.confirmWorkerTurn.mockReturnValueOnce(reply.promise);
    const first = render(<WorkerTurns api={api} />);
    await act(async () => {});
    fireEvent.click(screen.getByRole("button", { name: "Run this turn" }));
    first.unmount(); render(<WorkerTurns api={api} />);
    await act(async () => {});
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled();
    await act(async () => { await vi.advanceTimersByTimeAsync(1600); });
    expect(api.getWorkerTurns.mock.calls.length).toBeGreaterThanOrEqual(3);
    expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await act(async () => {});
    expect(api.stopWorkerTurn).toHaveBeenCalledExactlyOnceWith({ dispatchId: "dispatch-a", expectedRevision: 3, commandId: expect.any(String) });
    const original = api.confirmWorkerTurn.mock.calls[0][0];
    await act(async () => { reply.resolve(confirmed(original, "acknowledged")); });
    expect(api.confirmWorkerTurn).toHaveBeenCalledTimes(1);
    expect(screen.getByText(/Consent saved/)).toBeInTheDocument();
    expect(screen.getByText(/Stop requested\. This does not prove/)).toBeInTheDocument();
  });

  it("keeps one blocked Stop independent from another owner's Stop", async () => {
    const api = native(); api.getWorkerTurns.mockResolvedValue([turn(), turn({ dispatchId: "dispatch-b", title: "Second turn" })]);
    const reply = deferred<WorkerTurnStopReceipt>(); api.stopWorkerTurn.mockReturnValueOnce(reply.promise);
    render(<WorkerTurns api={api} />);
    await screen.findByText("Second turn");
    const articles = screen.getAllByRole("article");
    await userEvent.click(within(articles[0]).getByRole("button", { name: "Stop" }));
    expect(within(articles[1]).getByRole("button", { name: "Stop" })).toBeEnabled();
    await userEvent.click(within(articles[1]).getByRole("button", { name: "Stop" }));
    expect(api.stopWorkerTurn).toHaveBeenCalledTimes(2);
    await act(async () => { reply.resolve(stopped(api.stopWorkerTurn.mock.calls[0][0])); });
  });

  it("retains a lost Stop reply for exact retry without retrying confirmation", async () => {
    const api = native(); api.stopWorkerTurn.mockRejectedValueOnce(new Error("secret stop failure"));
    const first = render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Stop" }));
    await screen.findByRole("button", { name: "Retry same Stop" });
    const original = api.stopWorkerTurn.mock.calls[0][0];
    first.unmount(); render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Retry same Stop" }));
    expect(api.stopWorkerTurn.mock.calls[1][0]).toEqual(original);
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
    expect(screen.queryByText(/secret stop/)).not.toBeInTheDocument();
  });

  it("uses status receipts to settle lost replies without another command", async () => {
    const api = native(); api.confirmWorkerTurn.mockRejectedValueOnce(new Error("unknown"));
    render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run this turn" }));
    await screen.findByRole("button", { name: "Retry same confirmation" });
    const input = api.confirmWorkerTurn.mock.calls[0][0];
    api.getWorkerTurns.mockResolvedValue([turn({ revision: 4, phase: "running", confirmAvailable: false, confirmations: [confirmed(input, "acknowledged")] })]);
    await userEvent.click(screen.getByRole("button", { name: "Refresh turns" }));
    await screen.findByText(/Consent saved/);
    expect(screen.queryByRole("button", { name: "Retry same confirmation" })).not.toBeInTheDocument();
    expect(api.confirmWorkerTurn).toHaveBeenCalledTimes(1);
  });

  it("refuses mismatched receipts and retains the original exact retry", async () => {
    const api = native(); api.confirmWorkerTurn.mockImplementationOnce((input) => Promise.resolve(confirmed({ ...input, reviewDigest: "different" }, "acknowledged")));
    render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run this turn" }));
    await screen.findByRole("button", { name: "Retry same confirmation" });
    expect(screen.queryByText(/Consent saved/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Retry same confirmation" }));
    expect(api.confirmWorkerTurn.mock.calls[1][0]).toEqual(api.confirmWorkerTurn.mock.calls[0][0]);
  });

  it("keeps saved or evicted owners read-only instead of replaying unknown turns", async () => {
    const api = native(); api.confirmWorkerTurn.mockRejectedValueOnce(new Error("unknown"));
    render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run this turn" }));
    await screen.findByRole("button", { name: "Retry same confirmation" });
    api.getWorkerTurns.mockResolvedValue([]);
    await userEvent.click(screen.getByRole("button", { name: "Refresh turns" }));
    await screen.findByText("Saved turn · no live owner");
    expect(screen.queryByRole("button", { name: "Retry same confirmation" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Run this turn" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Stop" })).not.toBeInTheDocument();
    expect(api.confirmWorkerTurn).toHaveBeenCalledTimes(1);
  });

  it("disables Run after status failure while preserving the cached Stop route", async () => {
    const api = native(); render(<WorkerTurns api={api} />);
    await screen.findByRole("button", { name: "Run this turn" });
    api.getWorkerTurns.mockRejectedValueOnce(new Error("secret database error"));
    await userEvent.click(screen.getByRole("button", { name: "Refresh turns" }));
    await screen.findByText(/Turn status could not be refreshed/);
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Stop" })).toBeEnabled();
    expect(screen.queryByText("Saved turn · no live owner")).not.toBeInTheDocument();
    expect(screen.queryByText(/secret database/)).not.toBeInTheDocument();
  });

  it("does not let lower revisions or changed exact review restore confirmation", async () => {
    const initial = turn(); const api = native(initial); render(<WorkerTurns api={api} />);
    await screen.findByRole("button", { name: "Run this turn" });
    api.getWorkerTurns.mockResolvedValue([{ ...initial, revision: 2 }]);
    await userEvent.click(screen.getByRole("button", { name: "Refresh turns" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled());
    api.getWorkerTurns.mockResolvedValue([{ ...initial, revision: 4, frameDigest: "replaced-frame", inputPreview: "Replaced input" }]);
    await userEvent.click(screen.getByRole("button", { name: "Refresh turns" }));
    await screen.findByText(/recorded input cannot be replaced/);
    expect(screen.queryByText("Replaced input")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Run this turn" })).toBeDisabled();
  });

  it("polls sequentially and ignores delayed status after unmount", async () => {
    vi.useFakeTimers(); const api = native(); const reply = deferred<WorkerTurnView[]>();
    api.getWorkerTurns.mockReturnValueOnce(reply.promise);
    const component = render(<WorkerTurns api={api} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getWorkerTurns).toHaveBeenCalledTimes(1);
    component.unmount();
    await act(async () => { reply.resolve([turn()]); await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getWorkerTurns).toHaveBeenCalledTimes(1);
    expect(api.confirmWorkerTurn).not.toHaveBeenCalled();
  });

  it("does not carry a prior API's live owner or late reply into a replacement API", async () => {
    const api = native(); const replacement = native(turn({ title: "Different runtime" }));
    const reply = deferred<WorkerTurnConfirmationReceipt>(); api.confirmWorkerTurn.mockReturnValueOnce(reply.promise);
    const component = render(<WorkerTurns api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Run this turn" }));
    replacement.getWorkerTurns.mockResolvedValue([]);
    component.rerender(<WorkerTurns api={replacement} />);
    await screen.findByText("No retained native turns");
    await act(async () => { reply.resolve(confirmed(api.confirmWorkerTurn.mock.calls[0][0], "acknowledged")); });
    expect(screen.queryByText(/Consent saved/)).not.toBeInTheDocument();
    expect(screen.queryByText("Implement search")).not.toBeInTheDocument();
    expect(replacement.confirmWorkerTurn).not.toHaveBeenCalled();
  });
});
