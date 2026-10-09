import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { FileEvidenceReadResult, FileEvidenceSearchResult } from "@codeswitchos/shared";
import { FileEvidence } from "./FileEvidence";
import { exact, id, results, snapshot } from "./file-evidence-test-fixtures";
function apiFixture() { return { transport: "native", searchFileEvidence: vi.fn().mockResolvedValue(results()), readFileEvidence: vi.fn().mockResolvedValue(exact()) }; }
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
function type(value = "result.txt") { fireEvent.change(screen.getByRole("textbox", { name: "Search saved file operations" }), { target: { value } }); }
function submit() { fireEvent.click(screen.getByRole("button", { name: "Search file evidence" })); }
async function find() { type(); submit(); await screen.findByRole("button", { name: "Open saved file record" }); }
describe("saved file evidence", () => {
  it("reads only on explicit action and keeps original evidence inert", async () => {
    const api = apiFixture(); render(<FileEvidence api={api} snapshot={snapshot()} />);
    expect(api.searchFileEvidence).not.toHaveBeenCalled(); type(); expect(api.searchFileEvidence).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "completed" } }); submit();
    fireEvent.click(await screen.findByRole("button", { name: "Open saved file record" }));
    expect(api.searchFileEvidence).toHaveBeenCalledWith({ projectId: id(1), query: "result.txt", requestId: null, phase: "completed", limit: 20 });
    const region = await screen.findByRole("region", { name: "Exact saved file evidence" });
    expect(api.readFileEvidence).toHaveBeenCalledWith({ reference: exact().observation.reference });
    expect(within(region).getByText(/does not establish current ownership/)).toBeInTheDocument();
    expect(within(region).queryByRole("button")).not.toBeInTheDocument();
  });
  it("disables browser preview without issuing native reads", () => {
    const api = { ...apiFixture(), transport: "browser-preview" }; render(<FileEvidence api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("textbox")).toBeDisabled(); expect(screen.getByRole("button", { name: "Search file evidence" })).toBeDisabled(); expect(api.searchFileEvidence).not.toHaveBeenCalled();
  });
  it("ignores an old search after query change", async () => {
    const api = apiFixture(), old = deferred<FileEvidenceSearchResult>(); api.searchFileEvidence.mockReturnValueOnce(old.promise);
    render(<FileEvidence api={api} snapshot={snapshot()} />); type(); submit(); type("other");
    const stale = results(); stale.matches[0].path = "stale private path"; await act(async () => old.resolve(stale));
    expect(screen.queryByText("stale private path")).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: "Open saved file record" })).not.toBeInTheDocument();
  });
  it.each(["project", "revision", "api"])("discards pending exact content after %s changes", async mode => {
    const api = apiFixture(), old = deferred<FileEvidenceReadResult>(); api.readFileEvidence.mockReturnValueOnce(old.promise);
    const view = render(<FileEvidence api={api} snapshot={snapshot()} />); await find(); fireEvent.click(screen.getByRole("button", { name: "Open saved file record" }));
    view.rerender(<FileEvidence api={mode === "api" ? apiFixture() : api} snapshot={mode === "project" ? snapshot({ ...snapshot().project!, id: id(99) }) : mode === "revision" ? snapshot(undefined, 9) : snapshot()} />);
    const stale = exact(); stale.observation.detail = "stale private detail"; await act(async () => old.resolve(stale));
    expect(screen.queryByText("stale private detail")).not.toBeInTheDocument(); expect(screen.queryByRole("region", { name: "Exact saved file evidence" })).not.toBeInTheDocument();
  });
  it("rejects foreign search content and clears denied exact content", async () => {
    const api = apiFixture(); render(<FileEvidence api={api} snapshot={snapshot()} />); await find(); fireEvent.click(screen.getByRole("button", { name: "Open saved file record" })); await screen.findByRole("region", { name: "Exact saved file evidence" });
    api.readFileEvidence.mockRejectedValue(new Error("private error content")); fireEvent.click(screen.getByRole("button", { name: "Open saved file record" })); await screen.findByRole("alert");
    expect(screen.queryByText("private error content")).not.toBeInTheDocument(); expect(screen.queryByRole("region", { name: "Exact saved file evidence" })).not.toBeInTheDocument();
    const foreign = results(); foreign.matches[0].reference.projectId = id(99); foreign.matches[0].path = "private foreign path"; api.searchFileEvidence.mockResolvedValue(foreign); submit(); await waitFor(() => expect(api.searchFileEvidence).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("private foreign path")).not.toBeInTheDocument();
  });
  it("coalesces duplicate pending search and read submissions", async () => {
    const api = apiFixture(), search = deferred<FileEvidenceSearchResult>(), read = deferred<FileEvidenceReadResult>(); api.searchFileEvidence.mockReturnValue(search.promise); api.readFileEvidence.mockReturnValue(read.promise);
    render(<FileEvidence api={api} snapshot={snapshot()} />); type(); const form = screen.getByRole("button", { name: "Search file evidence" }).closest("form")!;
    act(() => { fireEvent.submit(form); fireEvent.submit(form); }); expect(api.searchFileEvidence).toHaveBeenCalledTimes(1); await act(async () => search.resolve(results()));
    const button = screen.getByRole("button", { name: "Open saved file record" }); act(() => { fireEvent.click(button); fireEvent.click(button); }); expect(api.readFileEvidence).toHaveBeenCalledTimes(1); await act(async () => read.resolve(exact()));
  });
});

it("selects only a verified exact file record and discards it on revision change", async () => {
  const api = apiFixture(), onSelect = vi.fn();
  const view = render(<FileEvidence api={api} snapshot={snapshot()} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this file evidence" })).not.toBeInTheDocument();
  await find();
  expect(screen.queryByRole("button", { name: "Use this file evidence" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Open saved file record" }));
  fireEvent.click(await screen.findByRole("button", { name: "Use this file evidence" }));
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(exact());
  const next = snapshot(); next.revision++;
  view.rerender(<FileEvidence api={api} snapshot={next} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this file evidence" })).not.toBeInTheDocument();
  expect(onSelect).toHaveBeenCalledTimes(1);
});
