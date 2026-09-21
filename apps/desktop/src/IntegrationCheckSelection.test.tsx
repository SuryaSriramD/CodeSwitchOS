import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { IntegrationCandidateReceipt, IntegrationCheckSelectionContextRequest, IntegrationCheckSelectionOperation,
  IntegrationCheckSelectionReadRequest, IntegrationCheckSelectionReadView, IntegrationCheckSelectionReceipt, IntegrationCheckSelectionLookup, IntegrationCheckSelectionInspectRequest, SelectIntegrationChecks } from "@codeswitchos/shared";
import wire from "./__fixtures__/integration-check-selection-desktop-wire.json";
import { IntegrationCheckSelection } from "./IntegrationCheckSelection";

// The base is an actual Rust-produced encrypted journey. Responses modified in
// these controller tests are explicit synthetic timing/corruption scenarios.
const clone = <T,>(x: T): T => structuredClone(x);
const journey = wire.journey;
const candidate = journey.candidate as IntegrationCandidateReceipt;
const projectId = candidate.record.request.selection.expectedProjectId;
const projectRevision = journey.request.expectedProjectRevision;
const otherProject = "10000000-0000-4000-8000-000000000099";
function deferred<T>() { let resolve!: (v: T) => void, reject!: (e: Error) => void; const promise = new Promise<T>((a, b) => { resolve = a; reject = b; }); return { promise, resolve, reject }; }
function context(request: IntegrationCheckSelectionContextRequest): IntegrationCheckSelectionReadView {
  return { ...clone(journey.context), request: { kind: "context", request } } as unknown as IntegrationCheckSelectionReadView;
}
function saved(request: SelectIntegrationChecks): IntegrationCheckSelectionReceipt {
  const result = clone(journey.saved.receipt) as IntegrationCheckSelectionReceipt;
  result.record.definitions = request.checks.map(pin => clone(result.record.definitions[journey.request.checks.findIndex(p => p.checkId === pin.checkId)]));
  result.record.request = clone(request); result.record.revision = request.expectedSelectionRevision + 1;
  result.binding.commandId = request.commandId; result.binding.revision = result.record.revision;
  result.binding.source.commandId = `integration-required-checks:${request.commandId}`; result.binding.source.revision = result.record.revision;
  return result;
}
function operation(request: SelectIntegrationChecks, revision = 2, phase: IntegrationCheckSelectionOperation["phase"] = "saved"): IntegrationCheckSelectionOperation {
  return { request, revision, phase, inFlight: phase === "saving", receipt: phase === "saved" ? saved(request) : null, retryAvailable: phase === "unconfirmed", executionAvailable: false };
}
function lookup(request: SelectIntegrationChecks, revision = 2, phase: IntegrationCheckSelectionOperation["phase"] = "saved") {
  const { request: _, receipt, executionAvailable, ...state } = operation(request, revision, phase);
  return { request, attempt: phase === "saving" ? "inFlight" as const : "terminal" as const, operation: state, receipt, executionAvailable };
}
function status(request: IntegrationCheckSelectionReadRequest, phase: "unavailable" | "retired" = "retired"): IntegrationCheckSelectionReadView {
  return { request, revision: phase === "retired" ? 3 : 2, phase, inFlight: false, result: null, executionAvailable: false };
}
function native() {
  return {
    transport: "native" as const,
    readIntegrationCheckSelectionContext: vi.fn(async (r: IntegrationCheckSelectionContextRequest) => context(r)),
    selectRequiredIntegrationChecks: vi.fn(async (r: SelectIntegrationChecks) => operation(r)),
    getIntegrationCheckSelectionLookup: vi.fn(async (r: SelectIntegrationChecks): Promise<IntegrationCheckSelectionLookup> => lookup(r)),
    inspectIntegrationCheckSelection: vi.fn(async (r: IntegrationCheckSelectionInspectRequest) => ({ ...clone(journey.inspection), request: { kind: "eligibility", request: r }, result: { kind: "eligibility", receipt: saved({ ...clone(journey.request as SelectIntegrationChecks), commandId: r.binding.commandId }) } } as IntegrationCheckSelectionReadView)),
    getIntegrationCheckSelectionReadStatus: vi.fn(async (_r: IntegrationCheckSelectionReadRequest): Promise<IntegrationCheckSelectionReadView | null> => null),
  };
}
function mount(api = native()) { return { api, ui: render(<IntegrationCheckSelection api={api} projectId={projectId} projectRevision={projectRevision} candidates={[candidate]} creationRetained={false} />) }; }
const button = (name: string) => screen.getByRole("button", { name });
const saveButton = () => button("Save required check order");
const finishButton = () => button("Finish original required-check request");
const recover = () => button("Recover original required-check receipt");
const retry = () => button("Retry exact required-check request");
async function load() {
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Candidate for required checks" }), candidate.record.candidateId);
  await userEvent.click(button("Load current check choices"));
  await screen.findByRole("button", { name: "Add First required test" });
}
async function choose() { await load(); await userEvent.click(button("Add First required test")); await userEvent.click(button("Add Second required lint")); }
async function start() { await choose(); await userEvent.click(saveButton()); }

describe("required-check selection controller", () => {
  it("does no initial read or automatic save and starts without a default candidate", () => {
    const { api } = mount(); expect(api.readIntegrationCheckSelectionContext).not.toHaveBeenCalled();
    expect(api.selectRequiredIntegrationChecks).not.toHaveBeenCalled(); expect(screen.getByRole("combobox")).toHaveValue("");
    expect(button("Load current check choices")).toBeDisabled();
    expect(screen.queryByRole("button", { name: /run checks|approve apply|stop/i })).not.toBeInTheDocument();
  });
  it("browser preview offers no fake readiness or provider fallback", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    render(<IntegrationCheckSelection api={api} projectId={projectId} projectRevision={projectRevision} candidates={[candidate]} creationRetained={false} />);
    expect(screen.getByText(/unavailable in browser preview/)).toBeInTheDocument(); expect(api.readIntegrationCheckSelectionContext).not.toHaveBeenCalled();
  });
  it("saves the explicit reordered full list with distinct selection and team revisions", async () => {
    const { api } = mount(); await choose(); await userEvent.click(button("Move check 2 up")); await userEvent.click(saveButton());
    await waitFor(() => expect(api.selectRequiredIntegrationChecks).toHaveBeenCalledOnce());
    const r = api.selectRequiredIntegrationChecks.mock.calls[0][0]; expect(r.checks.map(p => p.checkId)).toEqual([...journey.request.checks].reverse().map(p => p.checkId));
    expect(r.expectedSelectionRevision).toBe(0); expect(r.selection).toEqual(journey.request.selection);
    expect(r.commandId).not.toBe(journey.request.commandId); await waitFor(() => expect(finishButton()).toBeEnabled());
    expect(screen.getByText(/Saving this choice does not run checks/)).toBeInTheDocument();
  });
  it("requires at least one check and permits explicit remove before saving", async () => {
    const { api } = mount(); await load(); expect(saveButton()).toBeDisabled();
    await userEvent.click(button("Add First required test")); await userEvent.click(button("Remove check 1"));
    expect(saveButton()).toBeDisabled(); expect(api.selectRequiredIntegrationChecks).not.toHaveBeenCalled();
  });
  it("displays full approved definitions and keeps execution and Apply unavailable", async () => {
    mount(); await choose(); expect(screen.getByText("Choices can change after loading. Saving rechecks the selected choices.")).toBeInTheDocument();
    expect(screen.getByText("Approved definition First required test")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^apply$|^run|^approve/i })).not.toBeInTheDocument();
  });
  it("retains the exact command and ordered definitions after a rejected save reply", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockRejectedValueOnce(new Error("lost")); mount(api); await start();
    await screen.findByRole("alert"); const original = api.selectRequiredIntegrationChecks.mock.calls[0][0];
    await userEvent.click(recover()); await waitFor(() => expect(finishButton()).toBeEnabled());
    expect(api.getIntegrationCheckSelectionLookup).toHaveBeenCalledWith(original); expect(api.selectRequiredIntegrationChecks).toHaveBeenCalledOnce();
  });
  it("recovers a terminal save while the original promise never settles", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockImplementationOnce(() => new Promise(() => {})); mount(api); await start();
    await userEvent.click(recover()); await waitFor(() => expect(finishButton()).toBeEnabled()); await userEvent.click(finishButton());
    expect(screen.queryByRole("article", { name: "Original required-check request" })).not.toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Required integration checks" })).toHaveFocus();
  });
  it("does not settle a never-ending original save from an unseen or running lookup", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockImplementationOnce(() => new Promise(() => {}));
    api.getIntegrationCheckSelectionLookup.mockImplementationOnce(async r => ({ request: r, attempt: "unseen", operation: null, receipt: null, executionAvailable: false }));
    mount(api); await start(); await userEvent.click(recover()); expect(finishButton()).toBeDisabled(); expect(retry()).toBeDisabled();
    api.getIntegrationCheckSelectionLookup.mockImplementationOnce(async r => lookup(r, 1, "saving")); await userEvent.click(recover()); expect(finishButton()).toBeDisabled();
  });
  it("ignores an old terminal absence sampled during retry even when the retry reply rejects", async () => {
    const api = native(), delayed = deferred<ReturnType<typeof lookup>>(), retried = deferred<IntegrationCheckSelectionOperation>();
    api.selectRequiredIntegrationChecks.mockImplementationOnce(async r => operation(r, 2, "unconfirmed")).mockImplementationOnce(() => retried.promise);
    mount(api); await start(); await waitFor(() => expect(retry()).toBeEnabled()); await userEvent.click(retry());
    api.getIntegrationCheckSelectionLookup.mockImplementationOnce(() => delayed.promise); await userEvent.click(recover());
    const original = api.selectRequiredIntegrationChecks.mock.calls[0][0];
    await act(async () => delayed.resolve(lookup(original, 2, "unconfirmed"))); await act(async () => retried.reject(new Error("new reply lost")));
    expect(finishButton()).toBeDisabled(); expect(screen.queryByText(/This lookup did not find/)).not.toBeInTheDocument();
    api.getIntegrationCheckSelectionLookup.mockImplementationOnce(async r => lookup(r, 4, "unconfirmed"));
    await userEvent.click(recover()); await waitFor(() => expect(finishButton()).toBeEnabled());
    expect(api.selectRequiredIntegrationChecks.mock.calls[1][0]).toEqual(original);
  });
  it("rejects first saved receipt with changed full definitions despite matching request pins", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockImplementationOnce(async r => {
      const next = operation(r); next.receipt!.record.definitions[0].definition.args = ["changed"]; return next;
    }); mount(api); await start(); await screen.findByRole("alert"); expect(finishButton()).toBeDisabled();
    expect(screen.queryByRole("article", { name: "Saved required check order" })).not.toBeInTheDocument();
  });
  it("rejects first recovered receipt with reordered definitions and exact request pins", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockRejectedValueOnce(new Error("lost"));
    api.getIntegrationCheckSelectionLookup.mockImplementationOnce(async r => { const next = lookup(r); next.receipt!.record.definitions.reverse(); return next; });
    mount(api); await start(); await screen.findByRole("alert"); await userEvent.click(recover()); expect(finishButton()).toBeDisabled();
  });
  it("permits one independent receipt retry when the first lookup never settles", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockRejectedValueOnce(new Error("lost")); api.getIntegrationCheckSelectionLookup.mockImplementationOnce(() => new Promise(() => {}));
    mount(api); await start(); await screen.findByRole("alert"); await userEvent.click(recover()); await userEvent.click(button("Retry original receipt lookup"));
    await waitFor(() => expect(finishButton()).toBeEnabled()); expect(api.getIntegrationCheckSelectionLookup).toHaveBeenCalledTimes(2);
  });
  it("a rejected primary lookup does not settle the unresolved recovery slot", async () => {
    const api = native(), a = deferred<ReturnType<typeof lookup>>(), b = deferred<ReturnType<typeof lookup>>();
    api.selectRequiredIntegrationChecks.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionLookup.mockImplementationOnce(() => a.promise).mockImplementationOnce(() => b.promise);
    mount(api); await start(); await userEvent.click(recover()); await userEvent.click(button("Retry original receipt lookup"));
    await act(async () => a.reject(new Error("primary lost"))); expect(finishButton()).toBeDisabled();
    await act(async () => b.resolve(lookup(api.selectRequiredIntegrationChecks.mock.calls[0][0]))); expect(finishButton()).toBeEnabled();
  });
  it("a rejected lookup retry cannot discard the unresolved primary", async () => {
    const api = native(), a = deferred<ReturnType<typeof lookup>>(), b = deferred<ReturnType<typeof lookup>>();
    api.selectRequiredIntegrationChecks.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionLookup.mockImplementationOnce(() => a.promise).mockImplementationOnce(() => b.promise);
    mount(api); await start(); await userEvent.click(recover()); await userEvent.click(button("Retry original receipt lookup"));
    await act(async () => b.reject(new Error("retry lost"))); expect(finishButton()).toBeDisabled();
    await act(async () => a.resolve(lookup(api.selectRequiredIntegrationChecks.mock.calls[0][0]))); expect(finishButton()).toBeEnabled();
  });
  it("late original success cannot regress recovered completion or the next read", async () => {
    const api = native(), original = deferred<IntegrationCheckSelectionOperation>(); api.selectRequiredIntegrationChecks.mockImplementationOnce(() => original.promise);
    mount(api); await start(); const r = api.selectRequiredIntegrationChecks.mock.calls[0][0]; await userEvent.click(recover());
    await waitFor(() => expect(finishButton()).toBeEnabled()); await userEvent.click(finishButton());
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); await userEvent.click(button("Load current check choices"));
    await act(async () => original.resolve(operation(r, 1, "saving"))); expect(button("Load current check choices")).toBeDisabled();
    expect(screen.queryByRole("article", { name: "Original required-check request" })).not.toBeInTheDocument();
  });
  it("late original failure and finally cannot alter a new pending read", async () => {
    const api = native(), original = deferred<IntegrationCheckSelectionOperation>(); api.selectRequiredIntegrationChecks.mockImplementationOnce(() => original.promise);
    mount(api); await start(); await userEvent.click(recover()); await waitFor(() => expect(finishButton()).toBeEnabled()); await userEvent.click(finishButton());
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); await userEvent.click(button("Load current check choices"));
    await act(async () => original.reject(new Error("late original error"))); expect(button("Load current check choices")).toBeDisabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("navigation and remount retain original save identity without starting another request", async () => {
    const api = native(); api.selectRequiredIntegrationChecks.mockImplementationOnce(() => new Promise(() => {})); const { ui } = mount(api); await start();
    const r = api.selectRequiredIntegrationChecks.mock.calls[0][0]; ui.unmount();
    render(<IntegrationCheckSelection api={api} projectId={otherProject} projectRevision={9} candidates={[]} creationRetained={false} />);
    expect(screen.getByText("This request belongs to another project.")).toBeInTheDocument();
    await userEvent.click(recover()); await waitFor(() => expect(finishButton()).toBeEnabled()); expect(api.getIntegrationCheckSelectionLookup).toHaveBeenCalledWith(r);
    expect(button("Check current eligibility")).toBeDisabled(); expect(api.selectRequiredIntegrationChecks).toHaveBeenCalledOnce();
  });
  it("requires a fresh explicit context load after project revision changes", async () => {
    const { api, ui } = mount(); await choose(); ui.rerender(<IntegrationCheckSelection api={api} projectId={projectId} projectRevision={projectRevision + 1} candidates={[candidate]} creationRetained={false} />);
    expect(screen.queryByRole("button", { name: "Save required check order" })).not.toBeInTheDocument(); expect(api.selectRequiredIntegrationChecks).not.toHaveBeenCalled();
  });
  it("recovers a never-settling context call through terminal expired-cache status", async () => {
    const api = native(); api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionReadStatus.mockImplementation(async r => status(r)); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await userEvent.click(button("Recover original selection read")); await screen.findByText(/previous read finished, but its cached details expired/);
    expect(button("Load current check choices")).toBeEnabled(); expect(api.readIntegrationCheckSelectionContext).toHaveBeenCalledOnce();
  });
  it("missing read status never retires an unresolved original call", async () => {
    const api = native(); api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await userEvent.click(button("Recover original selection read")); expect(button("Load current check choices")).toBeDisabled(); expect(button("Retry exact original selection read")).toBeDisabled();
  });
  it("retired status retains already received history and never invents eligibility", async () => {
    const { api } = mount(); await load(); api.getIntegrationCheckSelectionReadStatus.mockImplementation(async r => status(r));
    await userEvent.click(button("Recover original selection read")); await screen.findByText(/cached details expired/);
    expect(screen.getByRole("region", { name: "Loaded required-check context" })).toBeInTheDocument();
    expect(screen.queryByText(/matched the current inputs when checked/)).not.toBeInTheDocument();
  });
  it("same-read status retry is independent and bounded to two pending calls", async () => {
    const api = native(), a = deferred<IntegrationCheckSelectionReadView | null>(), b = deferred<IntegrationCheckSelectionReadView | null>();
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(() => a.promise).mockImplementationOnce(() => b.promise); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await userEvent.click(button("Recover original selection read")); await userEvent.click(button("Retry original selection status")); expect(button("Retry original selection status")).toBeDisabled();
    const r = api.getIntegrationCheckSelectionReadStatus.mock.calls[0][0]; expect(api.getIntegrationCheckSelectionReadStatus.mock.calls[1][0]).toEqual(r);
    await act(async () => b.resolve(status(r))); expect(button("Load current check choices")).toBeEnabled();
    await act(async () => a.reject(new Error("late"))); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("a failed primary read status leaves its pending retry independent", async () => {
    const api = native(), a = deferred<IntegrationCheckSelectionReadView | null>(), b = deferred<IntegrationCheckSelectionReadView | null>();
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(() => a.promise).mockImplementationOnce(() => b.promise); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await userEvent.click(button("Recover original selection read")); await userEvent.click(button("Retry original selection status"));
    const original = api.getIntegrationCheckSelectionReadStatus.mock.calls[0][0];
    await act(async () => a.reject(new Error("primary failed"))); expect(button("Load current check choices")).toBeDisabled();
    await act(async () => b.resolve(status(original))); expect(button("Load current check choices")).toBeEnabled();
  });
  it("a failed read-status retry leaves the original pending status independent", async () => {
    const api = native(), a = deferred<IntegrationCheckSelectionReadView | null>(), b = deferred<IntegrationCheckSelectionReadView | null>();
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(() => a.promise).mockImplementationOnce(() => b.promise); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await userEvent.click(button("Recover original selection read")); await userEvent.click(button("Retry original selection status"));
    const original = api.getIntegrationCheckSelectionReadStatus.mock.calls[0][0];
    await act(async () => b.reject(new Error("retry failed"))); expect(button("Load current check choices")).toBeDisabled();
    await act(async () => a.resolve(status(original))); expect(button("Load current check choices")).toBeEnabled();
  });
  it("recovers the original read identity after navigation and remount", async () => {
    const api = native(); api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); const { ui } = mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    const original = api.readIntegrationCheckSelectionContext.mock.calls[0][0]; ui.unmount();
    render(<IntegrationCheckSelection api={api} projectId={otherProject} projectRevision={2} candidates={[]} creationRetained={false} />);
    api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(async () => context(original));
    await userEvent.click(button("Recover original selection read")); await screen.findByText("This read belongs to another project.");
    expect(api.getIntegrationCheckSelectionReadStatus).toHaveBeenCalledWith({ kind: "context", request: original });
    expect(screen.queryByRole("button", { name: "Save required check order" })).not.toBeInTheDocument();
    expect(api.readIntegrationCheckSelectionContext).toHaveBeenCalledOnce();
  });
  it("late original context success cannot overwrite a newer explicit read", async () => {
    const api = native(), old = deferred<IntegrationCheckSelectionReadView>(); api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => old.promise); api.getIntegrationCheckSelectionReadStatus.mockImplementation(async r => status(r)); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    const original = api.readIntegrationCheckSelectionContext.mock.calls[0][0]; await userEvent.click(button("Recover original selection read"));
    await waitFor(() => expect(button("Load current check choices")).toBeEnabled()); api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); await userEvent.click(button("Load current check choices"));
    await act(async () => old.resolve(context(original))); expect(button("Load current check choices")).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Add First required test" })).not.toBeInTheDocument();
  });
  it("late status failure and finally cannot release a newer explicit read", async () => {
    const api = native(), old = deferred<IntegrationCheckSelectionReadView | null>(); api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(() => old.promise); mount(api); await load();
    await userEvent.click(button("Recover original selection read")); api.getIntegrationCheckSelectionReadStatus.mockImplementationOnce(async r => status(r)); await userEvent.click(button("Retry original selection status"));
    api.readIntegrationCheckSelectionContext.mockImplementationOnce(() => new Promise(() => {})); await userEvent.click(button("Load current check choices"));
    await act(async () => old.reject(new Error("late"))); expect(button("Load current check choices")).toBeDisabled(); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("a changed same-ID response is rejected without losing the original read", async () => {
    const api = native(); api.readIntegrationCheckSelectionContext.mockImplementationOnce(async r => context({ ...r, readId: otherProject })); mount(api);
    await userEvent.selectOptions(screen.getByRole("combobox"), candidate.record.candidateId); await userEvent.click(button("Load current check choices"));
    await screen.findByRole("alert"); expect(button("Load current check choices")).toBeDisabled();
    expect(screen.queryByRole("region", { name: "Loaded required-check context" })).not.toBeInTheDocument();
  });
  it("creation ownership blocks new context work without clearing retained historical details", async () => {
    const { api, ui } = mount(); await load(); ui.rerender(<IntegrationCheckSelection api={api} projectId={projectId} projectRevision={projectRevision} candidates={[candidate]} creationRetained />);
    expect(button("Load current check choices")).toBeDisabled(); expect(screen.getByRole("region", { name: "Loaded required-check context" })).toBeInTheDocument();
    expect(api.readIntegrationCheckSelectionContext).toHaveBeenCalledOnce();
  });
  it("unavailable eligibility leaves the saved historical order intact", async () => {
    const api = native(); api.inspectIntegrationCheckSelection.mockImplementation(async r => status({ kind: "eligibility", request: r }, "unavailable")); mount(api); await start();
    await waitFor(() => expect(finishButton()).toBeEnabled()); await userEvent.click(button("Check current eligibility"));
    await screen.findByText(/Current data or eligibility could not be confirmed/);
    expect(within(screen.getByRole("article", { name: "Saved required check order" })).getByRole("heading", { name: "Saved required order" })).toBeInTheDocument();
    expect(api.selectRequiredIntegrationChecks).toHaveBeenCalledOnce();
  });
});
