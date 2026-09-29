import { chooseApplicationMenu } from "./app-test-navigation";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ApprovalRequestView, ApprovalTurnView, ToolDecisionInput, ToolDecisionReceipt } from "@codeswitchos/shared";
import { ToolApprovals } from "./ToolApprovals";
import { App } from "./App";
import { createDemoApi } from "./demo";
import { deferred, id, inputApi } from "./worker-input-test-fixtures";

const request = (fields: Partial<ApprovalRequestView> = {}): ApprovalRequestView => ({
  approvalId: "approval-a", identityDigest: "a".repeat(64), revision: 3,
  review: { kind: "Command", command: "pnpm test", cwd: "/managed/project", reason: "Check the change", files: [] },
  detailsOmitted: false, deadlineMs: Date.now() + 60000, validity: "pending", decision: null,
  response: "none", nativeResolved: false, userDecisionAvailable: true, approveOnceAvailable: true, ...fields,
});
const turn = (fields: Partial<ApprovalTurnView> = {}): ApprovalTurnView => ({
  dispatchId: "dispatch-a", projectId: "project-a", runId: "run-a", actionId: "action-a", revision: 3,
  phase: "running", requests: [request()], commands: [], error: null, live: true, ...fields,
});
const receipt = (input: ToolDecisionInput, state: ToolDecisionReceipt["state"] = "queued"): ToolDecisionReceipt => ({
  commandId: input.commandId, request: input, state, message: null,
});
const native = () => ({
  ...createDemoApi(), transport: "native" as const,
  getToolApprovals: vi.fn().mockResolvedValue([turn()]),
  getToolApprovalHistory: vi.fn().mockResolvedValue({ turns: [], nextCursor: null }),
  decideToolRequest: vi.fn((input: ToolDecisionInput) => Promise.resolve(receipt(input))),
});
const nativeWithInputs = () => {
  const inputs = inputApi();
  return { ...native(), getWorkerInputRequests: inputs.getWorkerInputRequests, getWorkerTurns: inputs.getWorkerTurns,
    answerWorkerInput: inputs.answerWorkerInput, stopWorkerTurn: inputs.stopWorkerTurn };
};
afterEach(() => vi.useRealTimers());

describe("native tool requests", () => {
  it("embeds original input answers without sharing the tool decision busy lane", async () => {
    const api = nativeWithInputs();
    const pending = deferred<ToolDecisionReceipt>();
    api.decideToolRequest.mockReturnValueOnce(pending.promise);
    render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
    expect(screen.getByRole("button", { name: "Refresh requests" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Refresh input and Stop status" })).toBeEnabled();
    await userEvent.click(await screen.findByRole("radio", { name: /Local/ }));
    await userEvent.click(screen.getByRole("button", { name: "Send answers" }));
    await screen.findByText(/Answer queued/);
    await userEvent.click(screen.getByRole("button", { name: `Stop original task ${id(4)}` }));
    expect(api.stopWorkerTurn).toHaveBeenCalledOnce();
    expect(api.answerWorkerInput).toHaveBeenCalledOnce();
    expect(api.decideToolRequest).toHaveBeenCalledOnce();
  });

  it("exposes input controls through existing app navigation without dispatching work", async () => {
    const api = nativeWithInputs();
    render(<App initialView="workspace" api={api} />);
    await screen.findByRole("button", { name: "Application menu" });
  chooseApplicationMenu("Settings");
    await userEvent.click(screen.getByRole("button", { name: "Workspace tools" }));
    await userEvent.click(await screen.findByRole("button", { name: /^Tool requests/ }));
    await screen.findByRole("heading", { name: "Worker input requests" });
    expect(await screen.findByRole("radio", { name: /Local/ })).not.toBeChecked();
    expect(api.answerWorkerInput).not.toHaveBeenCalled();
    expect(api.stopWorkerTurn).not.toHaveBeenCalled();
    expect(api.decideToolRequest).not.toHaveBeenCalled();
  });

  it("opens through application navigation and never creates a turn", async () => {
    const api = native(); render(<App initialView="workspace" api={api} />);
    await screen.findByRole("button", { name: "Application menu" });
  chooseApplicationMenu("Settings");
    await userEvent.click(screen.getByRole("button", { name: "Workspace tools" }));
    await userEvent.click(await screen.findByRole("button", { name: /^Tool requests/ }));
    await screen.findByText("pnpm test");
    expect(api.decideToolRequest).not.toHaveBeenCalled();
  });

  it("does not invent approvals in browser preview", () => {
    const api = createDemoApi(); api.getToolApprovals = vi.fn();
    render(<ToolApprovals api={api} />);
    expect(screen.getByText(/Open the desktop app/)).toBeInTheDocument();
    expect(api.getToolApprovals).not.toHaveBeenCalled();
  });

  it("submits one exact user choice without transmitting command text or authority", async () => {
    const api = native(); render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
    await screen.findByText("Decision queued");
    expect(api.decideToolRequest).toHaveBeenCalledExactlyOnceWith({
      dispatchId: "dispatch-a", approvalId: "approval-a", expectedRevision: 3,
      identityDigest: "a".repeat(64), commandId: expect.any(String), choice: "approveOnce",
    });
    expect(screen.queryByRole("button", { name: "Approve once" })).not.toBeInTheDocument();
    expect(api.decideToolRequest.mock.calls[0][0]).not.toHaveProperty("command");
    expect(api.decideToolRequest.mock.calls[0][0]).not.toHaveProperty("actor");
  });

  it.each([["Deny", "deny"], ["Stop task", "stop"]] as const)("keeps %s separate", async (label, choice) => {
    const api = native(); render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: label }));
    expect(api.decideToolRequest.mock.calls[0][0].choice).toBe(choice);
  });

  it("retains an unknown response through navigation and retries the exact command", async () => {
    const api = native(); api.decideToolRequest.mockRejectedValueOnce(new Error("secret raw failure"));
    const first = render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
    await screen.findByRole("button", { name: "Retry same decision" });
    const original = api.decideToolRequest.mock.calls[0][0];
    expect(screen.queryByText(/secret raw failure/)).not.toBeInTheDocument();
    first.unmount(); render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Retry same decision" }));
    await screen.findByText("Decision queued");
    expect(api.decideToolRequest.mock.calls[1][0]).toEqual(original);
  });

  it("restores a core retry receipt without minting a new decision", async () => {
    const api = native();
    const original: ToolDecisionInput = { dispatchId: "dispatch-a", approvalId: "approval-a", expectedRevision: 2, identityDigest: "a".repeat(64), commandId: "original", choice: "deny" };
    api.getToolApprovals.mockResolvedValue([turn({ commands: [receipt(original, "retryRequired")] })]);
    render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Retry same decision" }));
    expect(api.decideToolRequest).toHaveBeenCalledExactlyOnceWith(original);
  });

  it("does not offer a futile retry after the live owner is gone", async () => {
    const api = native();
    const original: ToolDecisionInput = { dispatchId: "dispatch-a", approvalId: "approval-a", expectedRevision: 2, identityDigest: "a".repeat(64), commandId: "uncertain-command", choice: "approveOnce" };
    api.getToolApprovals.mockResolvedValue([turn({ live: false, phase: "retryRequired", commands: [receipt(original, "reconciliationRequired")] })]);
    render(<ToolApprovals api={api} />);
    await screen.findByText("Decision outcome needs reconciliation; no response will be replayed");
    expect(screen.queryByRole("button", { name: "Retry same decision" })).not.toBeInTheDocument();
    expect(api.decideToolRequest).not.toHaveBeenCalled();
  });

  it("keeps saved interrupted and uncertain requests read-only", async () => {
    const api = native(); api.getToolApprovals.mockResolvedValue([]);
    api.getToolApprovalHistory.mockResolvedValue({ turns: [turn({ live: false, phase: "finished", requests: [request({ validity: "interrupted", response: "uncertain", userDecisionAvailable: false, approveOnceAvailable: false })] })], nextCursor: null });
    render(<ToolApprovals api={api} />);
    await screen.findByText("Interrupted after restart");
    expect(screen.getByText("Response delivery uncertain")).toBeInTheDocument();
    expect(screen.getByText("Saved history · decisions unavailable")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Approve once" })).not.toBeInTheDocument();
    expect(api.decideToolRequest).not.toHaveBeenCalled();
  });

  it("disables approval without qualified scope while retaining deny and stop", async () => {
    const api = native(); api.getToolApprovals.mockResolvedValue([turn({ requests: [request({ approveOnceAvailable: false })] })]);
    render(<ToolApprovals api={api} />);
    expect(await screen.findByRole("button", { name: "Approve once" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Deny" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Stop task" })).toBeEnabled();
  });

  it("does not allow expired, omitted or resolved requests to be approved", async () => {
    const api = native(); api.getToolApprovals.mockResolvedValue([turn({ requests: [request({ deadlineMs: Date.now() - 1000 })] })]);
    const first = render(<ToolApprovals api={api} />);
    await screen.findByText("Request expired");
    expect(screen.queryByRole("button", { name: "Approve once" })).not.toBeInTheDocument();
    first.unmount(); api.getToolApprovals.mockResolvedValue([turn({ requests: [request({ detailsOmitted: true })] })]);
    const second = render(<ToolApprovals api={api} />);
    expect(await screen.findByRole("button", { name: "Approve once" })).toBeDisabled();
    expect(screen.queryByText("pnpm test")).not.toBeInTheDocument();
    second.unmount(); api.getToolApprovals.mockResolvedValue([turn({ requests: [request({ nativeResolved: true })] })]);
    render(<ToolApprovals api={api} />);
    await screen.findByText("The provider reported this request resolved.");
    expect(screen.queryByRole("button", { name: "Approve once" })).not.toBeInTheDocument();
  });

  it("keeps live controls available when history blocks or fails", async () => {
    const api = native(); let fail!: (error: unknown) => void;
    api.getToolApprovalHistory.mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = reject; }));
    render(<ToolApprovals api={api} />);
    expect(await screen.findByRole("button", { name: "Deny" })).toBeEnabled();
    await act(async () => { fail(new Error("private archive detail")); });
    await screen.findByText("Saved request history could not be loaded. Live requests remain available.");
    expect(screen.getByRole("button", { name: "Deny" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Stop task" })).toBeEnabled();
    expect(screen.queryByText(/private archive/)).not.toBeInTheDocument();
  });

  it("polls sequentially and discards late responses after navigation", async () => {
    vi.useFakeTimers(); const api = native(); let respond!: (value: ApprovalTurnView[]) => void;
    api.getToolApprovals.mockImplementationOnce(() => new Promise((resolve) => { respond = resolve; }));
    const component = render(<ToolApprovals api={api} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getToolApprovals).toHaveBeenCalledTimes(1);
    component.unmount();
    await act(async () => { respond([turn()]); await vi.advanceTimersByTimeAsync(5000); });
    expect(api.getToolApprovals).toHaveBeenCalledTimes(1);
    expect(api.decideToolRequest).not.toHaveBeenCalled();
  });

  it("keeps live decisions usable during a blocked older-history read", async () => {
    const api = native();
    api.getToolApprovalHistory.mockResolvedValueOnce({ turns: [], nextCursor: "older" });
    render(<ToolApprovals api={api} />);
    const more = await screen.findByRole("button", { name: "Load older requests" });
    api.getToolApprovalHistory.mockImplementationOnce(() => new Promise(() => {}));
    await userEvent.click(more);
    expect(screen.getByRole("button", { name: "Load older requests" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Deny" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Stop task" })).toBeEnabled();
    await userEvent.click(screen.getByRole("button", { name: "Deny" }));
    expect(api.decideToolRequest).toHaveBeenCalledTimes(1);
  });

  it("ends a rejected-before-enqueue retry when a fresh snapshot has no owner", async () => {
    const api = native(); api.decideToolRequest.mockRejectedValueOnce("request already closed");
    render(<ToolApprovals api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Approve once" }));
    await screen.findByRole("button", { name: "Retry same decision" });
    api.getToolApprovals.mockResolvedValue([]);
    api.getToolApprovalHistory.mockResolvedValue({ turns: [turn({ live: false })], nextCursor: null });
    await userEvent.click(screen.getByRole("button", { name: "Refresh requests" }));
    await screen.findByText("Decision outcome needs reconciliation; no response will be replayed");
    expect(screen.queryByRole("button", { name: "Retry same decision" })).not.toBeInTheDocument();
    expect(api.decideToolRequest).toHaveBeenCalledTimes(1);
  });

  it("never restores live authority from a newer cached row after owner eviction", async () => {
    const api = native();
    api.getToolApprovals.mockResolvedValue([turn({ revision: 9, requests: [request({ revision: 9 })] })]);
    api.getToolApprovalHistory.mockResolvedValue({ turns: [turn({ live: false, revision: 3 })], nextCursor: null });
    render(<ToolApprovals api={api} />);
    await screen.findByRole("button", { name: "Approve once" });
    api.getToolApprovals.mockResolvedValue([]);
    await userEvent.click(screen.getByRole("button", { name: "Refresh requests" }));
    await screen.findByText("Saved request · no live owner");
    expect(screen.queryByRole("button", { name: "Approve once" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Deny" })).not.toBeInTheDocument();
  });

  it.each([false, true])("accepts only an exact late receipt after provisional reconciliation (mismatch=%s)", async (mismatch) => {
    vi.useFakeTimers(); const api = native();
    api.getToolApprovalHistory.mockResolvedValue({ turns: [turn({ live: false })], nextCursor: null });
    let answer!: (value: ToolDecisionReceipt) => void;
    api.decideToolRequest.mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    await act(async () => { render(<ToolApprovals api={api} />); });
    await act(async () => { fireEvent.click(screen.getByRole("button", { name: "Approve once" })); });
    const original = api.decideToolRequest.mock.calls[0][0];
    api.getToolApprovals.mockResolvedValue([]);
    await act(async () => { await vi.advanceTimersByTimeAsync(750); });
    expect(screen.getByText("Decision outcome needs reconciliation; no response will be replayed")).toBeInTheDocument();
    await act(async () => { answer(receipt(mismatch ? { ...original, choice: "stop" } : original, "applied")); });
    if (mismatch) {
      expect(screen.queryByText("Decision saved")).not.toBeInTheDocument();
      expect(screen.getByText("Decision outcome needs reconciliation; no response will be replayed")).toBeInTheDocument();
    } else expect(screen.getByText("Decision saved")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry same decision" })).not.toBeInTheDocument();
  });

  it("loads bounded history pages and does not restart an exhausted cursor", async () => {
    const api = native(); api.getToolApprovals.mockResolvedValue([]);
    api.getToolApprovalHistory.mockResolvedValue({ turns: [], nextCursor: "first-page" });
    render(<ToolApprovals api={api} />);
    const older = await screen.findByRole("button", { name: "Load older requests" });
    api.getToolApprovalHistory.mockResolvedValueOnce({ turns: [turn({ live: false })], nextCursor: null });
    await userEvent.click(older);
    await waitFor(() => expect(screen.queryByRole("button", { name: "Load older requests" })).not.toBeInTheDocument());
    expect(api.getToolApprovalHistory).toHaveBeenCalledWith({ projectId: null, after: "first-page", limit: 16 });
  });
});
