import { useState } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { ChatEvidenceReadResult, ChatEvidenceSearchResult } from "@codeswitchos/shared";
import fixture from "../../../docs/fixtures/chat-evidence-wire-v1.json";
import type { DirectChatApi } from "./direct-chat-api";
import type { RecallSelection } from "./recall";
import { ConversationRecall } from "./ConversationRecall";
const exact = () => structuredClone(fixture.readResult) as ChatEvidenceReadResult;
const matches = () => structuredClone(fixture.searchResult) as ChatEvidenceSearchResult;
function api() { return { searchRecallEvidence: vi.fn().mockResolvedValue(matches()), readRecallEvidence: vi.fn().mockResolvedValue(exact()) } as unknown as DirectChatApi; }
function Harness({ valueApi, changed, disabled = false }: { valueApi: DirectChatApi; changed: (value: RecallSelection | null) => void; disabled?: boolean }) {
  const [value, setValue] = useState<RecallSelection | null>(null);
  return <ConversationRecall api={valueApi} projectId={exact().projectId} value={value} disabled={disabled} onChange={next => { changed(next); setValue(next); }} />;
}
async function select() {
  fireEvent.click(screen.getByText("Recall for this message"));
  fireEvent.change(screen.getByRole("textbox", { name: "Search saved chats" }), { target: { value: "cargo" } });
  fireEvent.click(screen.getByRole("button", { name: "Search saved evidence" }));
  fireEvent.click(await screen.findByRole("button", { name: "Open saved observation" }));
  fireEvent.click(await screen.findByRole("button", { name: "Use this conversation evidence" }));
}
it("selects only an exact preview, deduplicates and exposes pin, exclusion and budget", async () => {
  const valueApi = api(), changed = vi.fn(); render(<Harness valueApi={valueApi} changed={changed} />);
  expect(valueApi.searchRecallEvidence).not.toHaveBeenCalled(); expect(changed).not.toHaveBeenCalled();
  await select();
  expect(changed).toHaveBeenLastCalledWith({ maxBytes: 16384, items: [{ source: { kind: "nativeObservation", pin: { kind: "ordinaryChat", conversationId: exact().event.identity.conversationId, commandId: exact().event.commandId, eventId: exact().event.eventId } }, pinned: false, excluded: false }] });
  fireEvent.click(screen.getByRole("button", { name: "Use this conversation evidence" })); expect(changed).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByLabelText("Pin source 1")); fireEvent.click(screen.getByLabelText("Exclude source 1"));
  fireEvent.change(screen.getByLabelText("Recall size"), { target: { value: "8192" } });
  expect(changed.mock.lastCall![0]).toMatchObject({ maxBytes: 8192, items: [{ pinned: true, excluded: true }] });
  fireEvent.click(screen.getByRole("button", { name: "Clear recall selection" })); expect(changed).toHaveBeenLastCalledWith(null);
});
it("disabled controls cannot alter the original pending request", async () => {
  const valueApi = api(), changed = vi.fn(); const view = render(<Harness valueApi={valueApi} changed={changed} />); await select();
  view.rerender(<Harness valueApi={valueApi} changed={changed} disabled />);
  expect(screen.getByLabelText("Recall size")).toBeDisabled(); expect(screen.getByLabelText("Pin source 1")).toBeDisabled();
  fireEvent.click(screen.getByRole("button", { name: "Use this conversation evidence" })); expect(changed).toHaveBeenCalledTimes(1);
});
it("late evidence from an old project cannot become the current selection", async () => {
  const valueApi = api(), changed = vi.fn(); let resolve!: (value: ChatEvidenceSearchResult) => void;
  vi.mocked(valueApi.searchRecallEvidence!).mockImplementation(() => new Promise(done => { resolve = done; }));
  const view = render(<ConversationRecall api={valueApi} projectId={exact().projectId} value={null} disabled={false} onChange={changed} />);
  fireEvent.click(screen.getByText("Recall for this message")); fireEvent.change(screen.getByRole("textbox", { name: "Search saved chats" }), { target: { value: "cargo" } }); fireEvent.click(screen.getByRole("button", { name: "Search saved evidence" }));
  view.rerender(<ConversationRecall api={valueApi} projectId="00000000-0000-0000-0000-000000000099" value={null} disabled={false} onChange={changed} />);
  await act(async () => resolve(matches())); expect(screen.queryByRole("button", { name: "Open saved observation" })).not.toBeInTheDocument(); expect(changed).not.toHaveBeenCalled();
});
