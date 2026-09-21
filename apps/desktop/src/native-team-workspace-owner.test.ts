import { describe, expect, it, vi } from "vitest";
import type { ProductionPlanView, TeamInboxRecipients } from "@codeswitchos/shared";
import wire from "./__fixtures__/supervisor-review-selection.json";
import { NativeTeamWorkspaceOwner, WorkspaceReadLane, type WorkspaceApi } from "./native-team-workspace-owner";

const plan = () => structuredClone(wire.plan) as ProductionPlanView;
// Synthetic roster collection around the actual encrypted plan; not a native producer claim.
function roster(p = plan()): TeamInboxRecipients {
  const t = p.team!, a = t.approved!;
  const supervisor = { projectId: p.projectId!, conversationId: t.conversationId, teamId: t.teamId,
    approvedPlanRevision: a.revision, approvedPlanHash: a.contentHash, role: "supervisor" as const,
    agentId: t.supervisorId, generation: t.supervisorGeneration, assignmentId: null, parentAgentId: null, parentGeneration: null };
  return { teamId: t.teamId, teamRevision: t.revision, recipients: [supervisor, ...a.assignments.map(worker => ({ ...supervisor,
    role: "worker" as const, agentId: worker.workerId, generation: worker.generation, assignmentId: worker.id,
    parentAgentId: t.supervisorId, parentGeneration: t.supervisorGeneration }))] };
}
function api(p = plan()) {
  return { transport: "native" as const, getProductionPlan: vi.fn(async () => p), getTeamInboxRecipients: vi.fn(async () => roster(p)),
    getWorkerTurns: vi.fn(async () => []), getWorkerInputRequests: vi.fn(async () => []), getSupervisorRequests: vi.fn(async () => []),
    getSupervisorTurns: vi.fn(async () => []), getDependencyInputs: vi.fn(async () => ({ projectId: p.projectId!, projectRevision: 1, edges: [], executionAvailable: false as const })) } satisfies WorkspaceApi;
}
function deferred<T>() { let resolve!: (v: T) => void, reject!: (e: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
const flush = async () => { for (let n = 0; n < 8; n++) await Promise.resolve(); };

describe("native team workspace read owner", () => {
  it("starts only read endpoints and accepts healthy lanes while one endpoint never settles", async () => {
    const a = api(); a.getWorkerTurns.mockImplementation(() => new Promise(() => {}));
    const o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); await flush();
    expect(o.workers.pendingCount).toBe(1); expect(o.recipients.value?.recipients).toHaveLength(3);
    expect(o.dependencies.value?.edges).toEqual([]); expect(o.inputs.value).toEqual([]);
    expect(a.getProductionPlan).toHaveBeenCalledTimes(1);
    expect(a.getTeamInboxRecipients).toHaveBeenCalledWith(plan().team!.teamId); o.dispose();
  });
  it("allows a healthy lane to refresh repeatedly while another remains hung", async () => {
    const a = api(); a.getWorkerTurns.mockImplementation(() => new Promise(() => {}));
    const o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); await flush();
    o.refreshLane("recipients"); await flush(); o.refreshLane("recipients"); await flush();
    expect(a.getTeamInboxRecipients).toHaveBeenCalledTimes(3); expect(a.getWorkerTurns).toHaveBeenCalledTimes(1); o.dispose();
  });
  it("bounds actual pending reads to two and does not free a hung slot merely on retry success", async () => {
    const lane = new WorkspaceReadLane<number>(() => {}), first = deferred<number>(), second = deferred<number>();
    const original = lane.read(() => first.promise, v => v, () => true);
    const retry = lane.read(() => second.promise, v => v, () => true);
    const blocked = vi.fn(async () => 3); await lane.read(blocked, v => v, () => true);
    expect(blocked).not.toHaveBeenCalled(); second.resolve(2); await retry;
    expect(lane.value).toBe(2); expect(lane.pendingCount).toBe(1);
    await lane.read(async () => 3, v => v, () => true); first.resolve(1); await original;
    expect(lane.value).toBe(3); expect(lane.pendingCount).toBe(0);
  });
  it("does not hide a successful recovery when the older read later rejects", async () => {
    const lane = new WorkspaceReadLane<number>(() => {}), first = deferred<number>();
    const pending = lane.read(() => first.promise, v => v, () => true);
    await lane.read(async () => 2, v => v, () => true); first.reject(new Error("private")); await pending;
    expect(lane.value).toBe(2); expect(lane.error).toBe(false); expect(lane.stale).toBe(false);
  });
  it("keeps retry available after the primary rejects while a recovery read remains pending", async () => {
    const lane = new WorkspaceReadLane<number>(() => {}), first = deferred<number>(), retry = deferred<number>();
    const p = lane.read(() => first.promise, v => v, () => true), r = lane.read(() => retry.promise, v => v, () => true);
    first.reject(new Error("unavailable")); await p;
    expect(lane.pendingCount).toBe(1); expect(lane.available).toBe(true); expect(lane.error).toBe(true);
    await lane.read(async () => 3, v => v, () => true); retry.resolve(2); await r; expect(lane.value).toBe(3);
  });
  it("keeps the original lane available when its independent retry rejects first", async () => {
    const lane = new WorkspaceReadLane<number>(() => {}), first = deferred<number>();
    const p = lane.read(() => first.promise, v => v, () => true);
    await lane.read(async () => { throw new Error("retry failed"); }, v => v, () => true);
    expect(lane.pendingCount).toBe(1); expect(lane.available).toBe(true);
    first.resolve(1); await p; expect(lane.value).toBe(1); expect(lane.error).toBe(false);
  });
  it("marks retained observations stale after a failed refresh without exposing its native error", async () => {
    const a = api(), o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); await flush();
    a.getTeamInboxRecipients.mockRejectedValueOnce(new Error("private storage path")); o.refreshLane("recipients"); await flush();
    expect(o.recipients.value?.recipients).toHaveLength(3); expect(o.recipients.error).toBe(true); expect(o.recipients.stale).toBe(true); o.dispose();
  });
  it("fences an old team read after the selected conversation changes", async () => {
    const a = api(), first = deferred<TeamInboxRecipients>(); a.getTeamInboxRecipients.mockReturnValueOnce(first.promise);
    const o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); await flush();
    const next = plan(); next.selection!.revision++; next.selection!.conversationId = "10000000-0000-4000-8000-000000000001";
    next.selection!.teamId = "10000000-0000-4000-8000-000000000002"; next.team!.conversationId = next.selection!.conversationId; next.team!.teamId = next.selection!.teamId;
    a.getProductionPlan.mockResolvedValue(next); a.getTeamInboxRecipients.mockResolvedValue(roster(next));
    o.refresh(); await flush(); first.resolve(roster()); await flush();
    expect(o.plan.value?.team?.teamId).toBe(next.team!.teamId); expect(o.recipients.value?.teamId).toBe(next.team!.teamId); o.dispose();
  });
  it("rejects a delayed plan read that would lower the selected conversation revision", async () => {
    const a = api(), first = deferred<ProductionPlanView>(); a.getProductionPlan.mockReturnValueOnce(first.promise);
    const o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); o.refresh(); await flush();
    const old = plan(); old.selection!.revision = 0; first.resolve(old); await flush();
    expect(o.plan.value?.selection?.revision).toBe(1); expect(o.plan.error).toBe(false); o.dispose();
  });
  it("does not accept replies after disposal or resurrect them when StrictMode activates the owner again", async () => {
    const a = api(), pending = deferred<ProductionPlanView>(); a.getProductionPlan.mockReturnValueOnce(pending.promise);
    const o = new NativeTeamWorkspaceOwner(a, plan().projectId!, 1); o.refresh(); o.dispose(); o.activate();
    pending.resolve(plan()); await flush(); expect(o.plan.value).toBeNull();
    o.refresh(); await flush(); expect(o.plan.value).not.toBeNull(); o.dispose();
  });
  it("does not issue team reads for a saved unregistered reservation or browser preview", async () => {
    const p = plan(); p.team = null; const a = api(p), o = new NativeTeamWorkspaceOwner(a, p.projectId!, 1);
    o.refresh(); await flush(); expect(o.plan.value?.selection).not.toBeNull(); expect(a.getWorkerTurns).not.toHaveBeenCalled(); o.dispose();
    const preview = new NativeTeamWorkspaceOwner({ ...a, transport: "browser-preview" }, p.projectId!, 1); preview.refresh(); await flush();
    expect(a.getProductionPlan).toHaveBeenCalledTimes(1); preview.dispose();
  });
  it("keeps absent live rows as an empty observation rather than reconstructing ended owners", async () => {
    const lane = new WorkspaceReadLane<string[]>(() => {});
    await lane.read(async () => ["old dispatch"], v => v, () => true);
    await lane.read(async () => [], v => v, () => true);
    expect(lane.value).toEqual([]); expect(lane.error).toBe(false);
  });
});
