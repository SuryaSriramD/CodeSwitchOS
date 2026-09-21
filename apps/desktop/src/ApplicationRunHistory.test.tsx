import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { ApplicationReviewReceipt, ApplicationReviewsApi, ApplicationRunReadView, ApplicationRunHistorySummary, ApplicationRunStepPage, ApplicationRunClassificationPage, ReviewReadRequest } from "@codeswitchos/shared";
import wire from "./__fixtures__/application-run-desktop-wire.json";
import { createApplicationReviewsApi } from "./application-reviews-api";
import { ApplicationRunHistory, readApplicationHistory } from "./ApplicationRunHistory";
import { id } from "./integration-candidates-test-fixtures";

type Sample = { name: string; history: ApplicationRunReadView; steps: ApplicationRunReadView | null; stepPage: ApplicationRunStepPage | null; inspection: ApplicationRunReadView | null; classification: ApplicationRunReadView | null; classificationPage: ApplicationRunClassificationPage | null; };
const all = wire.cases as unknown as Sample[];
const sample = (name = "completedExchangeAndAdd") => structuredClone(all.find(c => c.name === name)!);
const summary = (c: Sample) => (c.history.result as { summary: ApplicationRunHistorySummary; }).summary;
const original = summary(sample()).receipt;
function deferred<T>() { let resolve!: (value: T) => void, reject!: (error: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function view(c: Sample, r: ReviewReadRequest, kind: ApplicationRunReadView["kind"], historyId = r.readId): ApplicationRunReadView {
  const source = kind === "runHistory" ? c.history : kind === "runSteps" ? c.steps : kind === "runInspect" ? c.inspection : c.classification;
  if (!source) throw new Error("test needs an actual mapped fixture kind");
  const v = structuredClone(source); v.request = r.request; v.readId = r.readId;
  const result = v.result;
  if (result?.kind === "runHistory") { result.summary.historyReadId = r.readId; result.summary.receipt.request = r.request; if (result.summary.history) result.summary.history.request = r.request; }
  else if (result?.kind === "runInspect") { result.historyReadId = historyId; result.inspection.receipt.request = r.request; }
  else if (result?.kind === "runSteps") result.summary.historyReadId = historyId;
  else if (result?.kind === "runClassify") { result.summary.historyReadId = historyId; result.summary.request = r.request; result.summary.readId = r.readId; }
  return v;
}
function running(r: ReviewReadRequest, kind: ApplicationRunReadView["kind"] = "runHistory"): ApplicationRunReadView {
  return { ...r, kind, revision: 1, phase: "running", inFlight: true, stopRequested: false, result: null, errorCode: null, applicationAvailable: false };
}
function native(c = sample()) {
  return {
    ...createApplicationReviewsApi(null), transport: "native" as const,
    readApplicationRunHistory: vi.fn<ApplicationReviewsApi["readApplicationRunHistory"]>().mockImplementation(async r => view(c, r, "runHistory")),
    readApplicationRunSteps: vi.fn<ApplicationReviewsApi["readApplicationRunSteps"]>().mockImplementation(async r => view(c, r, "runSteps", r.historyReadId)),
    inspectApplicationRun: vi.fn<ApplicationReviewsApi["inspectApplicationRun"]>().mockImplementation(async r => view(c, r, "runInspect", r.historyReadId)),
    classifyApplicationRun: vi.fn<ApplicationReviewsApi["classifyApplicationRun"]>().mockImplementation(async r => view(c, r, "runClassify", r.historyReadId)),
    getApplicationRunStepPage: vi.fn<ApplicationReviewsApi["getApplicationRunStepPage"]>().mockImplementation(async r => ({ ...structuredClone(c.stepPage!), ...r })),
    getApplicationRunClassificationPage: vi.fn<ApplicationReviewsApi["getApplicationRunClassificationPage"]>().mockImplementation(async r => ({ ...structuredClone(c.classificationPage!), ...r })),
    getApplicationReviewReadStatus: vi.fn<ApplicationReviewsApi["getApplicationReviewReadStatus"]>().mockResolvedValue(null),
    stopApplicationReviewRead: vi.fn<ApplicationReviewsApi["stopApplicationReviewRead"]>().mockImplementation(async r => ({ ...running(r), revision: 2, stopRequested: true })),
  };
}
function panel(api = native(), saved: ApplicationReviewReceipt = original, projectId = saved.request.projectId) {
  const element = (project: string | null) => <><button onClick={() => readApplicationHistory(api, saved)}>Choose this saved review</button><ApplicationRunHistory api={api} projectId={project} /></>;
  const ui = render(element(projectId)); return { api, ui, element };
}
const click = async (name: string) => userEvent.click(await screen.findByRole("button", { name }));
const choose = () => click("Choose this saved review");
const refresh = () => screen.getByRole("button", { name: "Refresh recorded history" });
const recover = () => click("Recover original history read");
async function history(api: ReturnType<typeof native>) { await choose(); await waitFor(() => expect(api.readApplicationRunHistory).toHaveBeenCalledTimes(1)); await waitFor(() => expect(refresh()).toBeEnabled()); }
async function steps(api: ReturnType<typeof native>) { await history(api); await click("Read first recorded steps"); await waitFor(() => expect(api.readApplicationRunSteps).toHaveBeenCalledTimes(1)); await waitFor(() => expect(screen.getByRole("button", { name: "Show saved step page" })).toBeEnabled()); }

describe("original application history controller", () => {
  it("performs no automatic reads and refuses browser preview", async () => {
    const api = native(), ui = panel(api); expect(api.readApplicationRunHistory).not.toHaveBeenCalled(); ui.ui.unmount();
    const browser = { ...native(), transport: "browser-preview" as const }; render(<ApplicationRunHistory api={browser} projectId={original.request.projectId} />);
    act(() => readApplicationHistory(browser, original)); expect(browser.readApplicationRunHistory).not.toHaveBeenCalled(); expect(screen.getByText(/requires the native desktop/)).toBeInTheDocument();
  });
  it("shows original identity and retained journal facts only after explicit selection", async () => {
    const { api } = panel(); await history(api); expect(api.readApplicationRunHistory.mock.calls[0][0].request).toEqual(original.request);
    expect(screen.getByText(/4 recorded claims/)).toBeInTheDocument(); expect(screen.getByText(/writer reservation remains retained/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^(apply|approve|run checks)$/i })).not.toBeInTheDocument(); expect(api.classifyApplicationRun).not.toHaveBeenCalled();
  });
  it("shows authenticated no-run history without inferring owner settlement", async () => {
    const c = sample("readyNoRun"), api = native(c); panel(api, summary(c).receipt); await history(api);
    expect(screen.getByText(/No application run was recorded/)).toBeInTheDocument(); expect(screen.queryByRole("button", { name: "Read first recorded steps" })).not.toBeInTheDocument();
  });
  it("recovers a never-settling initial read independently and ignores its late failure", async () => {
    const api = native(), initial = deferred<ApplicationRunReadView>(); api.readApplicationRunHistory.mockImplementationOnce(() => initial.promise); panel(api); await choose();
    const r = api.readApplicationRunHistory.mock.calls[0][0]; api.getApplicationReviewReadStatus.mockResolvedValueOnce(view(sample(), r, "runHistory")); await recover(); await waitFor(() => expect(refresh()).toBeEnabled());
    const next = deferred<ApplicationRunReadView>(); api.readApplicationRunHistory.mockImplementationOnce(() => next.promise); await click("Refresh recorded history");
    await act(async () => initial.reject(new Error("late lost reply"))); expect(refresh()).toBeDisabled(); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(api.getApplicationReviewReadStatus).toHaveBeenCalledWith(r); expect(api.readApplicationRunHistory).toHaveBeenCalledTimes(2);
  });
  it("retires late original success and finally without regressing newer native state", async () => {
    const api = native(), initial = deferred<ApplicationRunReadView>(); api.readApplicationRunHistory.mockImplementationOnce(() => initial.promise); panel(api); await choose();
    const r = api.readApplicationRunHistory.mock.calls[0][0]; api.getApplicationReviewReadStatus.mockResolvedValueOnce(view(sample(), r, "runHistory")); await recover();
    api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); await click("Refresh recorded history"); await act(async () => initial.resolve(running(r)));
    expect(refresh()).toBeDisabled(); expect(screen.queryByText(/4 recorded claims/)).not.toBeInTheDocument();
  });
  it("does not settle an unresolved original from absent native status", async () => {
    const api = native(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); panel(api); await choose(); await recover();
    expect(refresh()).toBeDisabled(); expect(screen.getByRole("alert")).toHaveTextContent(/original read remains unresolved/);
  });
  it("recovers status through one independent retry while the first status hangs", async () => {
    const api = native(), status = deferred<ApplicationRunReadView | null>(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); api.getApplicationReviewReadStatus.mockImplementationOnce(() => status.promise); panel(api); await choose(); await recover();
    const r = api.readApplicationRunHistory.mock.calls[0][0]; api.getApplicationReviewReadStatus.mockResolvedValueOnce(view(sample(), r, "runHistory")); await click("Retry original status read"); await waitFor(() => expect(refresh()).toBeEnabled());
    await act(async () => status.reject(new Error("late status"))); expect(screen.queryByRole("alert")).not.toBeInTheDocument(); expect(api.getApplicationReviewReadStatus.mock.calls).toEqual([[r], [r]]);
  });
  it("keeps local Stop intent after a failed reply and retries the same original identity", async () => {
    const api = native(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); api.stopApplicationReviewRead.mockRejectedValueOnce(new Error("not received")); panel(api); await choose(); await click("Stop original history read");
    const r = api.readApplicationRunHistory.mock.calls[0][0]; api.getApplicationReviewReadStatus.mockResolvedValueOnce(running(r)); await recover(); await click("Stop original history read");
    expect(api.stopApplicationReviewRead.mock.calls).toEqual([[r], [r]]); expect(screen.getByRole("button", { name: "Stop original history read" })).toBeDisabled(); expect(refresh()).toBeDisabled();
  });
  it("retries a never-settling original Stop independently and ignores its late error", async () => {
    const api = native(), stop = deferred<ApplicationRunReadView>(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); api.stopApplicationReviewRead.mockImplementationOnce(() => stop.promise); panel(api); await choose(); await click("Stop original history read"); await click("Retry original history Stop");
    expect(api.stopApplicationReviewRead.mock.calls[1]).toEqual(api.stopApplicationReviewRead.mock.calls[0]); await act(async () => stop.reject(new Error("late")));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument(); expect(refresh()).toBeDisabled();
  });
  it("retains original read identity through navigation and remount without automatic restart", async () => {
    const api = native(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); const p = panel(api); await choose(); const r = api.readApplicationRunHistory.mock.calls[0][0];
    p.ui.rerender(p.element(id(9090))); expect(screen.getByText(/another project; recovery/)).toBeInTheDocument(); p.ui.unmount(); panel(api, original, id(9090));
    api.getApplicationReviewReadStatus.mockResolvedValueOnce(view(sample(), r, "runHistory")); await recover(); expect(api.readApplicationRunHistory).toHaveBeenCalledTimes(1); expect(refresh()).toBeDisabled(); expect(api.getApplicationReviewReadStatus).toHaveBeenCalledWith(r);
  });
  it("renders unobserved claims without inferring whether effects happened", async () => {
    const c = sample("actualStageObservationNotCommitted"), api = native(c); panel(api, summary(c).receipt); await steps(api); await click("Show saved step page");
    expect(await screen.findByText(/does not establish whether a filesystem effect occurred/)).toBeInTheDocument(); expect(api.getApplicationRunStepPage.mock.calls[0][0].historyReadId).toBe(api.readApplicationRunHistory.mock.calls[0][0].readId);
  });
  it("shows unavailable historical slots without dropping their sequence", async () => {
    const c = sample("olderUnverifiableSlot"), api = native(c); panel(api, summary(c).receipt); await steps(api); await click("Show saved step page");
    await userEvent.click(await screen.findByText(/Step 1 · unverifiable claim/)); expect(screen.getAllByRole("alert")).toHaveLength(2);
  });
  it("recovers the exact cached step page while its original reply never settles", async () => {
    const api = native(), page = deferred<ApplicationRunStepPage>(); api.getApplicationRunStepPage.mockImplementationOnce(() => page.promise); panel(api); await steps(api); await click("Show saved step page"); await click("Retry same recorded page");
    await screen.findByText(/Step 1 ·/); expect(api.getApplicationRunStepPage.mock.calls[1]).toEqual(api.getApplicationRunStepPage.mock.calls[0]);
    api.readApplicationRunSteps.mockImplementationOnce(() => new Promise(() => { })); await click("Read first recorded steps"); await act(async () => page.reject(new Error("late original page")));
    expect(refresh()).toBeDisabled(); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("accepts the original page first and retires an unresolved recovery lane", async () => {
    const api = native(), first = deferred<ApplicationRunStepPage>(), retry = deferred<ApplicationRunStepPage>(); api.getApplicationRunStepPage.mockImplementationOnce(() => first.promise).mockImplementationOnce(() => retry.promise); panel(api); await steps(api); await click("Show saved step page"); await click("Retry same recorded page");
    const r = api.getApplicationRunStepPage.mock.calls[0][0]; await act(async () => first.resolve({ ...sample().stepPage!, ...r })); await screen.findByText(/Step 1 ·/);
    api.readApplicationRunSteps.mockImplementationOnce(() => new Promise(() => { })); await click("Read first recorded steps"); await act(async () => retry.reject(new Error("late retry")));
    expect(refresh()).toBeDisabled(); expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("does not infer original page completion from failed page recovery", async () => {
    const api = native(); api.getApplicationRunStepPage.mockImplementationOnce(() => new Promise(() => { })).mockRejectedValueOnce(new Error("recovery unavailable")); panel(api); await steps(api); await click("Show saved step page"); await click("Retry same recorded page");
    expect(refresh()).toBeDisabled(); expect(screen.getByRole("button", { name: "Retry same recorded page" })).toBeEnabled(); expect(screen.getByRole("alert")).toHaveTextContent(/same cached page/);
  });
  it("keeps comparison explicit and shows frozen Unknown results without resume authority", async () => {
    const { api } = panel(); await history(api); expect(api.classifyApplicationRun).not.toHaveBeenCalled(); await click("Compare current checkout"); await click("Read first comparison paths");
    expect(await screen.findByText(/New files or parents may remain Unknown/)).toBeInTheDocument(); expect(screen.getByText(/Files may have changed since this non-atomic sample/)).toBeInTheDocument(); expect(api.classifyApplicationRun).toHaveBeenCalledTimes(1);
  });
  it("labels an added-file After comparison without claiming a retained original", async () => {
    // Synthetic display case: retain the original Rust fixture unchanged and
    // adjust only this copied row/category to exercise the new classification.
    const c = sample();
    const row = c.classificationPage!.entries.find(entry => entry.path === "new.bin")!;
    expect(row.kind).toBe("unknown");
    expect(row.target).not.toBeNull();
    expect(row.retained).toBeNull();
    row.kind = "after";
    const result = c.classification!.result;
    if (result?.kind !== "runClassify") throw new Error("classification fixture required");
    result.summary.counts.unknown--;
    result.summary.counts.after++;
    const api = native(c);
    panel(api);
    await history(api);
    await click("Compare current checkout");
    await click("Read first comparison paths");
    const label = await screen.findByText("new.bin · Matches the saved after state");
    await userEvent.click(label);
    const details = label.closest("details");
    expect(details).not.toBeNull();
    const facts = within(details!);
    expect(facts.getByText("Observed target").parentElement).toHaveTextContent(/Device .* · inode/);
    expect(facts.getByText("Observed retained file").parentElement).toHaveTextContent("No regular-file observation in this field.");
    expect(screen.queryByText(/retained original observed/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Matching states do not prove past effects/)).toBeInTheDocument();
    expect(screen.getByText(/This result cannot resume or apply changes/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^(apply|resume)$/i })).not.toBeInTheDocument();
    expect(api.classifyApplicationRun).toHaveBeenCalledTimes(1);
  });
  it("shows missing retained blobs as incomplete inspection", async () => {
    const c = sample("missingRetainedMetadataBlob"), api = native(c); panel(api, summary(c).receipt); await history(api); await click("Inspect retained review data");
    expect(await screen.findByText(/Complete planned streams were not authenticated/)).toBeInTheDocument(); expect(screen.getByText(/missing ·/)).toBeInTheDocument();
  });
  it("renders safe timestamps outside Date range as exact Unix milliseconds", async () => {
    const c = sample(); summary(c).completedAtUnixMs = Number.MAX_SAFE_INTEGER; const api = native(c); panel(api); await history(api); expect(screen.getByText(/Unix time 9007199254740991 ms/)).toBeInTheDocument();
  });
  it("returns focus to a stable heading when the selected history closes", async () => {
    const { api } = panel(); await history(api); const close = screen.getByRole("button", { name: "Close selected history" }); close.focus(); await userEvent.click(close);
    expect(screen.getByRole("heading", { name: "Application run history" })).toHaveFocus(); expect(screen.queryByRole("article", { name: /Application history for review/ })).not.toBeInTheDocument();
  });
});

describe("independent history recovery lane ordering", () => {
  it("keeps status retry live when the primary status rejects", async () => {
    const api = native(), primary = deferred<ApplicationRunReadView | null>(), retry = deferred<ApplicationRunReadView | null>(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); api.getApplicationReviewReadStatus.mockImplementationOnce(() => primary.promise).mockImplementationOnce(() => retry.promise); panel(api); await choose(); await recover(); await click("Retry original status read");
    await act(async () => primary.reject(new Error("primary"))); expect(refresh()).toBeDisabled(); expect(api.getApplicationReviewReadStatus).toHaveBeenCalledTimes(2);
    const r = api.readApplicationRunHistory.mock.calls[0][0]; await act(async () => retry.resolve(view(sample(), r, "runHistory"))); await waitFor(() => expect(refresh()).toBeEnabled());
  });
  it("keeps primary status live when its independent retry rejects", async () => {
    const api = native(), primary = deferred<ApplicationRunReadView | null>(); api.readApplicationRunHistory.mockImplementationOnce(() => new Promise(() => { })); api.getApplicationReviewReadStatus.mockImplementationOnce(() => primary.promise).mockRejectedValueOnce(new Error("retry")); panel(api); await choose(); await recover(); await click("Retry original status read"); expect(refresh()).toBeDisabled();
    const r = api.readApplicationRunHistory.mock.calls[0][0]; await act(async () => primary.resolve(view(sample(), r, "runHistory"))); await waitFor(() => expect(refresh()).toBeEnabled());
  });
  it("keeps page retry live when the primary page rejects", async () => {
    const api = native(), primary = deferred<ApplicationRunStepPage>(), retry = deferred<ApplicationRunStepPage>(); api.getApplicationRunStepPage.mockImplementationOnce(() => primary.promise).mockImplementationOnce(() => retry.promise); panel(api); await steps(api); await click("Show saved step page"); await click("Retry same recorded page"); await act(async () => primary.reject(new Error("primary"))); expect(refresh()).toBeDisabled();
    const r = api.getApplicationRunStepPage.mock.calls[0][0]; await act(async () => retry.resolve({ ...sample().stepPage!, ...r })); await screen.findByText(/Step 1 ·/); expect(refresh()).toBeEnabled();
  });
  it("recovers terminal step status while original hangs then reads its original cached page", async () => {
    const api = native(); api.readApplicationRunSteps.mockImplementationOnce(() => new Promise(() => { })); panel(api); await history(api); await click("Read first recorded steps"); const r = api.readApplicationRunSteps.mock.calls[0][0]; api.getApplicationReviewReadStatus.mockResolvedValueOnce(view(sample(), r, "runSteps", r.historyReadId)); await recover(); await click("Show saved step page"); await screen.findByText(/Step 1 ·/); expect(api.getApplicationRunStepPage).toHaveBeenCalledWith(r);
  });
  it("keeps read-only original historical pages accessible after project navigation", async () => {
    const api = native(), p = panel(api); await steps(api); const originalRead = api.readApplicationRunSteps.mock.calls[0][0]; p.ui.rerender(p.element(id(9191))); await click("Show saved step page"); await screen.findByText(/Step 1 ·/); expect(api.getApplicationRunStepPage).toHaveBeenCalledWith(originalRead); expect(screen.getByText(/another project; recovery/)).toBeInTheDocument(); expect(screen.getByRole("button", { name: "Compare current checkout" })).toBeDisabled();
  });
});

describe("native dependent-read status and Stop request shape", () => {
  for (const kind of ["runSteps", "runInspect", "runClassify"] as const) {
    it(`sends only original request and readId for ${kind} status and Stop`, async () => {
      const api = native();
      const method = kind === "runSteps" ? api.readApplicationRunSteps : kind === "runInspect" ? api.inspectApplicationRun : api.classifyApplicationRun;
      method.mockImplementationOnce(() => new Promise<ApplicationRunReadView>(() => { }));
      panel(api); await history(api);
      await click(kind === "runSteps" ? "Read first recorded steps" : kind === "runInspect" ? "Inspect retained review data" : "Compare current checkout");
      const sent = method.mock.calls[0][0];
      expect(sent.historyReadId).toBe(api.readApplicationRunHistory.mock.calls[0][0].readId);
      if (kind === "runSteps") expect(sent).toHaveProperty("after", 0);
      const exact = { request: sent.request, readId: sent.readId };
      api.getApplicationReviewReadStatus.mockImplementationOnce(async request => {
        expect(Object.keys(request).sort()).toEqual(["readId", "request"]);
        expect(request).toEqual(exact);
        return running(exact, kind);
      });
      await recover();
      api.stopApplicationReviewRead.mockImplementationOnce(async request => {
        expect(Object.keys(request).sort()).toEqual(["readId", "request"]);
        expect(request).toEqual(exact);
        return { ...running(exact, kind), revision: 2, stopRequested: true };
      });
      await click("Stop original history read");
      expect(api.getApplicationReviewReadStatus).toHaveBeenCalledWith(exact);
      expect(api.stopApplicationReviewRead).toHaveBeenCalledWith(exact);
      expect(screen.queryByRole("alert")).not.toBeInTheDocument();
      expect(method).toHaveBeenCalledTimes(1);
      expect(refresh()).toBeDisabled();
    });
  }
});
