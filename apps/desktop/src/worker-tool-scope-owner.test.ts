import { describe, expect, it, vi } from "vitest";
import type { SetWorkerToolScope, WorkerToolScopeContext, WorkerToolScopeReceipt, WorkerToolScopeRules, WorkerToolScopeStatus } from "@codeswitchos/shared";
import { ScopeReadLane, WorkerToolScopeOwner, workerToolScopeOwner, type ToolScopeApi } from "./worker-tool-scope-owner";

// Synthetic boundary inputs only; actual producer compatibility has its own wire suite.
const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, "0")}`;
const digest = (n = 1) => n.toString(16).padStart(64, "0");
function contextFixture(): WorkerToolScopeContext {
  const identity = { jobId: id(1), projectId: id(2), conversationId: id(3), teamId: id(4), workspaceId: id(5),
    captureId: id(6), snapshotId: digest(6), captureDigest: digest(7), assignmentId: id(8), assignmentGeneration: 1,
    approvedPlanRevision: 2, approvedPlanHash: digest(9), provider: "codex" as const, originalJobDigest: digest(10) };
  return { request: { jobId: identity.jobId, expectedJobRevision: 3 }, identity,
    binding: { identity, observedJobRevision: 3, projectRevision: 2, selectionRevision: 1, teamRevision: 4,
      accountBindingId: null, accountGeneration: null, admissionPolicyRevision: null, digest: digest(11) },
    projectName: "Original project", conversationTitle: "Original conversation", assignmentTitle: "Implement parser",
    current: null, saveAvailable: true, revokeAvailable: false, unavailableReason: null,
    qualificationAvailable: false, executionAvailable: false };
}
const rules: WorkerToolScopeRules = { commands: { maxCommandBytes: 128 }, fileChanges: null };
function requestFixture(context = contextFixture(), command = 20): SetWorkerToolScope {
  if (!context.binding) throw new Error("synthetic binding required");
  return { commandId: id(command), binding: structuredClone(context.binding), expectedRevision: context.current?.record.revision ?? 0,
    operation: { kind: "set", rules: structuredClone(rules) } };
}
function receiptFixture(request = requestFixture()): WorkerToolScopeReceipt {
  const revision = request.expectedRevision + 1;
  return { record: { scopeId: request.binding.identity.workspaceId, revision, request: structuredClone(request),
    coreInstance: id(30), coreGeneration: 1, state: request.operation.kind === "set" ? "active" : "revoked" },
    source: { commandId: `worker-tool-scope:${request.binding.identity.workspaceId}:${request.commandId}`,
      eventId: id(40 + revision), eventSequence: revision + 100, revision },
    digest: digest(100 + revision), duplicate: false, executionAvailable: false };
}

function deferred<T>() {
  let resolve!: (value: T) => void, reject!: (reason: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
function fixture() {
  const context = contextFixture();
  const api: ToolScopeApi = { transport: "native", getWorkerToolScopeContext: vi.fn().mockResolvedValue(context),
    setWorkerToolScope: vi.fn(), getWorkerToolScopeReceipt: vi.fn(), getWorkerToolScopeHistory: vi.fn(), getWorkerToolScopeStatus: vi.fn() };
  const owner = new WorkerToolScopeOwner(api), view = owner.forJob(context.identity.jobId, 3);
  view.select(context.identity.projectId, 3);
  return { context, api, owner, view };
}
function status(request: SetWorkerToolScope, revision: number, inFlight: boolean, verifiedAbsent: boolean): WorkerToolScopeStatus {
  return { request, operation: { request, revision, inFlight, verifiedAbsent, receipt: null, conflict: null } };
}

describe("worker tool scope retained owner", () => {
  it("reads only explicitly and fences editing after project navigation", async () => {
    const { api, context, view } = fixture();
    expect(api.getWorkerToolScopeContext).not.toHaveBeenCalled();
    await view.refresh(); expect(view.editingAvailable).toBe(true);
    view.select(id(99), 3); expect(view.editingAvailable).toBe(false);
    await view.refresh(); expect(view.context.value?.identity.projectId).toBe(context.identity.projectId);
    expect(view.editingAvailable).toBe(false);
    await view.save(rules); expect(api.setWorkerToolScope).not.toHaveBeenCalled();
  });
  it("accepts a valid context retry while the original read never settles", async () => {
    const { api, context, view } = fixture();
    vi.mocked(api.getWorkerToolScopeContext).mockReturnValueOnce(new Promise(() => {}));
    void view.refresh(); await view.refresh();
    expect(view.context.value).toEqual(context); expect(view.context.busy).toBe(true);
    expect(view.editingAvailable).toBe(true);
    expect(api.getWorkerToolScopeContext).toHaveBeenCalledTimes(2);
  });
  it("does not let a late old read overwrite a newer error or navigate back", async () => {
    const { api, context, view } = fixture(), old = deferred<WorkerToolScopeContext>();
    vi.mocked(api.getWorkerToolScopeContext).mockReturnValueOnce(old.promise).mockRejectedValueOnce(new Error("unavailable"));
    const first = view.refresh(); await view.refresh(); old.resolve(context); await first;
    expect(view.context.value).toBeNull(); expect(view.context.error).not.toBeNull();
    const held = deferred<WorkerToolScopeContext>(); vi.mocked(api.getWorkerToolScopeContext).mockReturnValueOnce(held.promise);
    const beforeNavigation = view.refresh(); view.select(id(99), 3); held.resolve(context); await beforeNavigation;
    expect(view.context.fresh).toBe(false); expect(view.editingAvailable).toBe(false);
  });
  it("bounds each physical read lane across invalidation and preserves an independent retry", async () => {
    const lane = new ScopeReadLane<number>(() => {}), first = deferred<number>(), second = deferred<number>();
    const one = lane.read(() => first.promise, Number); lane.invalidate();
    const two = lane.read(() => second.promise, Number);
    expect(await lane.read(async () => 3, Number)).toBe(false);
    second.resolve(2); await two; expect(lane.value).toBe(2); expect(lane.available).toBe(true);
    first.resolve(1); await one; expect(lane.value).toBe(2);
  });
  it("retains an original mutation through navigation and permits independent lookup and status", async () => {
    const { api, context, owner, view } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {}));
    void owner.begin(context, request); const pending = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: null, conflict: null, inFlight: false });
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 1, true, false));
    view.select(id(99), 4); await owner.lookup(pending); await owner.status(pending);
    expect(owner.canFinish(pending)).toBe(false); expect(owner.canRetry(pending)).toBe(false);
    expect(pending.request).toEqual(request); expect(pending.mutationPending).toBe(true);
    expect(api.setWorkerToolScope).toHaveBeenCalledOnce();
    expect(api.getWorkerToolScopeReceipt).toHaveBeenCalledWith(request);
    expect(api.getWorkerToolScopeStatus).toHaveBeenCalledWith(request);
  });
  it("recovers exact persisted receipt with null native owner without claiming worker completion", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context), receipt = receiptFixture(request);
    vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {}));
    void owner.begin(context, request); const pending = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt, conflict: null, inFlight: true });
    await owner.lookup(pending);
    expect(pending.receipt).toEqual(receipt); expect(pending.operation).toBeNull(); expect(pending.mutationPending).toBe(true);
    expect(owner.canFinish(pending)).toBe(true); expect(owner.canRetry(pending)).toBe(false);
    expect(owner.finish(pending)).toBe(true); expect(owner.pending).toBeNull();
  });
  it("bounds actual mutation promises across repeated receipt recovery and Finish", async () => {
    const { api, context, owner } = fixture(), first = deferred<WorkerToolScopeReceipt>(), second = deferred<WorkerToolScopeReceipt>();
    vi.mocked(api.setWorkerToolScope).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const r1 = requestFixture(context, 21), r2 = requestFixture(context, 22), r3 = requestFixture(context, 23);
    r2.expectedRevision = 1; r3.expectedRevision = 2;
    const one = owner.begin(context, r1), p1 = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request: r1, receipt: receiptFixture(r1), conflict: null, inFlight: false });
    await owner.lookup(p1); expect(owner.finish(p1)).toBe(true);
    const two = owner.begin(context, r2), p2 = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request: r2, receipt: receiptFixture(r2), conflict: null, inFlight: false });
    await owner.lookup(p2); expect(owner.finish(p2)).toBe(true);
    expect(owner.mutationAvailable).toBe(false); expect(await owner.begin(context, r3)).toBe(false);
    expect(api.setWorkerToolScope).toHaveBeenCalledTimes(2);
    first.resolve(receiptFixture(r1)); await one; expect(owner.mutationAvailable).toBe(true); expect(owner.pending).toBeNull();
    vi.mocked(api.setWorkerToolScope).mockResolvedValueOnce(receiptFixture(r3));
    await owner.begin(context, r3); expect(owner.pending?.request).toEqual(r3);
    second.reject(new Error("late old failure")); await two;
    expect(owner.pending?.receipt).toEqual(receiptFixture(r3)); expect(owner.pending?.error).toBeNull();
  });
  it("bounds abandoned recovery waits across Finish without blocking the other lane", async () => {
    const { api, context, owner } = fixture();
    vi.mocked(api.setWorkerToolScope).mockImplementation(async request => receiptFixture(request));
    vi.mocked(api.getWorkerToolScopeReceipt).mockReturnValue(new Promise(() => {}));
    for (const command of [21, 22]) {
      const request = requestFixture(context, command); request.expectedRevision = command - 21;
      await owner.begin(context, request); const p = owner.pending!;
      void owner.lookup(p); expect(owner.finish(p)).toBe(true);
    }
    const last = requestFixture(context, 23); last.expectedRevision = 2;
    await owner.begin(context, last); const p = owner.pending!;
    expect(p.lookup.available).toBe(false); expect(await owner.lookup(p)).toBe(false);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue({ request: p.request, operation: null });
    expect(await owner.status(p)).toBe(true); expect(api.getWorkerToolScopeReceipt).toHaveBeenCalledTimes(2);
  });
  it("independently accepts status while both receipt lookups remain unresolved", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValue(new Error("lost")); await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockReturnValue(new Promise(() => {})); void owner.lookup(p); void owner.lookup(p);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, false, true)); await owner.status(p);
    expect(p.lookup.available).toBe(false); expect(owner.canRetry(p)).toBe(true); expect(owner.canFinish(p)).toBe(true);
  });
  it("independently accepts exact receipt while both native status reads remain unresolved", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {})); void owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeStatus).mockReturnValue(new Promise(() => {})); void owner.status(p); void owner.status(p);
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: receiptFixture(request), conflict: null, inFlight: false }); await owner.lookup(p);
    expect(p.status.available).toBe(false); expect(owner.canFinish(p)).toBe(true); expect(p.operation).toBeNull();
  });
  it("retries identical requests only after terminal failure and current verified absence", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValueOnce(new Error("lost")).mockImplementationOnce(async input => receiptFixture(input));
    await owner.begin(context, request); const p = owner.pending!;
    expect(owner.canRetry(p)).toBe(false);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, false, true)); await owner.status(p);
    expect(owner.canRetry(p)).toBe(true); await owner.retry(p);
    expect(vi.mocked(api.setWorkerToolScope).mock.calls.map(([input]) => input)).toEqual([request, request]);
    expect(p.minimumRevision).toBe(3); expect(p.receipt).toEqual(receiptFixture(request));
  });
  it("allows repeated exact retries after Busy without inventing an unseen native epoch", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValueOnce(new Error("Busy")).mockRejectedValueOnce(new Error("Busy"))
      .mockImplementationOnce(async input => receiptFixture(input));
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: null, conflict: null, inFlight: false });
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue({ request, operation: null });
    await owner.begin(context, request); const p = owner.pending!;
    for (let i = 0; i < 2; i++) {
      expect(owner.canRetry(p)).toBe(false); await owner.lookup(p); await owner.status(p);
      expect(owner.canFinish(p)).toBe(false); expect(owner.canRetry(p)).toBe(true);
      await owner.retry(p); expect(p.minimumRevision).toBe(0);
    }
    expect(api.setWorkerToolScope).toHaveBeenCalledTimes(3);
    expect(vi.mocked(api.setWorkerToolScope).mock.calls.every(([input]) => JSON.stringify(input) === JSON.stringify(request))).toBe(true);
    expect(p.receipt).toEqual(receiptFixture(request));
  });
  it("retries after broker-slot replacement without lowering a previously observed epoch floor", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context), third = deferred<WorkerToolScopeReceipt>();
    vi.mocked(api.setWorkerToolScope).mockRejectedValueOnce(new Error("lost"))
      .mockRejectedValueOnce(new Error("another window is Busy")).mockReturnValueOnce(third.promise);
    await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValueOnce(status(request, 2, false, true));
    await owner.status(p); expect(owner.canRetry(p)).toBe(true);
    await owner.retry(p); expect(p.minimumRevision).toBe(3); expect(owner.canFinish(p)).toBe(false);
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: null, conflict: null, inFlight: false });
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue({ request, operation: null });
    await owner.lookup(p); expect(owner.canRetry(p)).toBe(false);
    await owner.status(p); expect(owner.canRetry(p)).toBe(true); expect(owner.canFinish(p)).toBe(false);
    const next = owner.retry(p); expect(p.minimumRevision).toBe(3);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, false, true));
    await owner.status(p); expect(owner.canFinish(p)).toBe(false);
    third.resolve(receiptFixture(request)); await next;
    expect(api.setWorkerToolScope).toHaveBeenCalledTimes(3);
    expect(vi.mocked(api.setWorkerToolScope).mock.calls.every(([input]) => JSON.stringify(input) === JSON.stringify(request))).toBe(true);
    expect(p.receipt).toEqual(receiptFixture(request));
  });
  it("refuses old verified absence during retry and after its rejection", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context), retry = deferred<WorkerToolScopeReceipt>();
    vi.mocked(api.setWorkerToolScope).mockRejectedValueOnce(new Error("lost")).mockReturnValueOnce(retry.promise);
    await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, false, true)); await owner.status(p);
    const retryCall = owner.retry(p); await owner.status(p);
    expect(owner.canFinish(p)).toBe(false); expect(p.minimumRevision).toBe(3);
    retry.reject(new Error("lost again")); await retryCall;
    expect(owner.canRetry(p)).toBe(false); expect(owner.canFinish(p)).toBe(false);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 4, false, true)); await owner.status(p);
    expect(owner.canFinish(p)).toBe(true);
  });
  it("rejects same-revision native status substitution and preserves prior evidence", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValue(new Error("lost")); await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, true, false)); await owner.status(p);
    vi.mocked(api.getWorkerToolScopeStatus).mockResolvedValue(status(request, 2, false, true)); await owner.status(p);
    expect(p.status.error).not.toBeNull(); expect(p.operation?.inFlight).toBe(true); expect(owner.canFinish(p)).toBe(false);
  });
  it("settles authenticated conflict as rejection while preserving the changed request", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context), original = receiptFixture(request);
    request.operation = { kind: "set", rules: { commands: { maxCommandBytes: 1000 }, fileChanges: null } };
    vi.mocked(api.setWorkerToolScope).mockRejectedValue(new Error("conflict")); await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: null, conflict: original, inFlight: false }); await owner.lookup(p);
    expect(p.receipt).toBeNull(); expect(p.conflict).toEqual(original); expect(p.request).toEqual(request);
    expect(owner.canRetry(p)).toBe(false); expect(owner.canFinish(p)).toBe(true);
  });
  it("keeps malformed absence and wrong-request recovery from retiring intent", async () => {
    const { api, context, owner } = fixture(), request = requestFixture(context);
    vi.mocked(api.setWorkerToolScope).mockRejectedValue(new Error("lost")); await owner.begin(context, request); const p = owner.pending!;
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: false, conflict: null, inFlight: false } as never);
    await owner.lookup(p); expect(p.lookup.error).not.toBeNull();
    vi.mocked(api.getWorkerToolScopeReceipt).mockResolvedValue({ request, receipt: receiptFixture(requestFixture(context, 99)), conflict: null, inFlight: false });
    await owner.lookup(p); expect(p.receipt).toBeNull(); expect(owner.canFinish(p)).toBe(false);
  });
  it("enforces receipt floor on stale context and allows later exact head", async () => {
    const { api, context, owner, view } = fixture(), request = requestFixture(context), receipt = receiptFixture(request);
    await view.refresh(); vi.mocked(api.setWorkerToolScope).mockResolvedValue(receipt); await owner.begin(context, request);
    owner.finish(owner.pending!); await view.refresh();
    expect(view.context.error).not.toBeNull(); expect(view.editingAvailable).toBe(false);
    vi.mocked(api.getWorkerToolScopeContext).mockResolvedValue({ ...context, current: receipt, revokeAvailable: true });
    await view.refresh(); expect(view.editingAvailable).toBe(true);
  });
  it("revokes exact original binding after current eligibility and project selection change", async () => {
    const { api, context, owner, view } = fixture(), receipt = receiptFixture();
    const historical = { ...context, current: receipt, binding: null, saveAvailable: false, revokeAvailable: true };
    vi.mocked(api.getWorkerToolScopeContext).mockResolvedValue(historical);
    vi.mocked(api.setWorkerToolScope).mockImplementation(async request => receiptFixture(request));
    view.select(id(99), 3); await view.refresh();
    expect(view.editingAvailable).toBe(false); expect(view.revocationAvailable).toBe(true); await view.revoke();
    expect(owner.pending?.request.binding).toEqual(receipt.record.request.binding);
    expect(owner.pending?.request.operation).toEqual({ kind: "revoke" }); expect(owner.pending?.request.expectedRevision).toBe(1);
  });
  it("retains one history page and exact next cursor while rejecting gaps", async () => {
    const { api, context, view } = fixture(); await view.refresh();
    const first = receiptFixture(), r2 = requestFixture(context, 21); r2.expectedRevision = 1;
    vi.mocked(api.getWorkerToolScopeHistory).mockImplementation(async request => ({ request, identity: context.identity,
      items: [request.after ? receiptFixture(r2) : first], nextCursor: request.after ? null : "pinned-upper-two", historicalDataOnly: true, executionAvailable: false }));
    await view.historyPage(); await view.historyPage(true);
    expect(view.history.value?.items).toEqual([receiptFixture(r2)]);
    expect(api.getWorkerToolScopeHistory).toHaveBeenLastCalledWith({ jobId: context.identity.jobId, after: "pinned-upper-two", limit: 8 });
    vi.mocked(api.getWorkerToolScopeHistory).mockImplementation(async request => ({ request, identity: context.identity,
      items: [receiptFixture(r2)], nextCursor: null, historicalDataOnly: true, executionAvailable: false }));
    await view.historyPage(); expect(view.history.error).not.toBeNull();
  });
  it("keeps recovery identity across owner remount and disables browser operations", async () => {
    const { api, context } = fixture(), request = requestFixture(context);
    const owner = workerToolScopeOwner(api); vi.mocked(api.setWorkerToolScope).mockReturnValue(new Promise(() => {}));
    void owner.begin(context, request); expect(workerToolScopeOwner(api).pending?.request).toEqual(request);
    const browser = new WorkerToolScopeOwner({ ...api, transport: "browser-preview" });
    expect(await browser.begin(context, request)).toBe(false);
    expect(await browser.forJob(context.identity.jobId, 3).refresh()).toBe(false);
    expect(api.getWorkerToolScopeContext).not.toHaveBeenCalled();
  });
});
