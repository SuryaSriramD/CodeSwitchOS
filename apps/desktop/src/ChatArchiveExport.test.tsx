import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ChatExportApi, ChatExportOperation, ChatExportPage, ChatExportPreviewRequest, ChatExportSaveRequest } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-export-wire-v1.json";
import { ChatArchiveExport } from "./ChatArchiveExport";
import { deferred, snapshot as historySnapshot } from "./project-history-test-fixtures";

const ready = (operationId = fixture.ready.operationId) => ({ ...structuredClone(fixture.ready), operationId }) as ChatExportOperation;
function preparing(operationId: string): ChatExportOperation {
  const value = ready(operationId) as Extract<ChatExportOperation, { phase: "ready" }>;
  const { seal: _seal, ...rest } = value;
  return { ...rest, controlRevision: 1, phase: "preparing", progress: { ...value.progress, revision: 1, afterSequence: 0 } };
}
function apiFixture() {
  return {
    transport: "native", getChatExportContext: vi.fn().mockResolvedValue(structuredClone(fixture.context)),
    previewChatExport: vi.fn(async (request: ChatExportPreviewRequest) => ready(request.requestId)),
    saveChatExport: vi.fn(async (request: ChatExportSaveRequest) => ({ ...structuredClone(fixture.saved), operationId: request.requestId }) as ChatExportOperation),
    inspectChatExport: vi.fn(), cancelChatExport: vi.fn(), listChatExportOperations: vi.fn().mockResolvedValue(structuredClone(fixture.page) as ChatExportPage),
  } satisfies ChatExportApi & { transport: string };
}
function snapshot() { const value = historySnapshot(); return { ...value, project: { ...value.project!, id: fixture.context.projectId } }; }
async function preview() { fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); return screen.findByRole("button", { name: "Choose destination and export this preview" }); }

describe("portable chat export controls", () => {
  it("requires preview and exact explicit save approval without starting work on mount", async () => {
    const api = apiFixture(); render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    expect(api.getChatExportContext).not.toHaveBeenCalled(); expect(api.previewChatExport).not.toHaveBeenCalled();
    fireEvent.click(await preview());
    await screen.findByText(/Saved history.codeswitch-history.tar/);
    expect(api.saveChatExport).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      projectId: fixture.context.projectId, expectedLifecycleGeneration: 7, expectedRevision: 0,
      previewOperationId: api.previewChatExport.mock.calls[0][0].requestId, expectedPreviewRevision: 2, previewDigest: fixture.ready.seal.previewDigest,
    }));
  });
  it("recovers a lost submission by original ID and rejects its delayed same-version running reply", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.previewChatExport.mockReturnValue(pending.promise);
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledOnce());
    const id = api.previewChatExport.mock.calls[0][0].requestId;
    api.inspectChatExport.mockResolvedValue({ ...preparing(id), phase: "interrupted", partial: false, reason: "Original worker is unavailable" });
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByText("Original worker is unavailable");
    await act(async () => pending.resolve(preparing(id)));
    expect(screen.getByText(`Operation ${id}: interrupted`)).toBeInTheDocument(); expect(api.previewChatExport).toHaveBeenCalledOnce();
    expect(api.inspectChatExport).toHaveBeenCalledWith({ projectId: fixture.context.projectId, operationId: id });
  });
  it("keeps an absent original request inspectable without replaying or permitting replacement", async () => {
    const api = apiFixture(); api.previewChatExport.mockImplementation(() => new Promise(() => {})); api.inspectChatExport.mockResolvedValue(null);
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledOnce());
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByText(/no saved operation yet/);
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled(); expect(api.previewChatExport).toHaveBeenCalledOnce();
  });
  it("preserves the revision floor after a failed inspection hides displayed content", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.previewChatExport.mockReturnValue(pending.promise);
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledOnce());
    const id = api.previewChatExport.mock.calls[0][0].requestId;
    api.inspectChatExport.mockResolvedValueOnce(ready(id)).mockRejectedValueOnce(new Error("Project access is unavailable"));
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByRole("button", { name: "Choose destination and export this preview" });
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByRole("alert");
    await act(async () => pending.resolve(preparing(id)));
    expect(screen.queryByRole("region", { name: "Selected export operation" })).not.toBeInTheDocument(); expect(api.previewChatExport).toHaveBeenCalledOnce();
  });
  it("refuses a successful save receipt for a different approved preview", async () => {
    const api = apiFixture(); api.saveChatExport.mockImplementation(async request => ({ ...structuredClone(fixture.saved), operationId: request.requestId, seal: { ...fixture.saved.seal, previewDigest: "c".repeat(64) } }) as ChatExportOperation);
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />); fireEvent.click(await preview());
    expect(await screen.findByRole("alert")).toHaveTextContent("does not match the preview you approved");
    expect(screen.queryByText(/Saved history.codeswitch-history.tar/)).not.toBeInTheDocument(); expect(api.saveChatExport).toHaveBeenCalledOnce();
  });
  it("reuses uncertain Stop identity, then permits a new explicit Stop only after a later active control revision", async () => {
    const api = apiFixture(); api.cancelChatExport.mockRejectedValue(new Error("Stop reply lost"));
    api.saveChatExport.mockImplementation(async request => {
      const value: ChatExportOperation = { ...preparing(request.requestId), operationKind: "save", phase: "choosingDestination" };
      api.inspectChatExport.mockResolvedValue(value); return value;
    });
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />); fireEvent.click(await preview());
    fireEvent.click(await screen.findByRole("button", { name: "Stop export" })); await screen.findByRole("alert");
    const original = api.cancelChatExport.mock.calls[0][0];
    fireEvent.click(screen.getByRole("button", { name: "Retry unconfirmed Stop" })); await waitFor(() => expect(api.cancelChatExport).toHaveBeenCalledTimes(2));
    expect(api.cancelChatExport.mock.calls[1][0]).toEqual(original);
    api.inspectChatExport.mockResolvedValue({ ...preparing(original.operationId), operationKind: "save", phase: "writing", controlRevision: 2, fileName: "history.codeswitch-history.tar" });
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByRole("button", { name: "Stop export" });
    fireEvent.click(screen.getByRole("button", { name: "Stop export" })); await waitFor(() => expect(api.cancelChatExport).toHaveBeenCalledTimes(3));
    const next = api.cancelChatExport.mock.calls[2][0]; expect(next.expectedRevision).toBe(2); expect(next.requestId).not.toBe(original.requestId); expect(next.operationId).toBe(original.operationId);
  });
  it("retains the original request when a same-project snapshot revision changes", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.previewChatExport.mockReturnValue(pending.promise);
    const initial = snapshot(), view = render(<ChatArchiveExport api={api} snapshot={initial} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledOnce());
    const id = api.previewChatExport.mock.calls[0][0].requestId;
    view.rerender(<ChatArchiveExport api={api} snapshot={{ ...initial, revision: initial.revision + 1 }} />);
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled();
    await act(async () => pending.resolve(ready(id)));
    expect(screen.queryByRole("region", { name: "Selected export operation" })).not.toBeInTheDocument();
    api.inspectChatExport.mockResolvedValue(ready(id)); fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    await screen.findByRole("button", { name: "Choose destination and export this preview" });
    expect(api.inspectChatExport).toHaveBeenCalledWith({ projectId: initial.project!.id, operationId: id });
    expect(api.previewChatExport).toHaveBeenCalledOnce();
  });
  it("requires a fresh inspection after access failure even when a delayed submission has the same terminal revisions", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.saveChatExport.mockReturnValue(pending.promise);
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />); fireEvent.click(await preview());
    await waitFor(() => expect(api.saveChatExport).toHaveBeenCalledOnce()); const id = api.saveChatExport.mock.calls[0][0].requestId;
    const value = { ...structuredClone(fixture.saved), operationId: id } as ChatExportOperation;
    api.inspectChatExport.mockResolvedValueOnce(value).mockRejectedValueOnce(new Error("Project access unavailable")).mockResolvedValue(value);
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByText(/Saved history.codeswitch-history.tar/);
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByRole("alert");
    await act(async () => pending.resolve(value));
    expect(screen.queryByRole("region", { name: "Selected export operation" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" })); await screen.findByText(/Saved history.codeswitch-history.tar/);
    expect(api.saveChatExport).toHaveBeenCalledOnce();
  });
  it("supersedes a lost read across snapshot changes and rejects its late response", async () => {
    const api = apiFixture(), lost = deferred<ChatExportOperation>();
    const initial = snapshot(), view = render(<ChatArchiveExport api={api} snapshot={initial} />); await preview();
    const id = api.previewChatExport.mock.calls[0][0].requestId;
    api.inspectChatExport.mockReturnValueOnce(lost.promise).mockResolvedValue(ready(id));
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    view.rerender(<ChatArchiveExport api={api} snapshot={{ ...initial, revision: initial.revision + 1 }} />);
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    await screen.findByRole("button", { name: "Choose destination and export this preview" }); expect(api.inspectChatExport).toHaveBeenCalledTimes(2);
    await act(async () => lost.resolve(preparing(id)));
    expect(screen.getByText(`Operation ${id}: ready`)).toBeInTheDocument(); expect(api.previewChatExport).toHaveBeenCalledOnce();
  });
  it("cannot forget an unresolved submission by selecting an older saved export", async () => {
    const api = apiFixture(); api.previewChatExport.mockRejectedValue(new Error("Submission reply lost"));
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await screen.findByRole("alert");
    const id = api.previewChatExport.mock.calls[0][0].requestId;
    fireEvent.click(screen.getByRole("button", { name: "Find previous export operations" }));
    const previous = await screen.findByRole("region", { name: "Previous export operations" });
    for (const button of within(previous).getAllByRole("button", { name: "Inspect saved export" })) expect(button).toBeDisabled();
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled();
    api.inspectChatExport.mockResolvedValue(ready(id)); fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    await screen.findByRole("button", { name: "Choose destination and export this preview" });
    expect(api.inspectChatExport).toHaveBeenCalledWith({ projectId: fixture.context.projectId, operationId: id });
    expect(api.previewChatExport).toHaveBeenCalledOnce();
  });
  it("retains unresolved submission and Stop identities across leaving and reopening Context", async () => {
    const api = apiFixture(); api.previewChatExport.mockRejectedValueOnce(new Error("Preview reply lost"));
    let view = render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await screen.findByRole("alert");
    const id = api.previewChatExport.mock.calls[0][0].requestId; view.unmount();
    view = render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled();
    api.inspectChatExport.mockResolvedValue(ready(id)); fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    fireEvent.click(await screen.findByRole("button", { name: "Choose destination and export this preview" })); await screen.findByText(/Saved history.codeswitch-history.tar/);
    // A later running save loses its Stop acknowledgment before the pane closes.
    const running = { ...preparing(crypto.randomUUID()), operationKind: "save", phase: "writing", controlRevision: 2, fileName: "history.codeswitch-history.tar" } as ChatExportOperation;
    api.inspectChatExport.mockResolvedValue(running);
    api.listChatExportOperations.mockResolvedValue({ ...structuredClone(fixture.page), operations: [running], nextOperationId: running.operationId, throughOperationId: running.operationId });
    fireEvent.click(screen.getByRole("button", { name: "Find previous export operations" }));
    fireEvent.click(await screen.findByRole("button", { name: "Inspect saved export" })); await screen.findByRole("button", { name: "Stop export" });
    api.cancelChatExport.mockRejectedValue(new Error("Stop reply lost")); fireEvent.click(screen.getByRole("button", { name: "Stop export" })); await screen.findByRole("alert");
    const stop = api.cancelChatExport.mock.calls[0][0]; view.unmount();
    render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    fireEvent.click(await screen.findByRole("button", { name: "Retry unconfirmed Stop" }));
    await waitFor(() => expect(api.cancelChatExport).toHaveBeenCalledTimes(2)); expect(api.cancelChatExport.mock.calls[1][0]).toEqual(stop);
  });
  it("does not let a stale Context instance replace a newer unresolved operation with Stop", async () => {
    const api = apiFixture(); api.saveChatExport.mockImplementation(async request => ({ ...preparing(request.requestId), operationKind: "save", phase: "writing" }));
    const first = render(<ChatArchiveExport api={api} snapshot={snapshot()} />); fireEvent.click(await preview());
    await screen.findByRole("button", { name: "Stop export" }); const original = api.saveChatExport.mock.calls[0][0].requestId;
    api.inspectChatExport.mockResolvedValue({ ...structuredClone(fixture.saved), operationId: original });
    const second = render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(within(second.container).getByRole("button", { name: "Inspect original export status" }));
    await within(second.container).findByText(/Saved history.codeswitch-history.tar/);
    api.previewChatExport.mockImplementation(() => new Promise(() => {}));
    fireEvent.click(within(second.container).getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledTimes(2));
    const next = api.previewChatExport.mock.calls[1][0].requestId;
    fireEvent.click(within(first.container).getByRole("button", { name: "Stop export" }));
    expect(api.cancelChatExport).not.toHaveBeenCalled(); expect(await within(first.container).findByRole("alert")).toHaveTextContent("selected export changed");
    first.unmount(); second.unmount(); render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    expect(screen.getByText(new RegExp(`original request is ${next}`))).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Preview project export" })).toBeDisabled();
  });
  it("discards a late old-project response and never exposes export in browser preview", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.previewChatExport.mockReturnValue(pending.promise);
    const view = render(<ChatArchiveExport api={api} snapshot={snapshot()} />);
    fireEvent.click(screen.getByRole("button", { name: "Preview project export" })); await waitFor(() => expect(api.previewChatExport).toHaveBeenCalledOnce());
    const next = snapshot(); next.project = { ...next.project!, id: "99999999-9999-4999-8999-999999999999" }; view.rerender(<ChatArchiveExport api={api} snapshot={next} />);
    await act(async () => pending.resolve(ready(api.previewChatExport.mock.calls[0][0].requestId)));
    expect(screen.queryByRole("region", { name: "Selected export operation" })).not.toBeInTheDocument();
    view.rerender(<ChatArchiveExport api={{ ...api, transport: "browser-preview" }} snapshot={next} />);
    expect(within(screen.getByRole("region", { name: "Chat archive export" })).getByRole("button", { name: "Preview project export" })).toBeDisabled();
  });
});
