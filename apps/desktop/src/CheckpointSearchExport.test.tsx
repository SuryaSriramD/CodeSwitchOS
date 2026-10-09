import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ChatExportCheckpointRequest, ChatExportCheckpointSelector, ChatExportOperation, ChatExportSaveRequest, CheckpointSearchHit } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-export-wire-v1.json";
import { CheckpointSearch } from "./CheckpointSearch";
import { validateChatExportOperation } from "./chat-export-validation";
import { deferred } from "./project-history-test-fixtures";
const project = fixture.context.projectId;
const conversation = "10000000-0000-4000-8000-000000000003", command = "10000000-0000-4000-8000-000000000004";
const snapshot = { revision: 1, project: { id: project } };
const source = { epoch: project, revision: "3", lifecycleRevision: "7", canonicalBodySha256: "b".repeat(64), canonicalBodyBytes: "200" };
function selected(): ChatExportCheckpointSelector { return { conversationId: conversation, checkpointCommandId: command, expectedDigest: "a".repeat(64), expectedSources: { header: { ...source }, handoff: null } }; }
const hit = (): CheckpointSearchHit => ({ title: "Saved checkpoint", provider: "codex", reference: { projectId: project, conversationId: conversation, checkpointCommandId: command, expectedDigest: "a".repeat(64), headerSource: { ...source }, handoffSource: null } });
function ready(id: string, selector = selected()): ChatExportOperation {
  const checkpoints = { previewOperationId: id, codec: "codeswitchos.continuation-checkpoint.evidence.v1" as const, count: 1, selectors: [selector], normalizedBytes: 100, digest: "c".repeat(64), maxSelected: 16 as const, maxNormalizedBytes: 1048576 as const };
  return { ...structuredClone(fixture.ready), operationId: id, checkpoints,
    progress: { ...structuredClone(fixture.ready.progress), checkpoints: { afterIndex: 1, normalizedBytes: 100, digest: checkpoints.digest } },
    seal: { ...structuredClone(fixture.ready.seal), format: "codeswitchos.project-evidence.v4", checkpoints } } as ChatExportOperation;
}
function apiFixture() {
  return { transport: "native",
    searchCheckpointEvidence: vi.fn().mockResolvedValue({ state: "available", page: { projectId: project, inspectedConversations: 1, unavailableConversations: 0, matches: [hit()], nextCursor: null, titleOnly: true, discoveryComplete: false, executionAvailable: false } }),
    readSearchedCheckpointEvidence: vi.fn().mockResolvedValue({ state: "available", evidence: { schema: "codeswitchos.continuation-checkpoint.evidence.v1", projectId: project, conversationId: conversation, checkpointCommandId: command, checkpointSchemaVersion: 1, handoffId: null, sourceConversationId: command, sourceProvider: "claude", targetProvider: "codex", content: "Exact searched original context", contentSha256: "a".repeat(64), recordedOmittedTurns: 0, recordedOmissions: [], recordedDenials: { commands: true, fileWrites: true }, headerSource: { ...source }, handoffSource: null, interpretation: "historicalDtoWithLegacyDefaults", rawProviderEvidenceAvailable: false, executionAvailable: false, omissions: ["No original raw provider evidence."] } }),
    getChatExportContext: vi.fn().mockResolvedValue(structuredClone(fixture.context)),
    previewCheckpointExport: vi.fn(async (r: ChatExportCheckpointRequest) => ready(r.requestId, r.checkpoints[0])),
    inspectChatExport: vi.fn(), listChatExportOperations: vi.fn(), cancelChatExport: vi.fn(),
    saveChatExport: vi.fn(async (r: ChatExportSaveRequest) => {
      const prior = ready(r.previewOperationId); if (prior.phase !== "ready") throw Error(); const { seal: _seal, ...rest } = prior;
      return { ...rest, operationId: r.requestId, operationKind: "save", phase: "choosingDestination", controlRevision: 1,
        progress: { ...prior.progress, revision: 1, afterSequence: 0, checkpoints: { afterIndex: 0, normalizedBytes: 0, digest: "d".repeat(64) } } } as ChatExportOperation;
    }),
  };
}
async function choose() {
  fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "saved" } });
  fireEvent.click(screen.getByRole("button", { name: "Search checkpoint titles" }));
  fireEvent.click(await screen.findByRole("button", { name: "Read exact checkpoint" }));
  await screen.findByText("Exact searched original context");
}
const preview = () => fireEvent.click(screen.getByRole("button", { name: "Preview export with selected checkpoint" }));
describe("searched exact checkpoint joins the existing export owner", () => {
  it("requires exact read, sends original source expectations, and saves only the approved preview", async () => {
    const api = apiFixture(); render(<CheckpointSearch api={api} snapshot={snapshot} />);
    expect(screen.getByRole("button", { name: "Preview export with selected checkpoint" })).toBeDisabled();
    await choose(); expect(api.previewCheckpointExport).not.toHaveBeenCalled(); preview();
    const save = await screen.findByRole("button", { name: "Choose destination and export this preview" });
    expect(api.readSearchedCheckpointEvidence).toHaveBeenCalledExactlyOnceWith({ reference: hit().reference });
    expect(api.previewCheckpointExport).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ checkpoints: [selected()], expectedLifecycleGeneration: 7 }));
    expect(api.saveChatExport).not.toHaveBeenCalled(); fireEvent.click(save);
    await waitFor(() => expect(api.saveChatExport).toHaveBeenCalledOnce());
    expect(api.saveChatExport.mock.calls[0][0].previewOperationId).toBe(api.previewCheckpointExport.mock.calls[0][0].requestId);
  });
  it.each(["omitted", "changed"])("refuses a preview with %s exact source expectations", async kind => {
    const api = apiFixture(); api.previewCheckpointExport.mockImplementation(async r => {
      const altered = selected(); if (kind === "omitted") delete altered.expectedSources; else altered.expectedSources!.header.revision = "4";
      return ready(r.requestId, altered);
    });
    render(<CheckpointSearch api={api} snapshot={snapshot} />); await choose(); preview();
    await screen.findByRole("alert"); expect(screen.queryByRole("button", { name: "Choose destination and export this preview" })).toBeNull(); expect(api.saveChatExport).not.toHaveBeenCalled();
  });
  it("retains the original pending preview across search navigation and remount without replay", async () => {
    const api = apiFixture(), pending = deferred<ChatExportOperation>(); api.previewCheckpointExport.mockReturnValue(pending.promise);
    const view = render(<CheckpointSearch api={api} snapshot={snapshot} />); await choose(); preview();
    await waitFor(() => expect(api.previewCheckpointExport).toHaveBeenCalledOnce()); const id = api.previewCheckpointExport.mock.calls[0][0].requestId;
    fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "other" } });
    await act(async () => pending.resolve(ready(id)));
    expect(screen.queryByRole("button", { name: "Choose destination and export this preview" })).toBeNull();
    view.unmount(); render(<CheckpointSearch api={api} snapshot={snapshot} />);
    api.inspectChatExport.mockResolvedValue(ready(id)); fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    await screen.findByRole("button", { name: "Choose destination and export this preview" });
    expect(api.inspectChatExport).toHaveBeenCalledExactlyOnceWith({ projectId: project, operationId: id }); expect(api.previewCheckpointExport).toHaveBeenCalledOnce(); expect(api.saveChatExport).not.toHaveBeenCalled();
  });
  it("invalidates displayed approval on search source change while keeping manual original recovery", async () => {
    const api = apiFixture(); render(<CheckpointSearch api={api} snapshot={snapshot} />); await choose(); preview(); await screen.findByRole("button", { name: "Choose destination and export this preview" });
    fireEvent.change(screen.getByRole("textbox", { name: "Checkpoint conversation title" }), { target: { value: "changed" } });
    expect(screen.queryByRole("button", { name: "Choose destination and export this preview" })).toBeNull();
    expect(screen.getByRole("button", { name: "Preview export with selected checkpoint" })).toBeDisabled(); expect(screen.getByRole("button", { name: "Inspect original export status" })).toBeEnabled(); expect(api.saveChatExport).not.toHaveBeenCalled();
  });
  it.each(["zero", "overflow", "epoch", "handoff"])("refuses malformed expected %s source in received operations", kind => {
    const selector = selected();
    if (kind === "zero") selector.expectedSources!.header.revision = "0";
    if (kind === "overflow") selector.expectedSources!.header.canonicalBodyBytes = "18446744073709551616";
    if (kind === "epoch") selector.expectedSources!.header.epoch = "00000000-0000-0000-0000-000000000000";
    if (kind === "handoff") selector.expectedSources!.handoff = { ...source, lifecycleRevision: "8" };
    const value = ready(fixture.ready.operationId, selector);
    expect(() => validateChatExportOperation(value, { projectId: project, operationId: value.operationId })).toThrow();
  });
});

describe("original selected preview recovery binding", () => {
  it.each(["omitted", "changed"])("refuses %s source on the first recovered receipt after lost reply and remount", async kind => {
    const api = apiFixture(); api.previewCheckpointExport.mockRejectedValue(new Error("lost original reply"));
    const first = render(<CheckpointSearch api={api} snapshot={snapshot} />); await choose(); preview(); await screen.findByRole("alert");
    const id = api.previewCheckpointExport.mock.calls[0][0].requestId; first.unmount();
    render(<CheckpointSearch api={api} snapshot={snapshot} />);
    const wrong = selected(); if (kind === "omitted") delete wrong.expectedSources; else wrong.expectedSources!.header.canonicalBodySha256 = "f".repeat(64);
    api.inspectChatExport.mockResolvedValueOnce(ready(id, wrong));
    fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("does not match the selected checkpoint");
    expect(screen.queryByRole("button", { name: "Choose destination and export this preview" })).toBeNull();
    expect(api.previewCheckpointExport).toHaveBeenCalledOnce(); expect(api.saveChatExport).not.toHaveBeenCalled();
    api.inspectChatExport.mockResolvedValueOnce(ready(id)); fireEvent.click(screen.getByRole("button", { name: "Inspect original export status" }));
    await screen.findByRole("button", { name: "Choose destination and export this preview" }); expect(api.previewCheckpointExport).toHaveBeenCalledOnce();
  });
});
