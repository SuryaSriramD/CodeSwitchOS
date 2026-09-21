import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { InboxRecipient, PrepareSupervisorRequest, ProductionPlanView, SupervisorDispatchView, SupervisorReviewSelectionPage, SupervisorReviewSelectionRequest, SupervisorTurnView } from "@codeswitchos/shared";
import rawBroker from "./__fixtures__/supervisor-dispatch-broker.json";
import rawRegistry from "./__fixtures__/supervisor-dispatch-registry.json";
import rawSelection from "./__fixtures__/supervisor-review-selection.json";
import { SupervisorDispatch, supervisorExpiry } from "./SupervisorDispatch";
import { validateSupervisorDispatch, validateSupervisorSelectionPage, validateSupervisorTurn } from "./supervisor-dispatch-validation";
import { createDemoApi } from "./demo";

// Synthetic controller interleavings, derived from real DTO shapes. These never
// stand in for qualification or an actual native owner.
const uuid = (n: number) => `20000000-0000-4000-8000-${n.toString().padStart(12, "0")}`;
function setup(status: "draft" | "approved" = "draft") {
  const provenance = { actor: { type: "user" as const }, coreInstance: uuid(30), coreGeneration: 1, redacted: false };
  const view: ProductionPlanView = {
    projectId: uuid(1), executionEligible: false, executionDetail: "Synthetic controller fixture only",
    selection: { revision: 1, projectId: uuid(1), teamId: uuid(2), supervisorId: uuid(3), conversationId: uuid(4), supervisorProvider: "codex", objective: "Fixture objective", redacted: false, slots: [], registrationDigest: "e".repeat(64) },
    team: {
      revision: 5, projectId: uuid(1), teamId: uuid(2), supervisorId: uuid(3), conversationId: uuid(4), supervisorProvider: "codex", supervisorGeneration: 1, objectiveRevision: 2, objective: "Fixture objective", draftRevision: 3, status,
      draft: null, assignmentHistory: {}, lastChange: provenance,
      approved: status === "approved" ? { revision: 1, contentHash: "d".repeat(64), assignments: [], approvedBy: provenance } : null,
    },
  };
  const api = {
    ...createDemoApi(), transport: "native" as const,
    prepareSupervisorTurn: vi.fn().mockImplementation(async (request: PrepareSupervisorRequest) => dispatch(request)),
    getSupervisorRequests: vi.fn().mockResolvedValue([]), getSupervisorTurns: vi.fn().mockResolvedValue([]),
    stopSupervisorRequest: vi.fn(), confirmSupervisorTurn: vi.fn(), getSupervisorReviewSelection: vi.fn(),
  };
  const recipient: InboxRecipient = { projectId: uuid(1), teamId: uuid(2), agentId: uuid(3), conversationId: uuid(4), generation: 1, approvedPlanRevision: 1, approvedPlanHash: "d".repeat(64), role: "supervisor", assignmentId: null, parentAgentId: null, parentGeneration: null };
  return { api, view, recipient };
}
function dispatch(request: PrepareSupervisorRequest, phase: SupervisorDispatchView["phase"] = "preparing"): SupervisorDispatchView {
  return { request, requestId: uuid(10), phase, stopRequested: false, live: true, error: null };
}
function waiting(request: PrepareSupervisorRequest): SupervisorTurnView {
  return {
    ...validateSupervisorTurn(rawRegistry.turnWaiting), expiresAtMs: Number.MAX_SAFE_INTEGER,
    request: { ...rawRegistry.turnWaiting.request, requestId: uuid(10), projectId: request.selection.expectedProjectId, teamId: request.selection.expectedTeamId, supervisorId: uuid(3), purpose: request.purpose, executionAvailable: false }
  };
}
function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (reason: Error) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function triggerPage(request: SupervisorReviewSelectionRequest, recipient: InboxRecipient): SupervisorReviewSelectionPage {
  return { request, recipient, triggerProgress: { revision: 1, scannedThrough: 2, observedQueueBound: 2, triggerCount: 1, hasMore: false }, decisionProgress: { revision: 0, decidedThrough: 0, observedQueueBound: 0, hasMore: false }, entries: [{ triggerId: "exact-trigger", ordinal: 1, sourceTeamRevision: 5, sourceCoreInstance: uuid(20), sourceCoreGeneration: 1, recordedAt: "2026-09-17T00:00:00Z", evidence: [{ sequence: 2, updateId: "exact-update", source: { projectionKey: "source.v1", commandId: "source-command", revision: 1, eventId: uuid(21), eventSequence: 1, eventKind: "requestFailed", recordedAt: "2026-09-17T00:00:00Z", eventDigest: "a".repeat(64), projectionDigest: "b".repeat(64) }, reason: "runtimeBlockerObserved" }], unresolvedSequences: [2], latestAttempt: null }], nextCursor: null, coverage: "Synthetic controller fixture; runtime evidence only.", readOnly: true, executionAvailable: false };
}
async function prepareAndReadTurn(f: ReturnType<typeof setup>, change: Partial<SupervisorTurnView> = {}) {
  const user = userEvent.setup();
  render(<SupervisorDispatch api={f.api} view={f.view} projectId={f.view.projectId} />);
  await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
  await waitFor(() => expect(f.api.prepareSupervisorTurn).toHaveBeenCalledTimes(1));
  const request = f.api.prepareSupervisorTurn.mock.calls[0][0] as PrepareSupervisorRequest;
  const turn = { ...waiting(request), ...change };
  f.api.getSupervisorRequests.mockResolvedValue([dispatch(request)]);
  f.api.getSupervisorTurns.mockResolvedValue([turn]);
  await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
  await screen.findByLabelText("I reviewed this exact supervisor input and its digests.");
  return { user, request, turn };
}
afterEach(cleanup);

describe("explicit supervisor request controller", () => {
  it("does no automatic model or metadata calls on mount", () => {
    const f = setup(); render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    expect(f.api.prepareSupervisorTurn).not.toHaveBeenCalled();
    expect(f.api.getSupervisorReviewSelection).not.toHaveBeenCalled();
    expect(f.api.getSupervisorTurns).not.toHaveBeenCalled();
    expect(screen.getByText(/objective revision 2, draft revision 3/)).toBeInTheDocument();
  });
  it("browser preview exposes no executable controls or fabricated statuses", () => {
    const f = setup(); render(<SupervisorDispatch api={{ ...f.api, transport: "browser-preview" }} projectId={f.view.projectId} view={f.view} />);
    expect(screen.getByText(/unavailable in browser preview/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Prepare planning request" })).not.toBeInTheDocument();
  });
  it("freezes current planning revisions and keeps blocked eligibility truthful", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.prepareSupervisorTurn.mockImplementation(async request => validateSupervisorDispatch({ ...rawBroker.blocked, request, requestId: uuid(10) }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    expect(request.selection).toEqual({ expectedProjectId: uuid(1), expectedTeamId: uuid(2), expectedSelectionRevision: 1 });
    expect(request.purpose).toEqual({ type: "planning", expectedObjectiveRevision: 2, expectedDraftRevision: 3 });
    await screen.findByText(/No turn was started/);
    expect(screen.queryByRole("button", { name: "Confirm exact supervisor input" })).not.toBeInTheDocument();
  });
  it("retries an unavailable prepare with the same complete request", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.prepareSupervisorTurn.mockRejectedValueOnce(new Error("lost"));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    await screen.findByRole("alert");
    await user.click(screen.getByRole("button", { name: "Retry same request" }));
    expect(f.api.prepareSupervisorTurn.mock.calls[1][0]).toEqual(f.api.prepareSupervisorTurn.mock.calls[0][0]);
    expect(screen.getByRole("button", { name: "Prepare planning request" })).toBeDisabled();
  });
  it("recovers a never-settling prepare without waiting for the original IPC", async () => {
    const f = setup(), user = userEvent.setup(), pending = deferred<SupervisorDispatchView>();
    f.api.prepareSupervisorTurn.mockReturnValueOnce(pending.promise);
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.getSupervisorRequests.mockResolvedValue([dispatch(request, "retained")]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("heading", { name: /Original request retained/ });
    await act(async () => pending.reject(new Error("late unavailable")));
    expect(screen.queryByText(/reply was unavailable/)).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Retry same request" })).not.toBeInTheDocument();
  });
  it("late earlier prepare cannot regress recovered phase or sticky Stop", async () => {
    const f = setup(), user = userEvent.setup(), pending = deferred<SupervisorDispatchView>();
    f.api.prepareSupervisorTurn.mockReturnValueOnce(pending.promise);
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.getSupervisorRequests.mockResolvedValue([{ ...dispatch(request, "reconciliationRequired"), stopRequested: true }]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("button", { name: "Stop requested" });
    await act(async () => pending.resolve(dispatch(request, "queued")));
    expect(screen.getByRole("heading", { name: /Recovery needed/ })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop requested" })).toBeDisabled();
  });
  it("absence from status never settles or discards an unresolved original", async () => {
    const f = setup(), user = userEvent.setup(); f.api.prepareSupervisorTurn.mockReturnValue(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    expect(await screen.findByRole("button", { name: "Retry same request" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Prepare planning request" })).toBeDisabled();
  });
  it("Stop remains independent and can retry after an unavailable reply", async () => {
    const f = setup(), user = userEvent.setup(); f.api.prepareSupervisorTurn.mockReturnValue(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.stopSupervisorRequest.mockRejectedValueOnce(new Error("unregistered yet")).mockResolvedValue({ ...dispatch(request), stopRequested: true });
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    await screen.findByRole("button", { name: "Retry original Stop" });
    await user.click(screen.getByRole("button", { name: "Retry original Stop" }));
    await screen.findByRole("button", { name: "Stop requested" });
    expect(f.api.stopSupervisorRequest.mock.calls).toEqual([[request.commandId], [request.commandId]]);
  });
  it("keeps the original command and Stop target across navigation and remount", async () => {
    const f = setup(), user = userEvent.setup();
    const rendered = render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    rendered.unmount();
    render(<SupervisorDispatch api={f.api} projectId={uuid(99)} view={null} />);
    expect(screen.getByText(/belongs to another project/)).toBeInTheDocument();
    f.api.stopSupervisorRequest.mockResolvedValue({ ...dispatch(request), stopRequested: true });
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    expect(f.api.stopSupervisorRequest).toHaveBeenCalledWith(request.commandId);
  });
  it("retains Stop intent without retrying preparation after an unavailable Stop", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.prepareSupervisorTurn.mockReturnValue(new Promise(() => { }));
    f.api.stopSupervisorRequest.mockRejectedValue(new Error("not registered yet"));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    await screen.findByRole("button", { name: "Retry original Stop" });
    expect(screen.getByRole("button", { name: "Retry same request" })).toBeDisabled();
    expect(f.api.prepareSupervisorTurn).toHaveBeenCalledTimes(1);
  });
  it("late Stop failure cannot replace a separately recovered Stop acknowledgment", async () => {
    const f = setup(), user = userEvent.setup(), pending = deferred<SupervisorDispatchView>();
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.stopSupervisorRequest.mockReturnValue(pending.promise);
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    f.api.getSupervisorRequests.mockResolvedValue([{ ...dispatch(request), stopRequested: true }]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("button", { name: "Stop requested" });
    await act(async () => pending.reject(new Error("late Stop error")));
    expect(screen.queryByText(/Stop reply unavailable/)).not.toBeInTheDocument();
  });
  it("retries the same original Stop while its first reply never settles", async () => {
    const f = setup(), user = userEvent.setup(), pending = deferred<SupervisorDispatchView>();
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.stopSupervisorRequest.mockReturnValueOnce(pending.promise).mockResolvedValue({ ...dispatch(request, "reconciliationRequired"), stopRequested: true });
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    await user.click(screen.getByRole("button", { name: "Retry original Stop" }));
    await screen.findByRole("button", { name: "Stop requested" });
    expect(f.api.stopSupervisorRequest.mock.calls).toEqual([[request.commandId], [request.commandId]]);
    await act(async () => pending.reject(new Error("late failure")));
    expect(screen.queryByText(/Stop reply unavailable/)).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop requested" })).toBeDisabled();
  });
  it("bounds concurrent Stop retries and status acknowledgment retires both waiting slots", async () => {
    const f = setup(), user = userEvent.setup();
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.stopSupervisorRequest.mockReturnValue(new Promise(() => { }));
    await user.click(screen.getByRole("button", { name: "Stop original request" }));
    await user.click(screen.getByRole("button", { name: "Retry original Stop" }));
    expect(screen.getByRole("button", { name: "Retry original Stop" })).toBeDisabled();
    expect(f.api.stopSupervisorRequest).toHaveBeenCalledTimes(2);
    f.api.getSupervisorRequests.mockResolvedValue([{ ...dispatch(request), stopRequested: true }]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    expect(await screen.findByRole("button", { name: "Stop requested" })).toBeDisabled();
  });
  it("approved plans offer explicit review selection instead of a planning request", () => {
    const f = setup("approved");
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    expect(screen.getByRole("button", { name: "Prepare planning request" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Load review triggers" })).toBeEnabled();
  });
  it("labels a redacted native preview while retaining the original digest facts", async () => {
    const f = setup();
    const { turn } = await prepareAndReadTurn(f, { inputPreview: "[redacted]", inputRedacted: true });
    expect(screen.getByText(/displayed input is redacted/)).toBeInTheDocument();
    expect(screen.getByLabelText("Supervisor input preview")).toHaveTextContent("[redacted]");
    expect(screen.getByText(turn.reviewDigest)).toBeInTheDocument();
  });
  it("requires exact input review and separate unknown-charge acknowledgment", async () => {
    const f = setup(), { user, request, turn } = await prepareAndReadTurn(f);
    const button = screen.getByRole("button", { name: "Confirm exact supervisor input" });
    expect(button).toBeDisabled();
    await user.click(screen.getByLabelText("I reviewed this exact supervisor input and its digests."));
    expect(button).toBeDisabled();
    await user.click(screen.getByLabelText("I acknowledge that charge exposure is unknown for this turn."));
    f.api.confirmSupervisorTurn.mockImplementation(async input => ({ ...turn, phase: "confirming", confirmAvailable: false, confirmation: input }));
    await user.click(button);
    const input = f.api.confirmSupervisorTurn.mock.calls[0][0];
    expect(input).toMatchObject({ requestId: uuid(10), reviewDigest: turn.reviewDigest, acknowledgeChargeExposure: true });
    expect(f.api.prepareSupervisorTurn).toHaveBeenCalledWith(request);
    expect(f.api.confirmSupervisorTurn).toHaveBeenCalledTimes(1);
  });
  it("recovers unresolved confirmation and rejects late error/finally regression", async () => {
    const f = setup(), { user, turn } = await prepareAndReadTurn(f), pending = deferred<SupervisorTurnView>();
    f.api.confirmSupervisorTurn.mockReturnValue(pending.promise);
    await user.click(screen.getByLabelText("I reviewed this exact supervisor input and its digests."));
    await user.click(screen.getByLabelText("I acknowledge that charge exposure is unknown for this turn."));
    await user.click(screen.getByRole("button", { name: "Confirm exact supervisor input" }));
    const input = f.api.confirmSupervisorTurn.mock.calls[0][0];
    f.api.getSupervisorTurns.mockResolvedValue([{ ...turn, phase: "running", confirmAvailable: false, confirmation: input, confirmationAcknowledged: true }]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByText(/Durable acknowledgment recorded/);
    await act(async () => pending.reject(new Error("late")));
    expect(screen.queryByRole("button", { name: "Retry same confirmation" })).not.toBeInTheDocument();
    expect(screen.queryByText(/reply was unavailable/)).not.toBeInTheDocument();
  });
  it("retries only the original confirmation after unavailable reply", async () => {
    const f = setup(), { user, turn } = await prepareAndReadTurn(f);
    f.api.confirmSupervisorTurn.mockRejectedValueOnce(new Error("lost")).mockImplementation(async input => ({ ...turn, phase: "confirming", confirmAvailable: false, confirmation: input }));
    await user.click(screen.getByLabelText("I reviewed this exact supervisor input and its digests."));
    await user.click(screen.getByLabelText("I acknowledge that charge exposure is unknown for this turn."));
    await user.click(screen.getByRole("button", { name: "Confirm exact supervisor input" }));
    await user.click(await screen.findByRole("button", { name: "Retry same confirmation" }));
    expect(f.api.confirmSupervisorTurn.mock.calls[1][0]).toEqual(f.api.confirmSupervisorTurn.mock.calls[0][0]);
  });
  it("does not enable confirmation for an unmatched turn returned without its original request", async () => {
    const f = setup(), user = userEvent.setup(); f.api.getSupervisorTurns.mockResolvedValue([rawRegistry.turnWaiting]);
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByText("Original request correlation unavailable");
    expect(screen.queryByRole("button", { name: "Confirm exact supervisor input" })).not.toBeInTheDocument();
  });
  it("renders redaction and unrepresentable timestamp without reconstructing omitted input", async () => {
    const f = setup(), { user, turn } = await prepareAndReadTurn(f);
    expect(supervisorExpiry(Number.MAX_SAFE_INTEGER)).toBe(`${Number.MAX_SAFE_INTEGER} Unix milliseconds`);
    expect(screen.getByText(/9007199254740991 Unix milliseconds/)).toBeInTheDocument();
    // A changed immutable preview must be refused, not silently substituted.
    f.api.getSupervisorTurns.mockResolvedValue([{ ...turn, inputRedacted: true, inputPreview: "[redacted]" }]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(/could not be verified/);
    expect(screen.getByLabelText("Supervisor input preview")).toHaveTextContent(turn.inputPreview);
  });
  it("a separate bounded status retry can recover while the first status read never returns", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.getSupervisorRequests.mockReturnValueOnce(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await user.click(screen.getByRole("button", { name: "Retry status read" }));
    await screen.findByText(/No retained supervisor requests/);
    expect(screen.getByRole("button", { name: "Recover supervisor status" })).toBeEnabled();
    expect(f.api.getSupervisorRequests).toHaveBeenCalledTimes(2);
  });
  it("accepts request status immediately while turn status never settles", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.prepareSupervisorTurn.mockReturnValue(new Promise(() => { }));
    f.api.getSupervisorTurns.mockReturnValue(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.getSupervisorRequests.mockResolvedValue([dispatch(request, "retained")]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("heading", { name: /Original request retained/ });
    expect(screen.queryByRole("button", { name: "Retry same request" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Retry status read" })).toBeEnabled();
  });
  it("accepts turn status immediately while request status never settles", async () => {
    const f = setup(), user = userEvent.setup();
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    f.api.getSupervisorRequests.mockReturnValue(new Promise(() => { }));
    f.api.getSupervisorTurns.mockResolvedValue([waiting(request)]);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("button", { name: "Confirm exact supervisor input" });
    expect(screen.getByRole("button", { name: "Retry status read" })).toBeEnabled();
  });
  it.each(["requests", "turns"])("refreshes changed healthy %s status even while the other endpoint stays unresolved", async healthy => {
    const f = setup(), user = userEvent.setup();
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Prepare planning request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    const turn = waiting(request);
    if (healthy === "requests") {
      f.api.getSupervisorRequests.mockResolvedValue([dispatch(request)]);
      f.api.getSupervisorTurns.mockReturnValue(new Promise(() => { }));
    } else {
      f.api.getSupervisorRequests.mockReturnValue(new Promise(() => { }));
      f.api.getSupervisorTurns.mockResolvedValue([turn]);
    }
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await waitFor(() => expect(healthy === "requests" ? f.api.getSupervisorRequests : f.api.getSupervisorTurns).toHaveBeenCalledTimes(1));
    if (healthy === "requests") f.api.getSupervisorRequests.mockResolvedValue([{ ...dispatch(request), stopRequested: true }]);
    else f.api.getSupervisorTurns.mockResolvedValue([{ ...turn, phase: "reconciliationRequired", stopRequested: true, confirmAvailable: false }]);
    await user.click(screen.getByRole("button", { name: "Retry status read" }));
    expect(await screen.findByRole("button", { name: "Stop requested" })).toBeDisabled();
    expect(healthy === "requests" ? f.api.getSupervisorRequests : f.api.getSupervisorTurns).toHaveBeenCalledTimes(2);
    // The unavailable endpoint has exhausted its two waiting slots. The healthy
    // endpoint remains explicitly refreshable without another unavailable call.
    await user.click(screen.getByRole("button", { name: "Retry status read" }));
    await waitFor(() => expect(healthy === "requests" ? f.api.getSupervisorRequests : f.api.getSupervisorTurns).toHaveBeenCalledTimes(3));
    expect(healthy === "requests" ? f.api.getSupervisorTurns : f.api.getSupervisorRequests).toHaveBeenCalledTimes(2);
  });
  it("loads exact authenticated triggers with no default choice or automatic prepare", async () => {
    const f = setup("approved"), user = userEvent.setup();
    f.api.getSupervisorReviewSelection.mockImplementation(async request => triggerPage(request, f.recipient));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    const select = await screen.findByRole("combobox", { name: "Review trigger" });
    expect(select).toHaveValue("");
    expect(screen.getByRole("button", { name: "Prepare selected review request" })).toBeDisabled();
    await user.selectOptions(select, "exact-trigger");
    await user.click(screen.getByRole("button", { name: "Prepare selected review request" }));
    expect(f.api.prepareSupervisorTurn.mock.calls[0][0].purpose).toEqual({ type: "review", triggerId: "exact-trigger", expectedDecisionRevision: 0 });
  });
  it("requires an explicit choice and prepare for exact observed dependency trigger pins", async () => {
    const f = setup("approved"), user = userEvent.setup();
    f.api.getSupervisorReviewSelection.mockImplementation(async request => {
      const page = triggerPage(request, f.recipient);
      page.entries[0].evidence[0].reason = "requiredInputWithdrawnObserved";
      page.entries[0].evidence[0].source.eventKind = "artifactDependencyChanged";
      page.triggerProgress.hasMore = true; // Legacy backfill may remain at the current fresh bound.
      return page;
    });
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    const select = await screen.findByRole("combobox", { name: "Review trigger" });
    expect(select).toHaveValue(""); expect(f.api.prepareSupervisorTurn).not.toHaveBeenCalled();
    await user.selectOptions(select, "exact-trigger");
    expect(f.api.prepareSupervisorTurn).not.toHaveBeenCalled();
    expect(f.api.confirmSupervisorTurn).not.toHaveBeenCalled();
    await user.click(screen.getByRole("button", { name: "Prepare selected review request" }));
    const request = f.api.prepareSupervisorTurn.mock.calls[0][0];
    expect(request.purpose).toEqual({ type: "review", triggerId: "exact-trigger", expectedDecisionRevision: 0 });
    expect(request.selection).toEqual({ expectedProjectId: uuid(1), expectedTeamId: uuid(2), expectedSelectionRevision: 1 });
    expect(Object.keys(request).sort()).toEqual(["commandId", "expectedTeamRevision", "purpose", "selection"]);
    expect(f.api.confirmSupervisorTurn).not.toHaveBeenCalled();
  });
  it("late trigger list after project navigation cannot retarget review preparation", async () => {
    const f = setup("approved"), user = userEvent.setup(), pending = deferred<SupervisorReviewSelectionPage>();
    f.api.getSupervisorReviewSelection.mockReturnValue(pending.promise);
    const rendered = render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    const request = f.api.getSupervisorReviewSelection.mock.calls[0][0];
    rendered.rerender(<SupervisorDispatch api={f.api} projectId={uuid(99)} view={null} />);
    await act(async () => pending.resolve(triggerPage(request, f.recipient)));
    expect(screen.queryByRole("combobox", { name: "Review trigger" })).not.toBeInTheDocument();
    expect(f.api.prepareSupervisorTurn).not.toHaveBeenCalled();
  });
  it("recovers a never-settling trigger read with its exact original selection and cursor", async () => {
    const f = setup("approved"), user = userEvent.setup();
    f.api.getSupervisorReviewSelection.mockReturnValueOnce(new Promise(() => { })).mockImplementation(async request => triggerPage(request, f.recipient));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    await user.click(screen.getByRole("button", { name: "Retry original trigger read" }));
    await screen.findByRole("combobox", { name: "Review trigger" });
    expect(f.api.getSupervisorReviewSelection.mock.calls[1][0]).toEqual(f.api.getSupervisorReviewSelection.mock.calls[0][0]);
    expect(screen.getByRole("button", { name: "Load review triggers" })).toBeEnabled();
  });
  it("rejected trigger recovery cannot release an unresolved original read", async () => {
    const f = setup("approved"), user = userEvent.setup();
    f.api.getSupervisorReviewSelection.mockReturnValueOnce(new Promise(() => { })).mockRejectedValueOnce(new Error("unavailable"));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    await user.click(screen.getByRole("button", { name: "Retry original trigger read" }));
    await screen.findByRole("alert");
    expect(screen.getByRole("button", { name: "Load review triggers" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Retry original trigger read" })).toBeEnabled();
  });
  it.each(["original", "recovery"])("the valid %s trigger reply retires both lanes and late failure cannot clear a newer read", async winner => {
    const f = setup("approved"), user = userEvent.setup();
    const first = deferred<SupervisorReviewSelectionPage>(), retry = deferred<SupervisorReviewSelectionPage>();
    f.api.getSupervisorReviewSelection.mockReturnValueOnce(first.promise).mockReturnValueOnce(retry.promise).mockReturnValue(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    await user.click(screen.getByRole("button", { name: "Retry original trigger read" }));
    const request = f.api.getSupervisorReviewSelection.mock.calls[0][0];
    await act(async () => (winner === "original" ? first : retry).resolve(triggerPage(request, f.recipient)));
    await screen.findByRole("combobox", { name: "Review trigger" });
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    await act(async () => (winner === "original" ? retry : first).reject(new Error("late failure")));
    expect(screen.getByRole("button", { name: "Load review triggers" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Retry original trigger read" })).toBeEnabled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
  it("does not offer already-decided evidence as a new review selection", async () => {
    const f = setup("approved"), user = userEvent.setup();
    f.api.getSupervisorReviewSelection.mockImplementation(async request => {
      const page = triggerPage(request, f.recipient); page.entries[0].unresolvedSequences = []; return page;
    });
    render(<SupervisorDispatch api={f.api} projectId={f.view.projectId} view={f.view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    const select = await screen.findByRole("combobox", { name: "Review trigger" });
    expect(within(select).getByRole("option", { name: /0 unresolved/ })).toBeDisabled();
  });
  it("strict trigger pages reject wrong recipient, decision pin and forged unresolved evidence", () => {
    const f = setup();
    const request: SupervisorReviewSelectionRequest = { selection: { expectedProjectId: uuid(1), expectedTeamId: uuid(2), expectedSelectionRevision: 1 }, expectedTeamRevision: 5, cursor: null, limit: 16 };
    const page = triggerPage(request, f.recipient);
    expect(validateSupervisorSelectionPage(page, request, f.recipient).entries).toHaveLength(1);
    expect(() => validateSupervisorSelectionPage({ ...page, recipient: { ...page.recipient, generation: 2 } }, request, f.recipient)).toThrow();
    const extra = structuredClone(page); extra.entries[0].unresolvedSequences = [99];
    expect(() => validateSupervisorSelectionPage(extra, request, f.recipient)).toThrow();
    const mismatch = structuredClone(page); mismatch.request.expectedTeamRevision = 6;
    expect(() => validateSupervisorSelectionPage(mismatch, request, f.recipient)).toThrow();
  });
  it("renders unchanged actual empty-registration broker history as blocked across project navigation", async () => {
    const f = setup(), user = userEvent.setup();
    f.api.getSupervisorRequests.mockResolvedValue(rawBroker.requests);
    f.api.getSupervisorTurns.mockResolvedValue(rawBroker.turns);
    render(<SupervisorDispatch api={f.api} projectId={null} view={null} />);
    await user.click(screen.getByRole("button", { name: "Recover supervisor status" }));
    await screen.findByRole("heading", { name: /Blocked by runtime eligibility/ });
    expect(screen.getByText(rawBroker.prepareRequest.commandId)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop requested" })).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Confirm exact supervisor input" })).not.toBeInTheDocument();
    expect(f.api.prepareSupervisorTurn).not.toHaveBeenCalled();
  });
  it("renders the actual encrypted selection page and sends only its explicitly chosen trigger pins", async () => {
    const f = setup("approved"), user = userEvent.setup();
    const view = rawSelection.plan as ProductionPlanView;
    f.api.getSupervisorReviewSelection.mockResolvedValue(rawSelection.page);
    f.api.prepareSupervisorTurn.mockReturnValue(new Promise(() => { }));
    render(<SupervisorDispatch api={f.api} projectId={view.projectId} view={view} />);
    await user.click(screen.getByRole("button", { name: "Load review triggers" }));
    const selector = await screen.findByRole("combobox", { name: "Review trigger" });
    expect(selector).toHaveValue("");
    expect(f.api.getSupervisorReviewSelection).toHaveBeenCalledWith(rawSelection.request);
    await user.selectOptions(selector, rawSelection.page.entries[0].triggerId);
    await user.click(screen.getByRole("button", { name: "Prepare selected review request" }));
    expect(f.api.prepareSupervisorTurn.mock.calls[0][0]).toMatchObject({ selection: rawSelection.request.selection, expectedTeamRevision: rawSelection.request.expectedTeamRevision, purpose: { type: "review", triggerId: rawSelection.page.entries[0].triggerId, expectedDecisionRevision: rawSelection.page.decisionProgress.revision } });
    expect(f.api.confirmSupervisorTurn).not.toHaveBeenCalled();
  });
});
