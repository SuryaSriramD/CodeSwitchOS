import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, it, vi } from "vitest";
import { ConversationContinuation } from "./ConversationContinuation";
import type { ContinuationPreview, DirectChatApi } from "./direct-chat-api";

const checkpoint = (changes: Partial<ContinuationPreview> = {}): ContinuationPreview => ({ schemaVersion: 2, handoffId: "handoff-a", sourceConversationId: "source-a", sourceProvider: "codex", targetProvider: "claude", content: "Native evidence", digest: "a".repeat(64), omittedTurns: 0, workingCopyId: "original", verification: { state: "required", reason: null, commandId: null }, ...changes });
const apiFor = () => ({ status: vi.fn(), prepare: vi.fn(), send: vi.fn(), stop: vi.fn(), previewContinuation: vi.fn().mockResolvedValue(checkpoint()), verifyContinuation: vi.fn().mockResolvedValue(checkpoint({ verification: { state: "verified", reason: null, commandId: "receipt-a" } })), cancelContinuation: vi.fn().mockResolvedValue(checkpoint({ verification: { state: "cancelled", reason: null, commandId: "cancel-a" } })), createContinuation: vi.fn() });
const propsFor = (api: DirectChatApi) => ({ api, projectId: "project-a", conversationId: "source-a", provider: "codex" as const, disabled: false, onCreated: vi.fn() });
const inspect = async () => { await userEvent.click(screen.getByRole("button", { name: "Continue with Claude Code" })); await screen.findByRole("dialog"); };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }

it("requires fresh native verification for legacy checkpoints", async () => {
  const api = apiFor(); api.previewContinuation.mockResolvedValue(checkpoint({ schemaVersion: undefined, handoffId: undefined, verification: undefined }));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  expect(screen.getByText(/historical reference/)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Verify checkpoint" })).toBeDisabled();
  expect(screen.queryByRole("button", { name: "Create continuation" })).not.toBeInTheDocument();
  expect(api.verifyContinuation).not.toHaveBeenCalled(); expect(api.createContinuation).not.toHaveBeenCalled();
});

it("keeps exact verification and cancellation receipts after lost replies", async () => {
  const api = apiFor(); api.verifyContinuation.mockRejectedValue(new Error("Verification reply lost")); api.cancelContinuation.mockRejectedValueOnce(new Error("Cancellation reply lost"));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); await screen.findByText("Verification reply lost");
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); await waitFor(() => expect(api.verifyContinuation).toHaveBeenCalledTimes(2));
  expect(api.verifyContinuation.mock.calls[1]).toEqual(api.verifyContinuation.mock.calls[0]);
  await userEvent.click(screen.getByRole("button", { name: "Cancel" })); await screen.findByText("Cancellation reply lost");
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" })); await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(api.cancelContinuation.mock.calls[1]).toEqual(api.cancelContinuation.mock.calls[0]);
  expect(api.verifyContinuation.mock.calls[0][0].commandId).not.toBe(api.cancelContinuation.mock.calls[0][0].commandId);
});

it("cancels active verification and ignores its late successful reply", async () => {
  const api = apiFor(), pending = deferred<ContinuationPreview>(); api.verifyContinuation.mockReturnValue(pending.promise);
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeEnabled();
  fireEvent(screen.getByRole("dialog"), new Event("cancel", { bubbles: true, cancelable: true }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  await act(async () => pending.resolve(checkpoint({ verification: { state: "verified", reason: null, commandId: "late-reply" } })));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument(); expect(api.createContinuation).not.toHaveBeenCalled();
});

it("recovers a running verification after remount using its retained command", async () => {
  const api = apiFor(), pending = deferred<ContinuationPreview>();
  const beforeHandoff = vi.fn().mockResolvedValue(true);
  api.verifyContinuation.mockReturnValueOnce(pending.promise);
  const first = render(<ConversationContinuation {...propsFor(api)} beforeHandoff={beforeHandoff} />);
  await inspect(); await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  const original = api.verifyContinuation.mock.calls[0][0];
  first.unmount();
  beforeHandoff.mockResolvedValue(false);
  const continuationReceipt = vi.fn().mockResolvedValue(checkpoint({ verification: { state: "running", reason: null, commandId: original.commandId } }));
  render(<ConversationContinuation {...propsFor({ ...api, continuationReceipt })} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Refresh verification" }));
  await screen.findByRole("button", { name: "Create continuation" });
  expect(api.verifyContinuation.mock.calls[1][0]).toEqual(original);
  expect(beforeHandoff).toHaveBeenCalledTimes(2);
  expect(api.createContinuation).not.toHaveBeenCalled();
  await act(async () => pending.resolve(checkpoint({ verification: { state: "verified", reason: null, commandId: original.commandId } })));
});

it("does not start another verification when a running checkpoint lacks its command identity", async () => {
  const api = apiFor();
  api.previewContinuation.mockResolvedValue(checkpoint({ verification: { state: "running", reason: null, commandId: null } }));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  expect(screen.getByRole("button", { name: "Refresh verification" })).toBeDisabled();
  expect(api.verifyContinuation).not.toHaveBeenCalled();
});

it("opens the original activation receipt after remount without creating another continuation", async () => {
  const api = apiFor(), props = propsFor(api), beforeHandoff = vi.fn().mockResolvedValue(true);
  api.createContinuation.mockRejectedValueOnce(new Error("Activation reply lost"));
  const first = render(<ConversationContinuation {...props} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  await userEvent.click(await screen.findByRole("button", { name: "Create continuation" }));
  await screen.findByText("Activation reply lost");
  const original = api.createContinuation.mock.calls[0][0]; first.unmount();
  const continuationReceipt = vi.fn().mockResolvedValue(checkpoint({ activation: { commandId: original.commandId, conversationId: "destination-a" }, verification: { state: "recoveryRequired", reason: "Saved history grants no execution authority", commandId: "verification-a" } }));
  api.createContinuation.mockResolvedValue({ conversation: { id: "destination-a", projectId: "project-a", provider: "claude", checkpoint: checkpoint() } });
  beforeHandoff.mockResolvedValue(false);
  render(<ConversationContinuation {...props} api={{ ...api, continuationReceipt }} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Open continuation" }));
  await waitFor(() => expect(props.onCreated).toHaveBeenCalledOnce());
  expect(api.createContinuation.mock.calls[1][0]).toEqual(original);
  expect(beforeHandoff).toHaveBeenCalledTimes(3);
  expect(api.previewContinuation).toHaveBeenCalledOnce();
  expect(api.verifyContinuation).toHaveBeenCalledOnce();
});

it("closes an activated checkpoint without cancelling its saved continuation", async () => {
  const api = apiFor(); api.previewContinuation.mockResolvedValue(checkpoint({ activation: { commandId: "create-a", conversationId: "destination-a" } }));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Close" }));
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  expect(api.cancelContinuation).not.toHaveBeenCalled();
});

it("retains the pending checkpoint when cancellation replies with another digest", async () => {
  const api = apiFor(); api.cancelContinuation.mockResolvedValueOnce(checkpoint({ digest: "b".repeat(64), verification: { state: "cancelled", reason: null, commandId: "other" } }));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await screen.findByText(/cancellation response did not match this checkpoint/);
  expect(screen.getByRole("dialog")).toBeInTheDocument();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  expect(api.cancelContinuation.mock.calls[1]).toEqual(api.cancelContinuation.mock.calls[0]);
});

it("keeps a native handoff visible when its cancellation command is unavailable", async () => {
  const api: DirectChatApi = { ...apiFor(), cancelContinuation: undefined };
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await screen.findByText(/Native cancellation is unavailable/);
  expect(screen.getByRole("dialog")).toBeInTheDocument();
});

it("rejects verification for another checkpoint and exposes native drift blockers", async () => {
  const api = apiFor(); api.verifyContinuation.mockResolvedValue(checkpoint({ digest: "b".repeat(64), verification: { state: "verified", reason: null, commandId: "other" } }));
  const view = render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); await screen.findByText(/checkpoint changed/);
  expect(screen.queryByRole("button", { name: "Create continuation" })).not.toBeInTheDocument(); view.unmount();
  api.previewContinuation.mockResolvedValue(checkpoint({ blockedReasons: ["The working copy has an unsettled writer."] }));
  render(<ConversationContinuation {...propsFor(api)} />); await inspect();
  expect(screen.getByText("The working copy has an unsettled writer.")).toBeInTheDocument(); expect(screen.getByRole("button", { name: "Verify checkpoint" })).toBeDisabled();
});

it("checks editor state again before verification and activation", async () => {
  const api = apiFor(), beforeHandoff = vi.fn().mockResolvedValueOnce(true).mockResolvedValueOnce(false).mockResolvedValueOnce(true).mockResolvedValueOnce(false);
  render(<ConversationContinuation {...propsFor(api)} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); expect(api.verifyContinuation).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  await userEvent.click(await screen.findByRole("button", { name: "Create continuation" })); expect(api.createContinuation).not.toHaveBeenCalled();
  expect(beforeHandoff).toHaveBeenCalledTimes(4);
});

it("does not capture anything when saving is cancelled", async () => {
  const api = apiFor(); render(<ConversationContinuation {...propsFor(api)} beforeHandoff={async () => false} />);
  await userEvent.click(screen.getByRole("button", { name: "Continue with Claude Code" }));
  expect(api.previewContinuation).not.toHaveBeenCalled(); expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

it("yields the checkpoint modal to the editor prompt and restores it when saving is cancelled", async () => {
  const api = apiFor(), answer = deferred<boolean>();
  const beforeHandoff = vi.fn().mockResolvedValueOnce(true).mockImplementationOnce(() => {
    expect(document.querySelector("dialog")).not.toHaveAttribute("open");
    return answer.promise;
  });
  render(<ConversationContinuation {...propsFor(api)} beforeHandoff={beforeHandoff} />); await inspect();
  const modal = screen.getByRole("dialog");
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  expect(modal).not.toHaveAttribute("open");
  await act(async () => answer.resolve(false));
  expect(modal).toHaveAttribute("open"); expect(api.verifyContinuation).not.toHaveBeenCalled();
});

it("retains the activation receipt when the destination response names another checkpoint", async () => {
  const api = apiFor(), props = propsFor(api);
  api.createContinuation.mockResolvedValue({ conversation: { id: "destination-a", projectId: "project-a", provider: "claude", checkpoint: { sourceConversationId: "source-a", sourceProvider: "codex", targetProvider: "claude", digest: "b".repeat(64), omittedTurns: 0 } } });
  render(<ConversationContinuation {...props} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  await userEvent.click(await screen.findByRole("button", { name: "Create continuation" }));
  await screen.findByText(/destination did not confirm this exact source checkpoint/);
  expect(props.onCreated).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Create continuation" }));
  await waitFor(() => expect(api.createContinuation).toHaveBeenCalledTimes(2));
  expect(api.createContinuation.mock.calls[1]).toEqual(api.createContinuation.mock.calls[0]);
});

it("recovers submitted verification and activation receipts without asking to save newer drafts", async () => {
  const api = apiFor(), props = propsFor(api), beforeHandoff = vi.fn().mockResolvedValue(true);
  api.verifyContinuation.mockRejectedValueOnce(new Error("Verification reply lost"));
  api.createContinuation.mockRejectedValueOnce(new Error("Activation reply lost")).mockResolvedValue({ conversation: { id: "destination-a", projectId: "project-a", provider: "claude", checkpoint: checkpoint() } });
  render(<ConversationContinuation {...props} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); await screen.findByText("Verification reply lost");
  beforeHandoff.mockResolvedValue(false);
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  await screen.findByRole("button", { name: "Create continuation" });
  expect(beforeHandoff).toHaveBeenCalledTimes(2);
  expect(api.verifyContinuation.mock.calls[1]).toEqual(api.verifyContinuation.mock.calls[0]);
  beforeHandoff.mockResolvedValue(true);
  await userEvent.click(screen.getByRole("button", { name: "Create continuation" })); await screen.findByText("Activation reply lost");
  beforeHandoff.mockResolvedValue(false);
  await userEvent.click(screen.getByRole("button", { name: "Create continuation" }));
  await waitFor(() => expect(props.onCreated).toHaveBeenCalledOnce());
  expect(beforeHandoff).toHaveBeenCalledTimes(3);
  expect(api.createContinuation.mock.calls[1]).toEqual(api.createContinuation.mock.calls[0]);
});

it("returns to editor admission after native confirms the request has no receipt and needs saved buffers", async () => {
  const api = apiFor(), beforeHandoff = vi.fn().mockResolvedValue(true);
  api.verifyContinuation.mockRejectedValueOnce("Save all editor buffers before continuing with another provider.");
  render(<ConversationContinuation {...propsFor(api)} beforeHandoff={beforeHandoff} />); await inspect();
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" })); await screen.findByText(/Save all editor buffers/);
  beforeHandoff.mockResolvedValue(false);
  await userEvent.click(screen.getByRole("button", { name: "Verify checkpoint" }));
  expect(beforeHandoff).toHaveBeenCalledTimes(3); expect(api.verifyContinuation).toHaveBeenCalledOnce();
});
