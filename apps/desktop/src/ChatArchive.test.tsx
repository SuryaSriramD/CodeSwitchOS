import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ChatArchiveApi, ChatArchivePage, ChatEvidenceReadResult, ChatEvidenceSearchResult } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-evidence-wire-v1.json";
import { ChatArchive } from "./ChatArchive";
import { snapshot as historySnapshot } from "./project-history-test-fixtures";

const exact = () => structuredClone(fixture.readResult) as ChatEvidenceReadResult;
const matches = () => structuredClone(fixture.searchResult) as ChatEvidenceSearchResult;
const event = exact().event;
function snapshot() {
  const value = historySnapshot();
  return { ...value, project: { ...value.project!, id: event.identity.projectId } };
}
function apiFixture() {
  return {
    transport: "native", searchChatEvidence: vi.fn().mockResolvedValue(matches()), readChatEvidenceEvent: vi.fn().mockResolvedValue(exact()),
    readDirectChatArchiveRaw: vi.fn().mockResolvedValue({ observed: "retained JSON" }), readDirectChatArchivePage: vi.fn(),
    getDirectChatArchiveBackfill: vi.fn().mockResolvedValue(null), advanceDirectChatArchiveBackfill: vi.fn(),
  } satisfies ChatArchiveApi & { transport: string };
}
async function find() { fireEvent.change(screen.getByRole("textbox", { name: "Search saved chats" }), { target: { value: "cargo" } }); fireEvent.click(screen.getByRole("button", { name: "Search saved evidence" })); await screen.findByRole("button", { name: "Open saved observation" }); }
async function open() { fireEvent.click(screen.getByRole("button", { name: "Open saved observation" })); return screen.findByRole("region", { name: "Exact saved chat evidence" }); }
function page(revision: number, more: boolean): ChatArchivePage {
  const item = exact().event; item.conversationSequence = revision;
  return { batches: [{ receipt: { projectId: item.identity.projectId, conversationId: item.identity.conversationId, commandId: item.commandId, revision, firstConversationSequence: revision, lastConversationSequence: revision, requestDigest: "a".repeat(64), duplicate: false }, events: [item] }], nextRevision: revision, throughRevision: 2, hasMore: more, executionAvailable: false };
}

describe("saved conversation evidence controls", () => {
  it("searches only on request and reads exact IDs without inferring command success", async () => {
    const api = apiFixture(); render(<ChatArchive api={api} snapshot={snapshot()} />);
    expect(api.searchChatEvidence).not.toHaveBeenCalled(); expect(api.getDirectChatArchiveBackfill).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole("combobox", { name: "Saved chat provider" }), { target: { value: "codex" } });
    await find(); expect(api.searchChatEvidence).toHaveBeenCalledWith({ projectId: event.identity.projectId, query: "cargo", provider: "codex", kind: null, conversationId: null, limit: 20 });
    const region = await open(); expect(within(region).getByText(/Exit code: unavailable/)).toBeInTheDocument();
    expect(api.readChatEvidenceEvent).toHaveBeenCalledWith({ projectId: event.identity.projectId, conversationId: event.identity.conversationId, commandId: event.commandId, eventId: event.eventId });
    fireEvent.click(within(region).getByRole("button", { name: "Read retained provider JSON" })); await screen.findByText(/"observed": "retained JSON"/);
    expect(api.readDirectChatArchiveRaw).toHaveBeenCalledWith(api.readChatEvidenceEvent.mock.calls[0][0]);
  });
  it("drops a delayed old-project result after selection changes", async () => {
    const api = apiFixture(); let reply!: (value: ChatEvidenceSearchResult) => void;
    api.searchChatEvidence.mockImplementation(() => new Promise(resolve => { reply = resolve; }));
    const view = render(<ChatArchive api={api} snapshot={snapshot()} />);
    fireEvent.change(screen.getByRole("textbox", { name: "Search saved chats" }), { target: { value: "cargo" } }); fireEvent.click(screen.getByRole("button", { name: "Search saved evidence" }));
    const next = snapshot(); next.project = { ...next.project!, id: "00000000-0000-0000-0000-000000000099" }; view.rerender(<ChatArchive api={api} snapshot={next} />);
    await act(async () => reply(matches())); expect(screen.queryByRole("button", { name: "Open saved observation" })).not.toBeInTheDocument();
  });
  it("clears already displayed content when a subsequent read is denied", async () => {
    const api = apiFixture(); api.readDirectChatArchiveRaw.mockRejectedValue(new Error("Project access was revoked.")); render(<ChatArchive api={api} snapshot={snapshot()} />);
    await find(); const region = await open(); fireEvent.click(within(region).getByRole("button", { name: "Read retained provider JSON" })); await screen.findByRole("alert");
    expect(screen.queryByRole("region", { name: "Exact saved chat evidence" })).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: "Open saved observation" })).not.toBeInTheDocument();
  });
  it("binds next-page reads to the original conversation and frozen watermark", async () => {
    const api = apiFixture(); api.readDirectChatArchivePage.mockResolvedValueOnce(page(1, true)).mockResolvedValueOnce(page(2, false)); render(<ChatArchive api={api} snapshot={snapshot()} />);
    await find(); await open(); fireEvent.click(screen.getByRole("button", { name: "Read this conversation from the beginning" })); await screen.findByRole("button", { name: "Next saved page" });
    fireEvent.click(screen.getByRole("button", { name: "Next saved page" })); await waitFor(() => expect(screen.queryByRole("button", { name: "Next saved page" })).not.toBeInTheDocument());
    expect(api.readDirectChatArchivePage.mock.calls.map(call => call[0])).toEqual([{ projectId: event.identity.projectId, conversationId: event.identity.conversationId, afterRevision: null, throughRevision: null, limit: 4 }, { projectId: event.identity.projectId, conversationId: event.identity.conversationId, afterRevision: 1, throughRevision: 2, limit: 4 }]);
  });
  it("requires an explicit bounded recovery step and never starts one from mounting", async () => {
    const api = apiFixture(); const progress = { format: 1, revision: 1, throughJournalRevision: 3, afterJournalRevision: 0, source: null, recoveredObservations: 0, repeatedSnapshots: 0, emptyConversationSnapshots: 0, unrepresentedJournalRevisions: 0, deletedProjectSnapshotEntries: 0, complete: false, executionAvailable: false };
    api.getDirectChatArchiveBackfill.mockResolvedValue(progress); api.advanceDirectChatArchiveBackfill.mockResolvedValue({ ...progress, revision: 2, afterJournalRevision: 3, recoveredObservations: 4, complete: true });
    render(<ChatArchive api={api} snapshot={snapshot()} />); expect(api.advanceDirectChatArchiveBackfill).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Recover earlier chat history")); fireEvent.click(screen.getByRole("button", { name: "Read history recovery status" })); await screen.findByText(/Recovery in progress/);
    fireEvent.click(screen.getByRole("button", { name: "Recover next history batch" })); await screen.findByText(/Recovery complete/); expect(api.advanceDirectChatArchiveBackfill).toHaveBeenCalledWith({ limit: 32 });
  });
});

it("selects only a verified exact conversation record and discards it on revision change", async () => {
  const api = apiFixture(), onSelect = vi.fn();
  const view = render(<ChatArchive api={api} snapshot={snapshot()} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this conversation evidence" })).not.toBeInTheDocument();
  await find();
  expect(screen.queryByRole("button", { name: "Use this conversation evidence" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Open saved observation" }));
  fireEvent.click(await screen.findByRole("button", { name: "Use this conversation evidence" }));
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(exact());
  const next = snapshot(); next.revision++;
  view.rerender(<ChatArchive api={api} snapshot={next} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this conversation evidence" })).not.toBeInTheDocument();
  expect(onSelect).toHaveBeenCalledTimes(1);
});
