import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { WorkerHistoryItem, WorkerHistoryPage, WorkerHistoryInput, WorkerTurnView } from "@codeswitchos/shared";
import { WorkerHistory } from "./WorkerHistory";

function item(fields: Partial<WorkerHistoryItem> = {}): WorkerHistoryItem {
  return {
    id: "request:job-a", kind: "request", projectId: "project-a", runId: "run-a", actionId: "action-a",
    dispatchId: "dispatch-a", sourceCoreInstance: "old-core", sourceCoreGeneration: 4,
    state: "prepared", request: null, requestCommandId: "prepare-once", review: null, confirmation: null,
    acknowledgmentId: null, acknowledgmentRecorded: false, outcome: null,
    sources: [{ commandId: "source-command", eventId: "source-event", eventSequence: 12, revision: 2, kind: "requestReady" }],
    issue: null, executionAvailable: false, ...fields,
  };
}
function review(): WorkerTurnView {
  return {
    dispatchId: "dispatch-a", projectId: "project-a", teamId: "team-a", runId: "run-a", actionId: "action-a",
    assignmentId: "assignment-a", assignmentGeneration: 2, workspaceId: "workspace-a", title: "Historical input",
    approvedPlanRevision: 7, approvedPlanHash: "plan-hash", contextManifestHash: "manifest-hash",
    contextInputHash: "context-input-hash", nativeSessionId: "native-session-a", provider: "codex",
    accountLabel: "Old account", runtimeVersion: "old-fixture", revision: 1, reviewDigest: "review-digest",
    frameDigest: "frame-digest", inputPreview: "Previously retained input.", inputBytes: 120,
    inputTruncated: false, inputRedacted: true, chargeExposure: "unknown", chargeDisclosure: "Original charge disclosure.",
    expiresAtMs: Date.now() + 60000, phase: "waitingConfirmation", live: false,
    confirmAvailable: false, stopAvailable: false, confirmations: [], stops: [], error: null,
  };
}
function page(items = [item()], nextCursor: string | null = null): WorkerHistoryPage { return { items, nextCursor }; }
const native = () => ({
  transport: "native" as const,
  getWorkerHistory: vi.fn<(input: WorkerHistoryInput) => Promise<WorkerHistoryPage>>().mockResolvedValue(page()),
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}

describe("read-only worker history", () => {
  it("does not call native history in browser preview", () => {
    const api = { ...native(), transport: "browser-preview" as const };
    render(<WorkerHistory api={api} />);
    expect(api.getWorkerHistory).not.toHaveBeenCalled();
    expect(screen.queryByRole("heading", { name: "Saved worker history" })).not.toBeInTheDocument();
  });

  it("reads one bounded page and displays exact original provenance without controls", async () => {
    const api = native(); render(<WorkerHistory api={api} />);
    await screen.findByRole("article", { name: "Saved worker preparation" });
    expect(api.getWorkerHistory).toHaveBeenCalledExactlyOnceWith({ projectId: null, after: null, limit: 16 });
    await userEvent.click(screen.getByText("Saved identities and provenance"));
    expect(screen.getByText("old-core")).toBeVisible();
    expect(screen.getByText("source-event")).toBeVisible();
    expect(screen.getByText("source-command")).toBeVisible();
    expect(screen.queryByRole("button", { name: /run|stop|confirm|prepare/i })).not.toBeInTheDocument();
  });

  it("separates consent intent, acknowledgment and native observations", async () => {
    const api = native();
    api.getWorkerHistory.mockResolvedValue(page([item({ id: "consent:dispatch-a", kind: "confirmation", state: "recordedOutcome",
      confirmation: { dispatchId: "dispatch-a", expectedRevision: 1, reviewDigest: "review-digest", commandId: "consent-once", acknowledgeChargeExposure: true },
      acknowledgmentId: "ack-a", acknowledgmentRecorded: true,
      outcome: { admissionState: "claimed", inputWritten: true, providerAccepted: true, terminalRecorded: true, effects: "unknown" },
    })]));
    render(<WorkerHistory api={api} />);
    await screen.findByText("User consent intent recorded.");
    expect(screen.getByText("Exact one-turn acknowledgment recorded. Delivery and effects remain separate.")).toBeInTheDocument();
    expect(screen.getByText("Input write recorded.")).toBeInTheDocument();
    expect(screen.getByText("Provider acceptance recorded.")).toBeInTheDocument();
    expect(screen.getByText("Native terminal observation recorded.")).toBeInTheDocument();
    expect(screen.getByText(/Effects remain unknown/)).toBeInTheDocument();
  });

  it("does not promote saved consent intent or absent observations to acknowledged delivery", async () => {
    const api = native();
    api.getWorkerHistory.mockResolvedValue(page([item({ kind: "confirmation", state: "incomplete",
      confirmation: { dispatchId: "dispatch-a", expectedRevision: 1, reviewDigest: "review-digest", commandId: "consent-once", acknowledgeChargeExposure: false },
      outcome: { admissionState: null, inputWritten: false, providerAccepted: false, terminalRecorded: false, effects: "unknown" },
    })]));
    render(<WorkerHistory api={api} />);
    await screen.findByText("Admission acknowledgment is not recorded in this history.");
    expect(screen.getByText("No input write is recorded here.")).toBeInTheDocument();
    expect(screen.queryByText("Input write recorded.")).not.toBeInTheDocument();
    expect(screen.queryByText(/Exact one-turn acknowledgment recorded/)).not.toBeInTheDocument();
  });

  it("renders saved review content without trusting embedded live flags", async () => {
    const api = native();
    const poisoned = { ...review(), live: true, confirmAvailable: true, stopAvailable: true } as unknown as NonNullable<WorkerHistoryItem["review"]>;
    api.getWorkerHistory.mockResolvedValue(page([item({ kind: "review", review: poisoned })]));
    render(<WorkerHistory api={api} />);
    const record = await screen.findByRole("article", { name: "Saved turn review" });
    expect(within(record).getByText("Previously retained input.")).toBeInTheDocument();
    expect(within(record).getByText("Original charge disclosure.")).toBeInTheDocument();
    expect(within(record).queryByRole("button")).not.toBeInTheDocument();
    expect(within(record).queryByRole("checkbox")).not.toBeInTheDocument();
  });

  it("keeps request, review and consent rows separate for the same dispatch", async () => {
    const api = native(); api.getWorkerHistory.mockResolvedValue(page([
      item(), item({ id: "review:dispatch-a", kind: "review" }), item({ id: "consent:dispatch-a", kind: "confirmation" }),
    ]));
    render(<WorkerHistory api={api} />);
    await screen.findByRole("article", { name: "Saved worker preparation" });
    expect(screen.getAllByRole("article")).toHaveLength(3);
    expect(screen.getByRole("article", { name: "Saved turn review" })).toBeInTheDocument();
    expect(screen.getByRole("article", { name: "Saved turn consent" })).toBeInTheDocument();
  });

  it("retains orphan/corrupt rows and uses safe fixed issue labels", async () => {
    const api = native(); api.getWorkerHistory.mockResolvedValue(page([
      item({ id: "orphan", projectId: null, runId: null, actionId: null, dispatchId: null, state: "invalidEvidence", issue: "missingEvidence", sources: [] }),
      item({ id: "bad-issue", issue: "private /keychain secret" }),
    ]));
    render(<WorkerHistory api={api} />);
    await screen.findByText("Evidence could not be verified");
    expect(screen.getByText("Required evidence is missing. Its outcome remains unresolved.")).toBeInTheDocument();
    expect(screen.getByText("This saved record needs separate evidence reconciliation.")).toBeInTheDocument();
    expect(screen.queryByText(/keychain secret/)).not.toBeInTheDocument();
    expect(screen.getAllByRole("article")).toHaveLength(2);
  });

  it("replaces the bounded page and can continue through an empty filtered page", async () => {
    const api = native(); api.getWorkerHistory
      .mockResolvedValueOnce(page([item({ id: "first", requestCommandId: "first-command" })], "page-2"))
      .mockResolvedValueOnce(page([], "page-3"))
      .mockResolvedValueOnce(page([item({ id: "third", requestCommandId: "third-command" })]));
    render(<WorkerHistory api={api} projectId="project-a" />);
    await userEvent.click(await screen.findByRole("button", { name: "Next saved records" }));
    await screen.findByText("No saved worker records on this page.");
    expect(screen.queryByText("first-command")).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Next saved records" }));
    await screen.findByText("third-command");
    expect(api.getWorkerHistory.mock.calls.map(([input]) => input)).toEqual([
      { projectId: "project-a", after: null, limit: 16 },
      { projectId: "project-a", after: "page-2", limit: 16 },
      { projectId: "project-a", after: "page-3", limit: 16 },
    ]);
    expect(screen.queryByRole("button", { name: "Next saved records" })).not.toBeInTheDocument();
  });

  it("retains the current page on failure and retries only its exact read cursor", async () => {
    const api = native(); api.getWorkerHistory.mockResolvedValueOnce(page([item()], "next"))
      .mockRejectedValueOnce(new Error("raw native database detail"))
      .mockResolvedValueOnce(page([item({ id: "next-record" })]));
    render(<WorkerHistory api={api} />);
    await userEvent.click(await screen.findByRole("button", { name: "Next saved records" }));
    await screen.findByRole("button", { name: "Retry history page" });
    expect(screen.getByRole("article", { name: "Saved worker preparation" })).toBeInTheDocument();
    expect(screen.queryByText(/raw native/)).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Retry history page" }));
    await waitFor(() => expect(api.getWorkerHistory).toHaveBeenCalledTimes(3));
    expect(api.getWorkerHistory.mock.calls[2][0]).toEqual(api.getWorkerHistory.mock.calls[1][0]);
  });

  it("discards a late page after project change and restarts its cursor", async () => {
    const api = native(); const older = deferred<WorkerHistoryPage>();
    api.getWorkerHistory.mockResolvedValueOnce(page([item()], "old-cursor")).mockReturnValueOnce(older.promise)
      .mockResolvedValueOnce(page([item({ id: "new-project", projectId: "project-b", requestCommandId: "new-project-command" })]));
    const component = render(<WorkerHistory api={api} projectId="project-a" />);
    await userEvent.click(await screen.findByRole("button", { name: "Next saved records" }));
    component.rerender(<WorkerHistory api={api} projectId="project-b" />);
    await screen.findByText("new-project-command");
    await act(async () => { older.resolve(page([item({ id: "late-old", requestCommandId: "late-old-command" })])); });
    expect(screen.queryByText("late-old-command")).not.toBeInTheDocument();
    expect(api.getWorkerHistory.mock.calls[2][0]).toEqual({ projectId: "project-b", after: null, limit: 16 });
  });

  it("ignores a history response after unmount and does not auto-page", async () => {
    const api = native(); const response = deferred<WorkerHistoryPage>(); api.getWorkerHistory.mockReturnValueOnce(response.promise);
    const component = render(<WorkerHistory api={api} />);
    component.unmount();
    await act(async () => { response.resolve(page([item()], "more")); });
    expect(api.getWorkerHistory).toHaveBeenCalledOnce();
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
  });

  it("rejects oversized pages and non-advancing cursors without rendering their records", async () => {
    const api = native(); api.getWorkerHistory.mockResolvedValueOnce(page(Array.from({ length: 17 }, (_, i) => item({ id: `overflow-${i}` }))));
    render(<WorkerHistory api={api} />);
    await screen.findByRole("alert");
    expect(screen.queryByRole("article")).not.toBeInTheDocument();
    api.getWorkerHistory.mockResolvedValueOnce(page([item()], "same"));
    await userEvent.click(screen.getByRole("button", { name: "Refresh saved history" }));
    await screen.findByRole("article");
    api.getWorkerHistory.mockResolvedValueOnce(page([item({ id: "bad-next", requestCommandId: "should-not-render" })], "same"));
    fireEvent.click(screen.getByRole("button", { name: "Next saved records" }));
    await screen.findByRole("alert");
    expect(screen.queryByText("should-not-render")).not.toBeInTheDocument();
  });
});
