import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { LearningReviewApi, ReviewJob, ReviewMetadataRequest, ReviewMetadataResult, ReviewMetadataView, ReviewQueue } from "@codeswitchos/shared";
import { LearningReviewQueue } from "./LearningReviewQueue";
import { createLearningReviewApi } from "./learning-review-api";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
import { ReviewOwner, reviewOwner, validateReviewView } from "./learning-review-owner";
const project: LearningProject = { id: "11111111-1111-4111-8111-111111111111", revision: 1, name: "Original project" };
const other: LearningProject = { id: "22222222-2222-4222-8222-222222222222", revision: 2, name: "Other project" };
const publication = "33333333-3333-4333-8333-333333333333";
const original = "44444444-4444-8444-8444-444444444444";
function pending(r: ReviewMetadataRequest): ReviewMetadataView {
  return { requestId: r.requestId, project: r.operation.kind === "settings" ? r.operation.request.scope.expectedProjectId : r.operation.request.project, stopped: false, returned: false, joined: false, recoveryRequired: false, result: null, error: null, publication: null };
}
function page(): ReviewQueue { return { project: project.id, settings: { format: 1, project: project.id, revision: 1, enabled: false, originalRequest: null }, jobs: [], after: 0, upperBound: 0, hasMore: false, quotaRemaining: 3, executionAvailable: false, omissions: ["Restricted reviewer qualification pending."] }; }
function done(r: ReviewMetadataRequest, result: ReviewMetadataResult = { kind: "history", value: page() }): ReviewMetadataView { return { ...pending(r), returned: true, joined: true, result, publication }; }
function job(): ReviewJob { return { format: 1, original, project: project.id, revision: 1, sequence: 0, lifecycleGeneration: 0, settingsRevision: 2, queuedAtMs: 1, evidenceDigest: "a".repeat(64), evidence: { pin: { kind: "ordinaryChat", conversationId: original, commandId: original, eventId: original }, sourceDigest: "b".repeat(64), redactedDigest: "c".repeat(64), redactedContext: "Recorded provider claim; no native verification.", omissions: ["Raw transcript unavailable."] }, phase: "queued", attempts: 0, deadlineSeconds: 120, executionAvailable: false }; }
function deferred<T>() { let resolve!: (v: T) => void, reject!: (e: Error) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
function fixture() {
  const api: LearningReviewApi & { transport: "native" } = { transport: "native", submitLearningReviewMetadata: vi.fn(async r => pending(r)), getLearningReviewMetadataStatus: vi.fn(), listLearningReviewMetadata: vi.fn(async () => []), stopLearningReviewMetadata: vi.fn(async () => {}), acknowledgeLearningReviewMetadata: vi.fn(async () => {}) };
  return api as LearningApiOwner & LearningReviewApi;
}
async function idle(owner: ReviewOwner) { await waitFor(() => expect(owner.task?.submitting).toBe(false)); }
describe("retained learning review controls", () => {
  it("stays disabled in browser preview and does not create an inference request", () => {
    const api = fixture(); api.transport = "browser-preview";
    render(<LearningReviewQueue api={api} project={project}/>);
    expect(screen.getByRole("button", { name: "Load review queue" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Enable automatic reviews" })).toBeDisabled();
    expect(api.submitLearningReviewMetadata).not.toHaveBeenCalled();
    expect(screen.getByText(/Automatic inference is unavailable/)).toBeInTheDocument();
  });
  it("retains the same request through a lost reply and keeps Stop independent", async () => {
    const api = fixture(), wait = deferred<ReviewMetadataView>(), owner = new ReviewOwner(api);
    vi.mocked(api.submitLearningReviewMetadata).mockReturnValueOnce(wait.promise);
    owner.history(project);
    const request = structuredClone(owner.task!.request);
    owner.stop();
    expect(api.stopLearningReviewMetadata).toHaveBeenCalledWith(request.requestId);
    expect(owner.canStart).toBe(false);
    owner.history(other);
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
    wait.reject(new Error("lost reply")); await idle(owner);
    owner.recoverOriginal(); await idle(owner);
    expect(api.submitLearningReviewMetadata).toHaveBeenLastCalledWith(request);
    expect(owner.task?.request).toEqual(request);
    expect(owner.canStart).toBe(false);
  });
  it("uses exact original status and acknowledgment after join, ignoring an older pending reply", async () => {
    const api = fixture(), wait = deferred<ReviewMetadataView>(), owner = new ReviewOwner(api);
    vi.mocked(api.submitLearningReviewMetadata).mockReturnValueOnce(wait.promise);
    owner.history(project);
    const request = owner.task!.request;
    vi.mocked(api.getLearningReviewMetadataStatus).mockResolvedValue(done(request));
    owner.inspect();
    await waitFor(() => expect(owner.task?.view?.joined).toBe(true));
    expect(api.getLearningReviewMetadataStatus).toHaveBeenCalledWith(request.requestId);
    wait.resolve(pending(request)); await idle(owner);
    expect(owner.task?.view?.joined).toBe(true);
    owner.close();
    await waitFor(() => expect(owner.canStart).toBe(true));
    expect(api.acknowledgeLearningReviewMetadata).toHaveBeenCalledWith(request.requestId, publication);
    expect(owner.page?.value.settings?.enabled).toBe(false);
  });
  it("refuses foreign project, changed publication and premature result replies", async () => {
    const api = fixture(), owner = new ReviewOwner(api), ack = deferred<void>();
    vi.mocked(api.acknowledgeLearningReviewMetadata).mockReturnValue(ack.promise);
    owner.history(project); await idle(owner);
    await waitFor(() => expect(owner.task?.polling).toBe(false));
    const request = owner.task!.request;
    for (const invalid of [{ ...done(request), project: other.id }, { ...done(request), joined: false }, { ...done(request), requestId: other.id }, { ...done(request), result: { kind: "history", value: { ...page(), executionAvailable: true } } }]) expect(() => validateReviewView(invalid, request, project.id)).toThrow();
    vi.mocked(api.getLearningReviewMetadataStatus).mockResolvedValue(done(request)); owner.inspect();
    await waitFor(() => expect(owner.task?.view?.joined).toBe(true));
    vi.mocked(api.getLearningReviewMetadataStatus).mockResolvedValue({ ...done(request), publication: other.id }); owner.inspect();
    await waitFor(() => expect(owner.task?.error).toMatch(/original review-control reply/));
    expect(owner.task?.view?.publication).toBe(publication);
  });
  it("keeps the old project result through a project switch and remount", async () => {
    const api = fixture(), wait = deferred<ReviewMetadataView>();
    vi.mocked(api.submitLearningReviewMetadata).mockReturnValueOnce(wait.promise);
    const mounted = render(<LearningReviewQueue api={api} project={project}/>);
    fireEvent.click(screen.getByRole("button", { name: "Load review queue" }));
    const request = reviewOwner(api).task!.request;
    mounted.rerender(<LearningReviewQueue api={api} project={other}/>);
    await act(async () => wait.resolve(done(request)));
    expect(reviewOwner(api).task?.project).toEqual(project);
    await waitFor(() => expect(reviewOwner(api).task?.acknowledged).toBe(true));
    expect(screen.queryByText("Automatic reviews are disabled. No review inference is active.")).not.toBeInTheDocument();
    mounted.unmount(); render(<LearningReviewQueue api={api} project={project}/>);
    expect(screen.getByText("Automatic reviews are disabled. No review inference is active.")).toBeInTheDocument();
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
  });
  it("shows omissions and exact redacted evidence, then carries the frozen page watermark", async () => {
    const api = fixture();
    const first = { ...page(), jobs: [job()], after: 1, upperBound: 2, hasMore: true };
    vi.mocked(api.submitLearningReviewMetadata).mockImplementation(async r => done(r, { kind: "history", value: first }));
    render(<LearningReviewQueue api={api} project={project}/>);
    fireEvent.click(screen.getByRole("button", { name: "Load review queue" }));
    await screen.findByText("Recorded provider claim; no native verification.");
    expect(screen.getByText("Raw transcript unavailable.")).toBeInTheDocument();
    expect(screen.getByText("Restricted reviewer qualification pending.")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "Next review page" })).toBeEnabled());
    fireEvent.click(screen.getByRole("button", { name: "Next review page" }));
    expect(vi.mocked(api.submitLearningReviewMetadata).mock.calls[1][0].operation).toEqual({ kind: "history", request: { project: project.id, after: 1, upperBound: 2, limit: 64 } });
  });
  it("binds opt-in to exact project revision and original command without enabling dispatch", async () => {
    const api = fixture(), owner = new ReviewOwner(api);
    vi.mocked(api.submitLearningReviewMetadata).mockImplementation(async r => {
      if (r.operation.kind !== "settings") return done(r);
      return done(r, { kind: "settings", value: { format: 1, project: project.id, revision: 2, enabled: true, originalRequest: r.operation.request } });
    });
    owner.toggle(project, page().settings!); await idle(owner);
    const r = owner.task!.request.operation;
    expect(r.kind).toBe("settings");
    if (r.kind !== "settings") throw Error("wrong operation");
    expect(r.request.scope).toEqual({ expectedProjectId: project.id, expectedProjectRevision: 1 });
    expect(r.request.expectedRevision).toBe(1); expect(r.request.enabled).toBe(true);
    expect(owner.task?.view?.result?.kind).toBe("settings");
    expect(Object.keys(api)).not.toContain("dispatchReview");
  });
  it("cancels only unattempted queued originals and never silently retries a submitted review", async () => {
    const api = fixture(), owner = new ReviewOwner(api), current = job();
    owner.cancel(project, { ...current, phase: "submissionUnknown", attempts: 1 });
    expect(api.submitLearningReviewMetadata).not.toHaveBeenCalled();
    vi.mocked(api.submitLearningReviewMetadata).mockImplementation(async r => done(r, { kind: "cancel", value: { ...current, phase: "cancelled", revision: 2 } }));
    owner.cancel(project, current); await idle(owner);
    expect(owner.task?.request.operation).toMatchObject({ kind: "cancel", request: { original: current.original, expectedRevision: 1, project: project.id } });
    expect(owner.task?.view?.result?.kind).toBe("cancel");
  });
  it("observes a pending original and acknowledges its exact joined result without extra clicks", async () => {
    const api = fixture(), reply = deferred<ReviewMetadataView>(), ack = deferred<void>(), owner = new ReviewOwner(api);
    vi.mocked(api.getLearningReviewMetadataStatus).mockReturnValue(reply.promise);
    vi.mocked(api.acknowledgeLearningReviewMetadata).mockReturnValue(ack.promise);
    owner.history(project); await idle(owner);
    const request = owner.task!.request;
    await waitFor(() => expect(api.getLearningReviewMetadataStatus).toHaveBeenCalledWith(request.requestId));
    expect(owner.task?.observing).toBe(true); expect(owner.canStart).toBe(false);
    reply.resolve(done(request));
    await waitFor(() => expect(api.acknowledgeLearningReviewMetadata).toHaveBeenCalledWith(request.requestId, publication));
    expect(owner.page?.value).toEqual(page()); expect(owner.canStart).toBe(false);
    ack.resolve(); await waitFor(() => expect(owner.canStart).toBe(true));
    expect(owner.page?.value).toEqual(page());
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
  });
  it("keeps Stop independent while automatic original status observation is waiting", async () => {
    const api = fixture(), reply = deferred<ReviewMetadataView>(), owner = new ReviewOwner(api);
    vi.mocked(api.getLearningReviewMetadataStatus).mockReturnValue(reply.promise);
    owner.history(project); await idle(owner);
    const request = owner.task!.request;
    await waitFor(() => expect(owner.task?.polling).toBe(true));
    owner.stop();
    expect(api.stopLearningReviewMetadata).toHaveBeenCalledWith(request.requestId);
    expect(owner.task?.polling).toBe(true); expect(owner.canStart).toBe(false);
    reply.resolve({ ...done(request), stopped: true });
    await waitFor(() => expect(owner.canStart).toBe(true));
    expect(owner.task?.view?.stopped).toBe(true);
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
  });
  it("recovers a lost submit reply by status without automatically resubmitting a write", async () => {
    const api = fixture(), owner = new ReviewOwner(api);
    vi.mocked(api.submitLearningReviewMetadata).mockRejectedValue(new Error("lost reply"));
    vi.mocked(api.getLearningReviewMetadataStatus).mockImplementation(async () => {
      const request = owner.task!.request;
      if (request.operation.kind !== "settings") throw new Error("unexpected read");
      return done(request, { kind: "settings", value: { format: 1, project: project.id, revision: 2, enabled: true, originalRequest: request.operation.request } });
    });
    owner.toggle(project, page().settings!);
    await waitFor(() => expect(owner.canStart).toBe(true));
    expect(owner.task?.view?.result?.kind).toBe("settings");
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
    expect(api.getLearningReviewMetadataStatus).toHaveBeenCalledTimes(1);
    expect(api.acknowledgeLearningReviewMetadata).toHaveBeenCalledWith(owner.task!.request.requestId, publication);
  });
  it("bounds automatic observation even when the original status reply is delayed", async () => {
    vi.useFakeTimers();
    try {
      const api = fixture(), reply = deferred<ReviewMetadataView>(), owner = new ReviewOwner(api);
      vi.mocked(api.getLearningReviewMetadataStatus).mockReturnValue(reply.promise);
      owner.history(project); await vi.advanceTimersByTimeAsync(0);
      const request = owner.task!.request;
      expect(owner.task?.polling).toBe(true);
      await vi.advanceTimersByTimeAsync(10_001);
      expect(owner.task?.observing).toBe(false);
      expect(owner.task?.error).toMatch(/still unresolved/);
      expect(owner.task?.polling).toBe(true); expect(owner.canStart).toBe(false);
      owner.stop(); expect(api.stopLearningReviewMetadata).toHaveBeenCalledWith(request.requestId);
      expect(api.getLearningReviewMetadataStatus).toHaveBeenCalledTimes(1);
      expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
      reply.resolve(done(request)); await vi.advanceTimersByTimeAsync(0);
      expect(owner.canStart).toBe(true); expect(owner.page?.value).toEqual(page());
    } finally { vi.useRealTimers(); }
  });
  it("keeps absent original status unresolved without acknowledging or starting new work", async () => {
    const api = fixture(), owner = new ReviewOwner(api);
    vi.mocked(api.submitLearningReviewMetadata).mockRejectedValue(new Error("lost reply"));
    vi.mocked(api.getLearningReviewMetadataStatus).mockRejectedValue(new Error("original unavailable"));
    owner.history(project);
    await waitFor(() => expect(owner.task?.observing).toBe(false));
    await waitFor(() => expect(owner.task?.error).toMatch(/original review-control reply/));
    expect(owner.canStart).toBe(false); expect(owner.page).toBe(null);
    expect(api.submitLearningReviewMetadata).toHaveBeenCalledTimes(1);
    expect(api.getLearningReviewMetadataStatus).toHaveBeenCalledTimes(1);
    expect(api.acknowledgeLearningReviewMetadata).not.toHaveBeenCalled();
  });
  it("binds each bridge operation to its explicit native metadata command", async () => {
    const invoke = vi.fn(async () => undefined), api = createLearningReviewApi(invoke as never);
    const request: ReviewMetadataRequest = { requestId: original, operation: { kind: "history", request: { project: project.id, after: 0, upperBound: null, limit: 64 } } };
    await api.submitLearningReviewMetadata(request); await api.getLearningReviewMetadataStatus(original); await api.stopLearningReviewMetadata(original); await api.acknowledgeLearningReviewMetadata(original, publication); await api.listLearningReviewMetadata();
    expect(invoke.mock.calls).toEqual([["submit_learning_review_metadata", { request }], ["learning_review_metadata_status", { requestId: original }], ["stop_learning_review_metadata", { requestId: original }], ["acknowledge_learning_review_metadata", { requestId: original, publication }], ["learning_review_metadata_tasks", undefined]]);
  });
});
