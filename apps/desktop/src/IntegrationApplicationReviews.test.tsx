import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type {
  ApplicationReviewsApi, ReviewReadRequest, ReviewReadView,
  ReviewOperationView, ReviewHistoryPage, ReviewPage, ReviewClassificationPage,
} from "@codeswitchos/shared";
import { IntegrationApplicationReviews } from "./IntegrationApplicationReviews";
import { createApplicationReviewsApi } from "./application-reviews-api";
import { candidate, change, classificationPage, history, operation, page, read, receipt, request } from "./application-reviews-test-fixtures";
import { conflict, id } from "./integration-candidates-test-fixtures";

// Synthetic controller states test request ownership, uncertainty and navigation.
// They are not native service or filesystem readiness evidence.
function native() {
  return {
    ...createApplicationReviewsApi(null), transport: "native" as const,
    prepareApplicationReview: vi.fn<ApplicationReviewsApi["prepareApplicationReview"]>().mockRejectedValue(new Error("lost Prepare reply")),
    getApplicationReviewStatus: vi.fn<ApplicationReviewsApi["getApplicationReviewStatus"]>().mockImplementation(async r => operation(r)),
    getApplicationReviewLookup: vi.fn<ApplicationReviewsApi["getApplicationReviewLookup"]>().mockImplementation(async r => ({ request: r, attempt: "unseen", operation: null, receipt: null })),
    retryApplicationReview: vi.fn<ApplicationReviewsApi["retryApplicationReview"]>().mockRejectedValue(new Error("lost retry reply")),
    stopApplicationReview: vi.fn<ApplicationReviewsApi["stopApplicationReview"]>().mockImplementation(async r => operation(r, { revision: 2, stopRequested: true })),
    listApplicationReviews: vi.fn<ApplicationReviewsApi["listApplicationReviews"]>().mockResolvedValue(history()),
    inspectApplicationReview: vi.fn<ApplicationReviewsApi["inspectApplicationReview"]>().mockRejectedValue(new Error("lost inspection reply")),
    openApplicationReview: vi.fn<ApplicationReviewsApi["openApplicationReview"]>().mockRejectedValue(new Error("lost open reply")),
    classifyApplicationReview: vi.fn<ApplicationReviewsApi["classifyApplicationReview"]>().mockRejectedValue(new Error("lost classification reply")),
    getApplicationReviewReadStatus: vi.fn<ApplicationReviewsApi["getApplicationReviewReadStatus"]>().mockResolvedValue(null),
    stopApplicationReviewRead: vi.fn<ApplicationReviewsApi["stopApplicationReviewRead"]>().mockRejectedValue(new Error("lost read Stop reply")),
    getApplicationReviewPage: vi.fn<ApplicationReviewsApi["getApplicationReviewPage"]>().mockRejectedValue(new Error("missing cached page")),
    getApplicationReviewClassificationPage: vi.fn<ApplicationReviewsApi["getApplicationReviewClassificationPage"]>().mockRejectedValue(new Error("missing cached comparison")),
  };
}
const selector = () => screen.getByRole("combobox", { name: "Saved candidate for application review" });
const prepare = () => screen.getByRole("button", { name: "Prepare review" });
const original = () => screen.getByRole("article", { name: "Original application review request" });
const originalRead = () => screen.getByRole("article", { name: "Original saved review read" });
const recover = () => screen.getByRole("button", { name: "Recover original review receipt" });
const refresh = () => screen.getByRole("button", { name: "Refresh saved reviews" });
function panel(api = native()) {
  const ui = render(<IntegrationApplicationReviews api={api} projectId={request.projectId} projectRevision={1} candidates={[candidate]} />);
  return { api, ui };
}
async function chooseAndPrepare() {
  await userEvent.selectOptions(selector(), candidate.record.candidateId);
  await userEvent.click(prepare());
}
async function openHistory() {
  await userEvent.click(refresh());
  await userEvent.click(await screen.findByRole("button", { name: `Open review ${request.commandId}` }));
}
function running(r: ReviewReadRequest): ReviewReadView {
  return { ...read(), ...r, revision: 1, phase: "running", inFlight: true, result: null };
}
function completed(r: ReviewReadRequest): ReviewReadView {
  const value = read();
  if (value.result?.kind !== "open") throw new Error("bad synthetic test state");
  return { ...value, ...r, result: { kind: "open", summary: { ...value.result.summary, receipt: receipt("ready", r.request) } } };
}

describe("explicit saved application review preparation", () => {
  it("makes no automatic selection, history read, preparation or effect request", async () => {
    const { api } = panel();
    expect(selector()).toHaveValue("");
    expect(prepare()).toBeDisabled();
    expect(api.listApplicationReviews).not.toHaveBeenCalled();
    await userEvent.selectOptions(selector(), candidate.record.candidateId);
    expect(api.prepareApplicationReview).not.toHaveBeenCalled();
    await userEvent.click(prepare());
    await within(original()).findByRole("alert");
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    expect(sent).toEqual({ ...request, commandId: sent.commandId });
    expect(sent.commandId).not.toBe(request.commandId);
    expect(Object.keys(sent).sort()).toEqual(["candidateId", "commandId", "expectedMergeDigest", "expectedRevision", "projectId"]);
    expect(screen.queryByRole("button", { name: /approve|apply|run checks/i })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Close original request card" })).not.toBeInTheDocument();
  });
  it("requires native transport and a clean candidate", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    const ui = render(<IntegrationApplicationReviews api={api} projectId={request.projectId} projectRevision={1} candidates={[candidate]} />);
    expect(selector()).toBeDisabled();
    expect(refresh()).toBeDisabled();
    ui.unmount();
    const conflicted = conflict.summary.receipt;
    render(<IntegrationApplicationReviews api={native()} projectId={conflicted.record.request.selection.expectedProjectId} projectRevision={1} candidates={[conflicted]} />);
    expect(screen.getByRole("option", { name: /resolve merge conflicts first/ })).toBeDisabled();
    expect(prepare()).toBeDisabled();
  });
  it("retains a failed original request across navigation and remount", async () => {
    const { api, ui } = panel();
    await chooseAndPrepare();
    await within(original()).findByRole("alert");
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    ui.unmount();
    render(<IntegrationApplicationReviews api={api} projectId={id(990)} projectRevision={2} candidates={[]} />);
    expect(selector()).toHaveValue("");
    expect(within(original()).getByText(/another project/)).toBeInTheDocument();
    await userEvent.click(recover());
    expect(api.getApplicationReviewLookup).toHaveBeenCalledExactlyOnceWith(sent);
    expect(api.prepareApplicationReview).toHaveBeenCalledOnce();
    const close = await screen.findByRole("button", { name: "Close original request card" });
    await userEvent.click(close);
    expect(refresh()).toHaveFocus();
    expect(screen.queryByRole("article", { name: "Original application review request" })).not.toBeInTheDocument();
  });
  it("does not retire a newer saved receipt while its original owner remains retained", async () => {
    const api = native();
    api.getApplicationReviewLookup.mockImplementation(async r => ({
      request: r, attempt: "inFlight", operation: operation(r, { receipt: receipt("planned", r) }), receipt: receipt("ready", r),
    }));
    panel(api);
    await chooseAndPrepare();
    await within(original()).findByRole("alert");
    await userEvent.click(recover());
    await waitFor(() => expect(api.getApplicationReviewLookup).toHaveBeenCalledOnce());
    expect(screen.queryByRole("button", { name: "Close original request card" })).not.toBeInTheDocument();
    expect(within(original()).getByRole("button", { name: /^Open review/ })).toBeDisabled();
  });
  it("retries only the retained original save and never repeats Prepare", async () => {
    const api = native();
    api.prepareApplicationReview.mockImplementation(async r => operation(r, {
      phase: "persistencePending", inFlight: false, retryAvailable: true,
      receipt: receipt("intent", r), errorCode: "persistenceUncertain",
    }));
    panel(api);
    await chooseAndPrepare();
    await userEvent.click(await screen.findByRole("button", { name: "Retry same review save" }));
    await within(original()).findByRole("alert");
    expect(api.retryApplicationReview).toHaveBeenCalledExactlyOnceWith(api.prepareApplicationReview.mock.calls[0][0]);
    expect(api.prepareApplicationReview).toHaveBeenCalledOnce();
  });
  it("retries an unconfirmed Stop on the same identity after a running status is recovered", async () => {
    const api = native();
    api.prepareApplicationReview.mockImplementation(async r => operation(r));
    api.stopApplicationReview.mockRejectedValueOnce(new Error("Stop did not reach native"));
    api.getApplicationReviewLookup.mockImplementation(async r => ({ request: r, attempt: "inFlight", operation: operation(r), receipt: null }));
    panel(api);
    await chooseAndPrepare();
    const stop = screen.getByRole("button", { name: "Stop review preparation" });
    await userEvent.click(stop);
    await within(original()).findByRole("alert");
    await userEvent.click(recover());
    await waitFor(() => expect(recover()).not.toBeDisabled());
    expect(stop).not.toBeDisabled();
    await userEvent.click(stop);
    await waitFor(() => expect(stop).toBeDisabled());
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    expect(api.stopApplicationReview.mock.calls).toEqual([[sent], [sent]]);
    expect(api.prepareApplicationReview).toHaveBeenCalledOnce();
    expect(prepare()).toBeDisabled();
  });
  it("keeps Stop and the original card while Prepare reply is outstanding", async () => {
    const api = native();
    let finish!: (value: ReviewOperationView) => void;
    api.prepareApplicationReview.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    panel(api);
    await chooseAndPrepare();
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    await userEvent.click(screen.getByRole("button", { name: "Stop review preparation" }));
    expect(api.stopApplicationReview).toHaveBeenCalledExactlyOnceWith(sent);
    expect(recover()).not.toBeDisabled();
    await act(async () => finish(operation(sent)));
    expect(screen.getByRole("button", { name: "Stop review preparation" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Close original request card" })).not.toBeInTheDocument();
  });
  it("does not close a settled preparation until its outstanding Stop reply settles", async () => {
    const api = native();
    let prepared!: (value: ReviewOperationView) => void;
    let stopped!: (value: ReviewOperationView) => void;
    api.prepareApplicationReview.mockImplementation(() => new Promise(resolve => { prepared = resolve; }));
    api.stopApplicationReview.mockImplementation(() => new Promise(resolve => { stopped = resolve; }));
    panel(api);
    await chooseAndPrepare();
    await userEvent.click(screen.getByRole("button", { name: "Stop review preparation" }));
    const r = api.prepareApplicationReview.mock.calls[0][0];
    const terminal = operation(r, { revision: 2, phase: "ready", inFlight: false, ownerRetained: false, receipt: receipt("ready", r) });
    await act(async () => prepared(terminal));
    expect(screen.getByRole("button", { name: "Close original request card" })).toBeDisabled();
    await act(async () => stopped({ ...terminal, revision: 3, stopRequested: true }));
    expect(screen.getByRole("button", { name: "Close original request card" })).not.toBeDisabled();
  });
  it("rejects a substituted original reply without exposing its Ready state", async () => {
    const api = native();
    api.prepareApplicationReview.mockImplementation(async r => operation({ ...r, projectId: id(999) }, {
      phase: "ready", inFlight: false, ownerRetained: false, receipt: receipt("ready", r),
    }));
    panel(api);
    await chooseAndPrepare();
    await within(original()).findByRole("alert");
    expect(within(original()).queryByText(/Saved phase/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Close original request card" })).not.toBeInTheDocument();
  });
  it("recovers a terminal native attempt while the original Prepare Promise never settles", async () => {
    const api = native();
    api.prepareApplicationReview.mockImplementation(() => new Promise(() => { }));
    api.getApplicationReviewLookup.mockImplementation(async r => ({
      request: r, attempt: "terminal", receipt: receipt("planned", r),
      operation: operation(r, { revision: 4, phase: "stopped", inFlight: false, ownerRetained: false, stopRequested: true, receipt: receipt("planned", r) }),
    }));
    panel(api);
    await chooseAndPrepare();
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    expect(recover()).not.toBeDisabled();
    await userEvent.click(recover());
    const close = await screen.findByRole("button", { name: "Close original request card" });
    expect(close).not.toBeDisabled();
    await userEvent.click(close);
    expect(api.getApplicationReviewLookup).toHaveBeenCalledExactlyOnceWith(sent);
    expect(api.prepareApplicationReview).toHaveBeenCalledOnce();
    expect(screen.queryByRole("article", { name: "Original application review request" })).not.toBeInTheDocument();
  });
  it("does not treat absence as settlement of an original Prepare that may still be queued", async () => {
    const api = native();
    api.prepareApplicationReview.mockImplementation(() => new Promise(() => { }));
    panel(api);
    await chooseAndPrepare();
    await userEvent.click(recover());
    expect(screen.queryByRole("button", { name: "Close original request card" })).not.toBeInTheDocument();
    expect(prepare()).toBeDisabled();
    expect(api.prepareApplicationReview).toHaveBeenCalledOnce();
  });
  it("late original success and finally cannot release a newer exact retry", async () => {
    const api = native();
    let originalReply!: (value: ReviewOperationView) => void;
    let retryReply!: (value: ReviewOperationView) => void;
    api.prepareApplicationReview.mockImplementation(() => new Promise(resolve => { originalReply = resolve; }));
    api.retryApplicationReview.mockImplementation(() => new Promise(resolve => { retryReply = resolve; }));
    api.getApplicationReviewLookup.mockImplementation(async r => ({
      request: r, attempt: "inFlight", receipt: receipt("intent", r),
      operation: operation(r, { revision: 2, phase: "persistencePending", inFlight: false, retryAvailable: true, receipt: receipt("intent", r) }),
    }));
    panel(api);
    await chooseAndPrepare();
    const sent = api.prepareApplicationReview.mock.calls[0][0];
    await userEvent.click(recover());
    const retry = await screen.findByRole("button", { name: "Retry same review save" });
    await userEvent.click(retry);
    await act(async () => originalReply(operation(sent)));
    expect(retry).toBeDisabled();
    // The old idle revision predates this retry; it cannot settle that new IPC.
    await userEvent.click(recover());
    expect(retry).toBeDisabled();
    expect(api.retryApplicationReview).toHaveBeenCalledExactlyOnceWith(sent);
    await act(async () => retryReply(operation(sent, { revision: 3, phase: "saving", receipt: receipt("planned", sent) })));
    expect(screen.queryByRole("button", { name: "Retry same review save" })).not.toBeInTheDocument();
  });
  it("late original failure cannot alter a newly requested review after proven terminal recovery", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.prepareApplicationReview.mockImplementationOnce(() => new Promise((_, no) => { reject = no; }))
      .mockImplementationOnce(async r => operation(r));
    api.getApplicationReviewLookup.mockImplementation(async r => ({
      request: r, attempt: "terminal", receipt: receipt("ready", r),
      operation: operation(r, { revision: 4, phase: "ready", inFlight: false, ownerRetained: false, receipt: receipt("ready", r) }),
    }));
    panel(api);
    await chooseAndPrepare();
    await userEvent.click(recover());
    await userEvent.click(await screen.findByRole("button", { name: "Close original request card" }));
    await userEvent.click(prepare());
    const second = api.prepareApplicationReview.mock.calls[1][0];
    await act(async () => reject(new Error("late old failure")));
    expect(within(original()).queryByRole("alert")).not.toBeInTheDocument();
    expect(within(original()).getByText(/Preparing the review of the original checkout/)).toBeInTheDocument();
    expect(api.prepareApplicationReview.mock.calls[0][0].commandId).not.toBe(second.commandId);
    expect(api.prepareApplicationReview).toHaveBeenCalledTimes(2);
  });
});

describe("saved review discovery and original read recovery", () => {
  it("discovers exact durable requests with no renderer preparation cache", async () => {
    const { api } = panel();
    await openHistory();
    await within(originalRead()).findByRole("alert");
    expect(api.openApplicationReview.mock.calls[0][0].request).toEqual(request);
    expect(api.prepareApplicationReview).not.toHaveBeenCalled();
    expect(api.listApplicationReviews).toHaveBeenCalledExactlyOnceWith({ projectId: request.projectId, cursorToken: null, limit: 16 });
  });
  it("shows incomplete and unreadable history without a resume or Ready control", async () => {
    const api = native();
    const value = history(receipt("planned"));
    value.entries.push({ commandId: null, receipt: null, issue: "malformedKey" });
    value.scannedKeys = 2;
    api.listApplicationReviews.mockResolvedValue(value);
    panel(api);
    await userEvent.click(refresh());
    expect(await screen.findByText(/unverifiable|invalid history key/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /^Inspect saved data/ })).not.toBeDisabled();
    expect(screen.queryByRole("button", { name: /^Open review/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /resume|apply|approve/i })).not.toBeInTheDocument();
  });
  it("discards history completed after navigation and restarts discovery explicitly", async () => {
    const api = native();
    let finish!: (value: ReviewHistoryPage) => void;
    api.listApplicationReviews.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const { ui } = panel(api);
    await userEvent.click(refresh());
    ui.rerender(<IntegrationApplicationReviews api={api} projectId={id(999)} projectRevision={2} candidates={[]} />);
    await act(async () => finish(history()));
    expect(screen.queryByRole("region", { name: "Saved review history" })).not.toBeInTheDocument();
    expect(api.listApplicationReviews).toHaveBeenCalledOnce();
  });
  it("preserves a lost read across navigation and recovers its original readId without rereading", async () => {
    const { api, ui } = panel();
    await openHistory();
    await within(originalRead()).findByRole("alert");
    const sent = api.openApplicationReview.mock.calls[0][0];
    api.getApplicationReviewReadStatus.mockResolvedValue(completed(sent));
    ui.rerender(<IntegrationApplicationReviews api={api} projectId={id(990)} projectRevision={2} candidates={[]} />);
    await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
    expect(await screen.findByRole("region", { name: "Ready review metadata" })).toBeInTheDocument();
    expect(api.getApplicationReviewReadStatus).toHaveBeenCalledExactlyOnceWith(sent);
    expect(api.openApplicationReview).toHaveBeenCalledOnce();
    expect(within(originalRead()).getByText(/another project/)).toBeInTheDocument();
    expect(screen.getByText(/not eligible when this review was opened/)).toBeInTheDocument();
  });
  it("retries an unconfirmed read Stop while preserving sticky local intent", async () => {
    const api = native();
    api.openApplicationReview.mockImplementation(async r => running(r));
    api.getApplicationReviewReadStatus.mockImplementation(async r => running(r));
    api.stopApplicationReviewRead.mockRejectedValueOnce(new Error("Stop not received"))
      .mockImplementationOnce(async r => ({ ...running(r), revision: 2, stopRequested: true }));
    panel(api);
    await openHistory();
    const stop = screen.getByRole("button", { name: "Stop original review read" });
    await userEvent.click(stop);
    await within(originalRead()).findByRole("alert");
    await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
    await waitFor(() => expect(stop).not.toBeDisabled());
    await userEvent.click(stop);
    await waitFor(() => expect(stop).toBeDisabled());
    const sent = api.openApplicationReview.mock.calls[0][0];
    expect(api.stopApplicationReviewRead.mock.calls).toEqual([[sent], [sent]]);
    expect(api.openApplicationReview).toHaveBeenCalledOnce();
  });
  it("keeps an in-flight original read during unmount and prevents a second read", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.openApplicationReview.mockImplementation(() => new Promise((_, no) => { reject = no; }));
    const { ui } = panel(api);
    await openHistory();
    ui.unmount();
    panel(api);
    await userEvent.click(refresh());
    expect(await screen.findByRole("button", { name: `Open review ${request.commandId}` })).toBeDisabled();
    await act(async () => reject(new Error("late original reply")));
    await within(originalRead()).findByRole("alert");
    expect(api.openApplicationReview).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: `Open review ${request.commandId}` })).toBeDisabled();
  });
  it("rejects a result from another read rather than presenting its metadata", async () => {
    const api = native();
    api.openApplicationReview.mockImplementation(async r => ({ ...completed(r), readId: id(999) }));
    panel(api);
    await openHistory();
    await within(originalRead()).findByRole("alert");
    expect(screen.queryByRole("region", { name: "Ready review metadata" })).not.toBeInTheDocument();
    expect(api.getApplicationReviewPage).not.toHaveBeenCalled();
  });
  it("holds fresh preparation while an original candidate creation is retained", async () => {
    const { api, ui } = panel();
    await userEvent.selectOptions(selector(), candidate.record.candidateId);
    ui.rerender(<IntegrationApplicationReviews api={api} projectId={request.projectId} projectRevision={1} candidates={[candidate]} creationRetained />);
    expect(prepare()).toBeDisabled();
    expect(api.prepareApplicationReview).not.toHaveBeenCalled();
  });
  it("recovers a frozen classification after a lost reply without observing twice", async () => {
    const api = native();
    api.openApplicationReview.mockImplementation(async r => completed(r));
    const { ui } = panel(api);
    await openHistory();
    await userEvent.click(await screen.findByRole("button", { name: "Classify current checkout" }));
    await within(originalRead()).findByRole("alert");
    const sent = api.classifyApplicationReview.mock.calls[0][0];
    const frozen = read("classify");
    if (frozen.result?.kind !== "classify") throw new Error("bad synthetic classification");
    frozen.request = sent.request;
    frozen.readId = sent.readId;
    frozen.result.summary.request = sent.request;
    frozen.result.summary.readId = sent.readId;
    api.getApplicationReviewReadStatus.mockResolvedValue(frozen);
    ui.rerender(<IntegrationApplicationReviews api={api} projectId={id(999)} projectRevision={2} candidates={[]} />);
    await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
    expect(await screen.findByRole("region", { name: "Frozen checkout classification" })).toBeInTheDocument();
    expect(api.classifyApplicationReview).toHaveBeenCalledOnce();
    expect(api.getApplicationReviewReadStatus).toHaveBeenCalledExactlyOnceWith({ request: sent.request, readId: sent.readId });
    expect(api.getApplicationReviewClassificationPage).not.toHaveBeenCalled();
    expect(screen.getByText(/Could not establish a comparison: 1/)).toBeInTheDocument();
    expect(screen.getByText(/Matching states do not prove that application effects occurred/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Read first comparison paths" }));
    await within(originalRead()).findByRole("alert");
    expect(screen.getByRole("region", { name: "Frozen checkout classification" })).toBeInTheDocument();
    expect(api.classifyApplicationReview).toHaveBeenCalledOnce();
  });
  it("inspects incomplete missing data without offering Ready metadata", async () => {
    const api = native();
    api.listApplicationReviews.mockResolvedValue(history(receipt("planned")));
    api.inspectApplicationReview.mockImplementation(async r => ({ ...read("inspect"), ...r }));
    panel(api);
    await userEvent.click(refresh());
    await userEvent.click(await screen.findByRole("button", { name: /^Inspect saved data/ }));
    const inspected = await screen.findByRole("region", { name: "Saved review data inspection" });
    expect(within(inspected).getByText(/Complete planned streams were not authenticated/)).toBeInTheDocument();
    expect(within(inspected).getByText(/Missing/)).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "Ready review metadata" })).not.toBeInTheDocument();
    expect(api.openApplicationReview).not.toHaveBeenCalled();
  });
  it("renders the exact native Unix milliseconds outside the Date display range", async () => {
    const api = native();
    api.openApplicationReview.mockImplementation(async r => completed(r));
    api.classifyApplicationReview.mockImplementation(async r => {
      const value = read("classify");
      if (value.result?.kind !== "classify") throw new Error("bad synthetic classification");
      value.request = r.request;
      value.readId = r.readId;
      value.result.summary.request = r.request;
      value.result.summary.readId = r.readId;
      value.result.summary.completedAtUnixMs = Number.MAX_SAFE_INTEGER;
      return value;
    });
    panel(api);
    await openHistory();
    await userEvent.click(await screen.findByRole("button", { name: "Classify current checkout" }));
    const frozen = await screen.findByRole("region", { name: "Frozen checkout classification" });
    expect(within(frozen).getByText(/completed at Unix time 9007199254740991 ms/)).toBeInTheDocument();
    expect(within(frozen).queryByText(/Invalid Date/)).not.toBeInTheDocument();
    expect(api.classifyApplicationReview).toHaveBeenCalledOnce();
  });
  it("recovers a completed native read while the original read Promise never settles", async () => {
    const api = native();
    api.openApplicationReview.mockImplementation(() => new Promise(() => { }));
    api.getApplicationReviewReadStatus.mockImplementation(async r => completed(r));
    panel(api);
    await openHistory();
    const sent = api.openApplicationReview.mock.calls[0][0];
    const recovery = screen.getByRole("button", { name: "Recover original read status" });
    expect(recovery).not.toBeDisabled();
    await userEvent.click(recovery);
    const metadata = await screen.findByRole("region", { name: "Ready review metadata" });
    expect(within(metadata).getByRole("button", { name: "Read first review paths" })).not.toBeDisabled();
    expect(api.getApplicationReviewReadStatus).toHaveBeenCalledExactlyOnceWith(sent);
    expect(api.openApplicationReview).toHaveBeenCalledOnce();
  });
  it("late original read success and finally cannot clear a newer page request", async () => {
    const api = native();
    let originalReply!: (value: ReviewReadView) => void;
    let pageReply!: (value: ReturnType<typeof page>) => void;
    api.openApplicationReview.mockImplementation(() => new Promise(resolve => { originalReply = resolve; }));
    api.getApplicationReviewReadStatus.mockImplementation(async r => completed(r));
    api.getApplicationReviewPage.mockImplementation(() => new Promise(resolve => { pageReply = resolve; }));
    panel(api);
    await openHistory();
    const sent = api.openApplicationReview.mock.calls[0][0];
    await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
    const first = await screen.findByRole("button", { name: "Read first review paths" });
    await userEvent.click(first);
    await act(async () => originalReply(completed(sent)));
    expect(first).toBeDisabled();
    expect(api.getApplicationReviewPage).toHaveBeenCalledOnce();
    await act(async () => pageReply(page()));
    expect(await screen.findByText("Paths 1–1 of 1")).toBeInTheDocument();
  });
  it("late original read rejection preserves independently recovered terminal metadata", async () => {
    const api = native();
    let reject!: (error: Error) => void;
    api.openApplicationReview.mockImplementation(() => new Promise((_, no) => { reject = no; }));
    api.getApplicationReviewReadStatus.mockImplementation(async r => completed(r));
    panel(api);
    await openHistory();
    await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
    await screen.findByRole("region", { name: "Ready review metadata" });
    await act(async () => reject(new Error("late read failure")));
    expect(within(originalRead()).queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByRole("region", { name: "Ready review metadata" })).toBeInTheDocument();
    expect(api.openApplicationReview).toHaveBeenCalledOnce();
  });
});

// Cached pages are data reads. Recovery repeats only the exact page, never the
// original checkout observation or review preparation.
describe("exact cached page recovery", () => {
  type Kind = "open" | "classify";
  function metadataPage(after: number): ReviewPage {
    return {
      ...page(), after, totalChanges: 129,
      changes: Array.from({ length: Math.min(128, 129 - after) }, (_, n) => change(after + n)),
      nextAfter: after === 0 ? 128 : null,
    };
  }
  function comparedPage(after: number): ReviewClassificationPage {
    return {
      ...classificationPage(), after, totalEntries: 129,
      entries: metadataPage(after).changes.map(c => ({ path: c.path, kind: "unknown", target: c.before, retained: null })),
      nextAfter: after === 0 ? 128 : null,
    };
  }
  function enqueuePage(api: ReturnType<typeof native>, kind: Kind) {
    let finish!: (after: number, wrongManifest: boolean) => void;
    let fail!: (error: Error) => void;
    if (kind === "open") {
      api.getApplicationReviewPage.mockImplementationOnce(q => new Promise((resolve, reject) => {
        finish = (after, wrong) => resolve({
          ...metadataPage(after), request: q.request,
          manifestDigest: wrong ? "0".repeat(64) : q.manifestDigest,
        });
        fail = reject;
      }));
    } else {
      api.getApplicationReviewClassificationPage.mockImplementationOnce(q => new Promise((resolve, reject) => {
        finish = (after, wrong) => resolve({
          ...comparedPage(after), request: q.request, readId: q.readId,
          manifestDigest: wrong ? "0".repeat(64) : q.manifestDigest,
        });
        fail = reject;
      }));
    }
    return { resolve: (after: number, wrong = false) => finish(after, wrong), reject: (error: Error) => fail(error) };
  }
  async function startPages(api: ReturnType<typeof native>, kind: Kind) {
    const ready = { ...receipt(), changeCount: 129, beforeImageBytes: 387, beforeXattrBytes: receipt().beforeXattrBytes! * 129 };
    let completedRead: ReviewReadView;
    api.listApplicationReviews.mockResolvedValue(history(ready));
    api.openApplicationReview.mockImplementation(async q => {
      const value = completed(q);
      if (value.result?.kind !== "open") throw new Error("bad synthetic open");
      value.result.summary.receipt = ready;
      completedRead = value;
      return value;
    });
    api.classifyApplicationReview.mockImplementation(async q => {
      const value = read("classify");
      if (value.result?.kind !== "classify") throw new Error("bad synthetic classification");
      value.request = q.request;
      value.readId = q.readId;
      value.result.summary = {
        ...value.result.summary, ...q, totalEntries: 129,
        counts: { ...value.result.summary.counts, unknown: 129 },
      };
      completedRead = value;
      return value;
    });
    api.getApplicationReviewReadStatus.mockImplementation(async () => completedRead);
    const ui = panel(api).ui;
    await openHistory();
    if (kind === "classify") await userEvent.click(await screen.findByRole("button", { name: "Classify current checkout" }));
    const firstName = kind === "open" ? "Read first review paths" : "Read first comparison paths";
    const first = await screen.findByRole("button", { name: firstName });
    await userEvent.click(first);
    const method = kind === "open" ? api.getApplicationReviewPage : api.getApplicationReviewClassificationPage;
    return { ui, first, method };
  }
  for (const kind of ["open", "classify"] as const) {
    it(`recovers the exact ${kind} page across navigation while its original reply never settles`, async () => {
      const api = native();
      enqueuePage(api, kind); // Deliberately never settled.
      const recovery = enqueuePage(api, kind);
      const { ui, first, method } = await startPages(api, kind);
      const sent = method.mock.calls[0][0];
      await userEvent.click(screen.getByRole("button", { name: "Recover original read status" }));
      expect(first).toBeDisabled(); // Terminal read status is not page completion.
      ui.rerender(<IntegrationApplicationReviews api={api} projectId={id(999)} projectRevision={2} candidates={[]} />);
      const retry = screen.getByRole("button", { name: "Retry same saved page" });
      await userEvent.click(retry);
      expect(retry).toBeDisabled();
      await userEvent.click(retry);
      expect(method.mock.calls).toEqual([[sent], [sent]]);
      expect(api.openApplicationReview).toHaveBeenCalledOnce();
      expect(api.classifyApplicationReview).toHaveBeenCalledTimes(kind === "classify" ? 1 : 0);
      await act(async () => recovery.resolve(0));
      expect(await screen.findByText("Paths 1–128 of 129")).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Retry same saved page" })).not.toBeInTheDocument();
      expect(api.prepareApplicationReview).not.toHaveBeenCalled();
    });
    for (const outcome of ["success", "failure"] as const) {
      it(`ignores late original ${kind} page ${outcome} and finally during the next page`, async () => {
        const api = native();
        const originalPage = enqueuePage(api, kind);
        const recoveredPage = enqueuePage(api, kind);
        const nextPage = enqueuePage(api, kind);
        const { method } = await startPages(api, kind);
        await userEvent.click(screen.getByRole("button", { name: "Retry same saved page" }));
        await act(async () => recoveredPage.resolve(0));
        const next = await screen.findByRole("button", { name: kind === "open" ? "Next review paths" : "Next comparison paths" });
        await userEvent.click(next);
        expect(method.mock.calls.map(([q]) => q.after)).toEqual([0, 0, 128]);
        await act(async () => outcome === "success" ? originalPage.resolve(0) : originalPage.reject(new Error("late original page rejection")));
        expect(next).toBeDisabled();
        expect(within(originalRead()).queryByRole("alert")).not.toBeInTheDocument();
        await act(async () => nextPage.resolve(128));
        expect(await screen.findByText("Paths 129–129 of 129")).toBeInTheDocument();
        expect(screen.queryByText("Paths 1–128 of 129")).not.toBeInTheDocument();
        expect(method).toHaveBeenCalledTimes(3);
        expect(api.openApplicationReview).toHaveBeenCalledOnce();
        expect(api.classifyApplicationReview).toHaveBeenCalledTimes(kind === "classify" ? 1 : 0);
      });
      it(`settles from the original ${kind} page and ignores late recovery ${outcome} during the next page`, async () => {
        const api = native();
        const originalPage = enqueuePage(api, kind);
        const recoveryPage = enqueuePage(api, kind);
        const nextPage = enqueuePage(api, kind);
        const { method } = await startPages(api, kind);
        await userEvent.click(screen.getByRole("button", { name: "Retry same saved page" }));
        await act(async () => originalPage.resolve(0));
        expect(screen.queryByRole("button", { name: "Retry same saved page" })).not.toBeInTheDocument();
        const next = await screen.findByRole("button", { name: kind === "open" ? "Next review paths" : "Next comparison paths" });
        await userEvent.click(next);
        await act(async () => outcome === "success" ? recoveryPage.resolve(0) : recoveryPage.reject(new Error("late recovery rejection")));
        expect(next).toBeDisabled();
        expect(within(originalRead()).queryByRole("alert")).not.toBeInTheDocument();
        await act(async () => nextPage.resolve(128));
        expect(await screen.findByText("Paths 129–129 of 129")).toBeInTheDocument();
        expect(method.mock.calls.map(([q]) => q.after)).toEqual([0, 0, 128]);
        expect(api.openApplicationReview).toHaveBeenCalledOnce();
        expect(api.classifyApplicationReview).toHaveBeenCalledTimes(kind === "classify" ? 1 : 0);
      });
    }
    it(`rejects a substituted ${kind} recovery page while retaining the exact unresolved request`, async () => {
      const api = native();
      enqueuePage(api, kind);
      const rejected = enqueuePage(api, kind);
      const wrong = enqueuePage(api, kind);
      const correct = enqueuePage(api, kind);
      const { first, method } = await startPages(api, kind);
      const sent = method.mock.calls[0][0];
      await userEvent.click(screen.getByRole("button", { name: "Retry same saved page" }));
      await act(async () => rejected.reject(new Error("recovery reply lost")));
      await within(originalRead()).findByRole("alert");
      expect(first).toBeDisabled();
      await userEvent.click(screen.getByRole("button", { name: "Retry same saved page" }));
      await act(async () => wrong.resolve(0, true));
      await within(originalRead()).findByRole("alert");
      expect(first).toBeDisabled();
      expect(screen.queryByText("Paths 1–128 of 129")).not.toBeInTheDocument();
      await userEvent.click(screen.getByRole("button", { name: "Retry same saved page" }));
      await act(async () => correct.resolve(0));
      expect(await screen.findByText("Paths 1–128 of 129")).toBeInTheDocument();
      expect(method.mock.calls).toEqual([[sent], [sent], [sent], [sent]]);
      expect(within(originalRead()).queryByRole("alert")).not.toBeInTheDocument();
    });
  }
});

describe("saved review application history entry", () => {
  it("offers explicit history for the exact discovered review without automatic journal reads", async () => {
    const api = { ...native(), readApplicationRunHistory: vi.fn<ApplicationReviewsApi["readApplicationRunHistory"]>().mockImplementation(() => new Promise(() => { })) };
    render(<IntegrationApplicationReviews api={api} projectId={request.projectId} projectRevision={1} candidates={[candidate]} />);
    expect(api.readApplicationRunHistory).not.toHaveBeenCalled(); await userEvent.click(refresh());
    const button = await screen.findByRole("button", { name: `Read application history for review ${request.commandId}` }); expect(api.readApplicationRunHistory).not.toHaveBeenCalled(); await userEvent.click(button);
    expect(api.readApplicationRunHistory.mock.calls[0][0].request).toEqual(request); expect(screen.getByRole("heading", { name: "Application run history" })).toBeInTheDocument(); expect(refresh()).toBeDisabled();
  });
});
