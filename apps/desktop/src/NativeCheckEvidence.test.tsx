import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { NativeCheckEvidenceApi, NativeCheckEvidenceReadResult, NativeCheckEvidenceSearchResult } from "@codeswitchos/shared";
import { NativeCheckEvidence } from "./NativeCheckEvidence";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { exact, id, results, snapshot } from "./native-check-evidence-test-fixtures";
import { apiFixture as historyApi, deferred } from "./project-history-test-fixtures";

function apiFixture() {
  return { transport: "native", searchNativeCheckEvidence: vi.fn().mockResolvedValue(results()), readNativeCheckEvidence: vi.fn().mockResolvedValue(exact()) } satisfies NativeCheckEvidenceApi & { transport: string };
}
function type(value = "merged") { fireEvent.change(screen.getByRole("textbox", { name: "Search saved checks" }), { target: { value } }); }
function submit() { fireEvent.click(screen.getByRole("button", { name: "Search check evidence" })); }
async function find() { type(); submit(); return screen.findByRole("button", { name: "Open saved check record" }); }
async function open() { fireEvent.click(screen.getByRole("button", { name: "Open saved check record" })); return screen.findByRole("region", { name: "Exact saved check evidence" }); }

describe("native check evidence Context controls", () => {
  it("performs only explicit project-scoped reads with exact original identity and truthful omissions", async () => {
    const api = apiFixture(); render(<NativeCheckEvidence api={api} snapshot={snapshot()} />);
    expect(api.searchNativeCheckEvidence).not.toHaveBeenCalled(); expect(api.readNativeCheckEvidence).not.toHaveBeenCalled();
    fireEvent.change(screen.getByRole("combobox", { name: "Saved check outcome" }), { target: { value: "exitZero" } });
    type(); expect(api.searchNativeCheckEvidence).not.toHaveBeenCalled();
    fireEvent.submit(screen.getByRole("button", { name: "Search check evidence" }).closest("form")!);
    await screen.findByRole("button", { name: "Open saved check record" });
    expect(api.searchNativeCheckEvidence).toHaveBeenCalledWith({ projectId: id(1), query: "merged", batchId: null, outcome: "exitZero", limit: 20 });
    const region = await open(); expect(api.readNativeCheckEvidence).toHaveBeenCalledWith({ reference: exact().reference });
    expect(within(region).getByText(/Native observation: Exit code zero/)).toBeInTheDocument();
    expect(within(region).getByText(/synthetic test runtime/)).toBeInTheDocument();
    expect(within(region).getByText(/Output references retained, not output bodies/)).toBeInTheDocument();
    expect(screen.getByText(/Provider-reported results are kept separate/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /run|replay|resume|stop|send|check passed/i })).not.toBeInTheDocument();
  });
  it("bounds ranked results and shows a refine notice without implying installed qualification", async () => {
    const api = apiFixture(), search = results(); search.hasMore = true; search.matches[0].previewTruncated = true;
    for (let i = 1; i < 20; i++) search.matches.push({ ...structuredClone(search.matches[0]), preview: `Other check ${i}`, reference: { ...search.matches[0].reference, batchId: id(100 + i), commandId: `integration-check:${id(100 + i)}:003`, eventId: id(200 + i), eventSequence: 20 + i } });
    api.searchNativeCheckEvidence.mockResolvedValue(search);
    render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); type(); submit();
    const records = await screen.findAllByRole("button", { name: "Open saved check record" }); expect(records).toHaveLength(20);
    expect(screen.getByText(/More matches exist; refine the search/)).toBeInTheDocument(); expect(screen.getAllByText(/Preview shortened/)).toHaveLength(20);
    fireEvent.click(records[0]); const region = await screen.findByRole("region", { name: "Exact saved check evidence" });
    expect(within(region).getByText(/does not qualify an installed application/)).toBeInTheDocument();
  });
  it("integrates separately into Context without automatic reads or provider chat identities", async () => {
    const api = { ...historyApi(), ...apiFixture() }; render(<ImportedHistoryContext api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("region", { name: "Saved check evidence" })).toBeInTheDocument();
    expect(api.getProjectHistory).not.toHaveBeenCalled(); expect(api.searchNativeCheckEvidence).not.toHaveBeenCalled();
    await find(); await open(); expect(api.getProjectHistory).not.toHaveBeenCalled();
  });
  it("does not read in browser preview or without a project/capability", () => {
    const api = apiFixture(); api.transport = "browser-preview";
    const view = render(<NativeCheckEvidence api={api} snapshot={snapshot()} />);
    expect(screen.getByRole("textbox", { name: "Search saved checks" })).toBeDisabled(); expect(screen.getByRole("button", { name: "Search check evidence" })).toBeDisabled();
    view.rerender(<NativeCheckEvidence api={api} snapshot={{ ...snapshot(), project: null }} />); expect(screen.queryByRole("region")).not.toBeInTheDocument();
    view.rerender(<NativeCheckEvidence api={{ transport: "native" }} snapshot={snapshot()} />); expect(screen.queryByRole("region")).not.toBeInTheDocument();
    expect(api.searchNativeCheckEvidence).not.toHaveBeenCalled();
  });
  it("retires an old query response through query A→B→A and permits an explicit new search", async () => {
    const api = apiFixture(), old = deferred<NativeCheckEvidenceSearchResult>();
    api.searchNativeCheckEvidence.mockReturnValueOnce(old.promise);
    render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); type(); submit(); type("other"); type(); submit();
    await screen.findByRole("button", { name: "Open saved check record" });
    await act(async () => { old.resolve({ ...results(), matches: [{ ...results().matches[0], preview: "stale private text" }] }); });
    expect(screen.queryByText("stale private text")).not.toBeInTheDocument(); expect(screen.getByText("Retained merged input check")).toBeInTheDocument(); expect(api.searchNativeCheckEvidence).toHaveBeenCalledTimes(2);
  });
  it.each(["project", "revision", "api", "transport", "hidden"])("rejects old search through %s A→B→A", async mode => {
    const api = apiFixture(), old = deferred<NativeCheckEvidenceSearchResult>(); api.searchNativeCheckEvidence.mockReturnValueOnce(old.promise);
    const view = render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); type(); submit();
    if (mode === "hidden") view.rerender(<></>);
    else view.rerender(<NativeCheckEvidence api={mode === "api" ? apiFixture() : mode === "transport" ? { ...api, transport: "browser-preview" } : api} snapshot={mode === "project" ? snapshot({ ...snapshot().project!, id: id(90) }) : mode === "revision" ? snapshot(undefined, 8) : snapshot()} />);
    view.rerender(<NativeCheckEvidence api={api} snapshot={snapshot()} />);
    await act(async () => { old.resolve(results()); });
    expect(screen.queryByRole("button", { name: "Open saved check record" })).not.toBeInTheDocument(); expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });
  it.each(["query", "filter", "revision", "project", "api", "hidden"])("rejects a pending exact read after %s changes", async mode => {
    const api = apiFixture(), old = deferred<NativeCheckEvidenceReadResult>(); api.readNativeCheckEvidence.mockReturnValueOnce(old.promise);
    const view = render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); await find(); fireEvent.click(screen.getByRole("button", { name: "Open saved check record" }));
    if (mode === "query") { type("other"); type(); }
    if (mode === "filter") { fireEvent.change(screen.getByRole("combobox", { name: "Saved check outcome" }), { target: { value: "exitNonzero" } }); fireEvent.change(screen.getByRole("combobox", { name: "Saved check outcome" }), { target: { value: "" } }); }
    if (mode === "revision") view.rerender(<NativeCheckEvidence api={api} snapshot={snapshot(undefined, 8)} />);
    if (mode === "project") view.rerender(<NativeCheckEvidence api={api} snapshot={snapshot({ ...snapshot().project!, id: id(90) })} />);
    if (mode === "api") view.rerender(<NativeCheckEvidence api={apiFixture()} snapshot={snapshot()} />);
    if (mode === "hidden") view.rerender(<></>);
    view.rerender(<NativeCheckEvidence api={api} snapshot={snapshot()} />);
    await act(async () => { old.resolve(exact()); });
    expect(screen.queryByRole("region", { name: "Exact saved check evidence" })).not.toBeInTheDocument();
  });
  it.each(["lifecycle", "identity", "outcome", "denied", "extra"])("clears prior results on exact-read %s failure without showing raw errors", async mode => {
    const api = apiFixture(); render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); await find(); await open();
    const bad = exact();
    if (mode === "lifecycle") bad.lifecycleGeneration++;
    if (mode === "identity") bad.reference.sourceDigest = "b".repeat(64);
    if (mode === "outcome") bad.result.outcome = "unknown";
    if (mode === "extra") Object.assign(bad, { leaked: "private malicious content" });
    if (mode === "denied") api.readNativeCheckEvidence.mockRejectedValue(new Error("private malicious content")); else api.readNativeCheckEvidence.mockResolvedValue(bad);
    fireEvent.click(screen.getByRole("button", { name: "Open saved check record" })); await screen.findByRole("alert");
    expect(screen.queryByRole("region", { name: "Exact saved check evidence" })).not.toBeInTheDocument(); expect(screen.queryByRole("button", { name: "Open saved check record" })).not.toBeInTheDocument();
    expect(screen.queryByText(/private malicious content/)).not.toBeInTheDocument();
  });
  it("clears a verified display before a new malformed search, without retaining its private preview", async () => {
    const api = apiFixture(); render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); await find(); await open();
    const bad = results(); bad.matches[0].reference.projectId = id(9); bad.matches[0].preview = "private foreign preview"; api.searchNativeCheckEvidence.mockResolvedValue(bad);
    submit(); await screen.findByRole("alert"); expect(screen.queryByText("private foreign preview")).not.toBeInTheDocument(); expect(screen.queryByText("Retained merged input check")).not.toBeInTheDocument();
  });
  it("admits at most one read per explicit pending action, including duplicate submits", async () => {
    const api = apiFixture(), search = deferred<NativeCheckEvidenceSearchResult>(), read = deferred<NativeCheckEvidenceReadResult>();
    api.searchNativeCheckEvidence.mockReturnValue(search.promise); api.readNativeCheckEvidence.mockReturnValue(read.promise);
    render(<NativeCheckEvidence api={api} snapshot={snapshot()} />); type();
    const form = screen.getByRole("button", { name: "Search check evidence" }).closest("form")!;
    act(() => { fireEvent.submit(form); fireEvent.submit(form); }); expect(api.searchNativeCheckEvidence).toHaveBeenCalledTimes(1);
    await act(async () => { search.resolve(results()); });
    const button = screen.getByRole("button", { name: "Open saved check record" }); act(() => { fireEvent.click(button); fireEvent.click(button); }); expect(api.readNativeCheckEvidence).toHaveBeenCalledTimes(1);
    await act(async () => { read.resolve(exact()); }); expect(screen.getByRole("region", { name: "Exact saved check evidence" })).toBeInTheDocument();
  });
  it("bounds typed input and keeps empty and oversized queries out of native calls", () => {
    const api = apiFixture(); render(<NativeCheckEvidence api={api} snapshot={snapshot()} />);
    const input = screen.getByRole("textbox", { name: "Search saved checks" }); expect(input).toHaveAttribute("maxlength", "1024");
    for (const value of [" ", "x".repeat(1025), "\0secret"]) { type(value); fireEvent.submit(input.closest("form")!); }
    expect(api.searchNativeCheckEvidence).not.toHaveBeenCalled();
  });
});

it("selects only a verified exact check record and discards it on revision change", async () => {
  const api = apiFixture(), onSelect = vi.fn();
  const view = render(<NativeCheckEvidence api={api} snapshot={snapshot()} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this check evidence" })).not.toBeInTheDocument();
  await find();
  expect(screen.queryByRole("button", { name: "Use this check evidence" })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Open saved check record" }));
  fireEvent.click(await screen.findByRole("button", { name: "Use this check evidence" }));
  expect(onSelect).toHaveBeenCalledExactlyOnceWith(exact());
  const next = snapshot(); next.revision++;
  view.rerender(<NativeCheckEvidence api={api} snapshot={next} onSelect={onSelect} />);
  expect(screen.queryByRole("button", { name: "Use this check evidence" })).not.toBeInTheDocument();
  expect(onSelect).toHaveBeenCalledTimes(1);
});
