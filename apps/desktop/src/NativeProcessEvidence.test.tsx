import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { NativeProcessEvidenceApi, NativeProcessEvidenceReadResult, NativeProcessEvidenceSearchResult } from "@codeswitchos/shared";
import { NativeProcessEvidence } from "./NativeProcessEvidence";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { exact, id, results, snapshot } from "./native-process-evidence-test-fixtures";
import { apiFixture as historyApi, deferred } from "./project-history-test-fixtures";

function apiFixture() {
  return { transport: "native", searchNativeProcessEvidence: vi.fn().mockResolvedValue(results()), readNativeProcessEvidenceBatch: vi.fn().mockResolvedValue(exact()) } satisfies NativeProcessEvidenceApi & { transport: string };
}
function type(value = "shell") { fireEvent.change(screen.getByRole("textbox", { name: "Search saved processes" }), { target: { value } }); }
function submit() { fireEvent.click(screen.getByRole("button", { name: "Search process evidence" })); }
async function find() { type(); submit(); return screen.findByRole("button", { name: "Open saved process record" }); }
async function open() { fireEvent.click(screen.getByRole("button", { name: "Open saved process record" })); return screen.findByRole("region", { name: "Exact saved process evidence" }); }

describe("native process evidence Context controls", () => {
  it("performs only explicit project-scoped reads with exact original identity and truthful omissions", async () => {
    const api = apiFixture(); render(<NativeProcessEvidence api={api} snapshot={snapshot()} />);
    expect(api.searchNativeProcessEvidence).not.toHaveBeenCalled(); expect(api.readNativeProcessEvidenceBatch).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole("combobox", { name: "Saved process record type" }), { target: { value: "observation" } });
    type(); expect(api.searchNativeProcessEvidence).not.toHaveBeenCalled();
    fireEvent.submit(screen.getByRole("button", { name: "Search process evidence" }).closest("form")!);
    await screen.findByRole("button", { name: "Open saved process record" });
    expect(api.searchNativeProcessEvidence).toHaveBeenCalledWith({ projectId: id(1), query: "shell", processRunId: null, role: "observation", limit: 20 });
    const region = await open(); expect(api.readNativeProcessEvidenceBatch).toHaveBeenCalledWith({ reference: exact().reference });
    expect(within(region).getByText("Recorded leader exit: exit code 0.")).toBeInTheDocument();
    expect(within(region).getByText("Observed duration: 400 ms.")).toBeInTheDocument();
    expect(within(region).getByText("Observation source: Native process wait")).toBeInTheDocument();
    expect(screen.getByText(/A shell exit alone does not establish/)).toBeInTheDocument();
    expect(within(region).getByText(/Output omitted. Descendant settlement unverified/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /run|replay|resume|stop|send|check passed/i })).not.toBeInTheDocument();
  });
  it("shows launch intent without claiming spawn, and bounds ranked search results with a refine notice", async () => {
    const api = apiFixture(), search = results("intent"); search.hasMore = true; search.matches[0].previewTruncated = true; search.matches[0].retainedRedacted = true;
    for (let index = 1; index < 20; index++) search.matches.push({ ...structuredClone(search.matches[0]), preview: `Other shell launch ${index}`, reference: { ...search.matches[0].reference, processRunId: id(100 + index), commandId: id(200 + index), projectSequence: index + 1 } });
    api.searchNativeProcessEvidence.mockResolvedValue(search); api.readNativeProcessEvidenceBatch.mockResolvedValue(exact("intent"));
    render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); type(); submit();
    const records = await screen.findAllByRole("button", { name: "Open saved process record" }); expect(records).toHaveLength(20);
    expect(screen.getByText(/More matches exist; refine the search/)).toBeInTheDocument(); expect(screen.getAllByText(/Preview shortened/)).toHaveLength(20);
    fireEvent.click(records[0]); const region = await screen.findByRole("region", { name: "Exact saved process evidence" }); expect(within(region).getByText(/Interactive terminal launch intent. This record does not prove a process started/)).toBeInTheDocument();
    expect(within(region).getByText("/bin/zsh")).toBeInTheDocument(); expect(within(region).queryByText(/exit code/)).not.toBeInTheDocument();
  });
  it("integrates separately into Context without automatic reads or provider chat identities", async () => {
    const api = { ...historyApi(), ...apiFixture() }; render(<ImportedHistoryContext api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("region", { name: "Saved process evidence" })).toBeInTheDocument();
    expect(api.getProjectHistory).not.toHaveBeenCalled(); expect(api.searchNativeProcessEvidence).not.toHaveBeenCalled();
    await find(); await open(); expect(api.getProjectHistory).not.toHaveBeenCalled();
  });
  it("does not read in browser preview or without a project/capability", () => {
    const api = apiFixture(); api.transport = "browser-preview";
    const view = render(<NativeProcessEvidence api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("textbox", { name: "Search saved processes" })).toBeDisabled(); expect(screen.getByRole("button", { name: "Search process evidence" })).toBeDisabled();
    view.rerender(<NativeProcessEvidence api={api} snapshot={{ ...snapshot(), project: null }} />); expect(screen.queryByRole("region")).not.toBeInTheDocument();
    view.rerender(<NativeProcessEvidence api={{ transport: "native" }} snapshot={snapshot()} />); expect(screen.queryByRole("region")).not.toBeInTheDocument();
    expect(api.searchNativeProcessEvidence).not.toHaveBeenCalled();
  });
  it("retires an old query response through query A→B→A and permits an explicit new search", async () => {
    const api = apiFixture(), old = deferred<NativeProcessEvidenceSearchResult>();
    api.searchNativeProcessEvidence.mockReturnValueOnce(old.promise);
    render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); type(); submit(); type("other"); type(); submit();
    await screen.findByRole("button", { name: "Open saved process record" });
    await act(async () => { old.resolve({ ...results(), matches: [{ ...results().matches[0], preview: "stale private text" }] }); });
    expect(screen.queryByText("stale private text")).not.toBeInTheDocument(); expect(screen.getByText("Retained leader exit")).toBeInTheDocument(); expect(api.searchNativeProcessEvidence).toHaveBeenCalledTimes(2);
  });
  it.each(["project", "revision", "api", "transport", "hidden"])("rejects old search through %s A→B→A", async mode => {
    const api = apiFixture(), old = deferred<NativeProcessEvidenceSearchResult>(); api.searchNativeProcessEvidence.mockReturnValueOnce(old.promise);
    const view = render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); type(); submit();
    if (mode === "hidden") view.rerender(<></>);
    else view.rerender(<NativeProcessEvidence api={mode === "api" ? apiFixture() : mode === "transport" ? { ...api, transport: "browser-preview" } : api} snapshot={mode === "project" ? snapshot({ ...snapshot().project!, id: id(90) }) : mode === "revision" ? snapshot(undefined, 8) : snapshot()} />);
    view.rerender(<NativeProcessEvidence api={api} snapshot={snapshot()} />);
    await act(async () => { old.resolve(results()); });
    expect(screen.queryByRole("button", { name: "Open saved process record" })).not.toBeInTheDocument(); expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });
  it.each(["query", "filter", "revision", "project", "api", "hidden"])("rejects a pending exact read after %s changes", async mode => {
    const api = apiFixture(), old = deferred<NativeProcessEvidenceReadResult>(); api.readNativeProcessEvidenceBatch.mockReturnValueOnce(old.promise);
    const view = render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); await find(); fireEvent.click(screen.getByRole("button", { name: "Open saved process record" }));
    if (mode === "query") { type("other"); type(); }
    if (mode === "filter") { fireEvent.change(screen.getByRole("combobox", { name: "Saved process record type" }), { target: { value: "intent" } }); fireEvent.change(screen.getByRole("combobox", { name: "Saved process record type" }), { target: { value: "" } }); }
    if (mode === "revision") view.rerender(<NativeProcessEvidence api={api} snapshot={snapshot(undefined, 8)} />);
    if (mode === "project") view.rerender(<NativeProcessEvidence api={api} snapshot={snapshot({ ...snapshot().project!, id: id(90) })} />);
    if (mode === "api") view.rerender(<NativeProcessEvidence api={apiFixture()} snapshot={snapshot()} />);
    if (mode === "hidden") view.rerender(<></>);
    view.rerender(<NativeProcessEvidence api={api} snapshot={snapshot()} />);
    await act(async () => { old.resolve(exact()); });
    expect(screen.queryByRole("region", { name: "Exact saved process evidence" })).not.toBeInTheDocument();
  });
  it.each(["lifecycle", "identity", "duplicate", "denied", "extra"])("clears prior results on exact-read %s failure without showing raw errors", async mode => {
    const api = apiFixture(); render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); await find(); await open();
    const bad = exact();
    if (mode === "lifecycle") bad.lifecycleGeneration++;
    if (mode === "identity") bad.batch.receipt.requestDigest = "b".repeat(64);
    if (mode === "duplicate") bad.batch.receipt.duplicate = true;
    if (mode === "extra") Object.assign(bad, { leaked: "private malicious content" });
    if (mode === "denied") api.readNativeProcessEvidenceBatch.mockRejectedValue(new Error("private malicious content")); else api.readNativeProcessEvidenceBatch.mockResolvedValue(bad);
    fireEvent.click(screen.getByRole("button", { name: "Open saved process record" })); await screen.findByRole("alert");
    expect(screen.queryByRole("region", { name: "Exact saved process evidence" })).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: "Open saved process record" })).not.toBeInTheDocument();
    expect(screen.queryByText(/private malicious content/)).not.toBeInTheDocument();
  });
  it("clears a verified display before a new malformed search, without retaining its private preview", async () => {
    const api = apiFixture(); render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); await find(); await open();
    const bad = results(); bad.matches[0].reference.projectId = id(9); bad.matches[0].preview = "private foreign preview"; api.searchNativeProcessEvidence.mockResolvedValue(bad);
    submit(); await screen.findByRole("alert"); expect(screen.queryByText("private foreign preview")).not.toBeInTheDocument(); expect(screen.queryByText("Retained leader exit")).not.toBeInTheDocument();
  });
  it("admits at most one read per explicit pending action, including duplicate submits", async () => {
    const api = apiFixture(), search = deferred<NativeProcessEvidenceSearchResult>(), read = deferred<NativeProcessEvidenceReadResult>();
    api.searchNativeProcessEvidence.mockReturnValue(search.promise); api.readNativeProcessEvidenceBatch.mockReturnValue(read.promise);
    render(<NativeProcessEvidence api={api} snapshot={snapshot()} />); type();
    const form = screen.getByRole("button", { name: "Search process evidence" }).closest("form")!;
    act(() => { fireEvent.submit(form); fireEvent.submit(form); }); expect(api.searchNativeProcessEvidence).toHaveBeenCalledTimes(1);
    await act(async () => { search.resolve(results()); });
    const button = screen.getByRole("button", { name: "Open saved process record" }); act(() => { fireEvent.click(button); fireEvent.click(button); }); expect(api.readNativeProcessEvidenceBatch).toHaveBeenCalledTimes(1);
    await act(async () => { read.resolve(exact()); }); expect(screen.getByRole("region", { name: "Exact saved process evidence" })).toBeInTheDocument();
  });
  it("bounds typed input and keeps empty and oversized queries out of native calls", () => {
    const api = apiFixture(); render(<NativeProcessEvidence api={api} snapshot={snapshot()} />);
    const input = screen.getByRole("textbox", { name: "Search saved processes" }); expect(input).toHaveAttribute("maxlength", "1024");
    for (const value of [" ", "x".repeat(1025), "\0secret"]) { type(value); fireEvent.submit(input.closest("form")!); }
    expect(api.searchNativeProcessEvidence).not.toHaveBeenCalled();
  });
});

it("selects only a verified exact process record and discards it on revision change", async () => {
  const api = apiFixture(), onSelect = vi.fn();
  const view = render(<NativeProcessEvidence api={api} snapshot={snapshot()} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this process evidence" })).not.toBeInTheDocument();
  await find();
  expect(screen.queryByRole("button", { name: "Use this process evidence" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Open saved process record" }));
  fireEvent.click(await screen.findByRole("button", { name: "Use this process evidence" }));
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(exact());
  const next = snapshot(); next.revision++;
  view.rerender(<NativeProcessEvidence api={api} snapshot={next} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this process evidence" })).not.toBeInTheDocument();
  expect(onSelect).toHaveBeenCalledTimes(1);
});
