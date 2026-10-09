import { describe, expect, it, vi } from "vitest";
import type { DirectChatApi, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";
import type { ArchivedOperationView } from "./direct-chat-operation-view";
import { directChatOwner, directChatStopRequested, directChatOperationBlocked } from "./direct-chat-owner";

const projectId = "10000000-0000-4000-8000-000000000001";
const conversationId = "20000000-0000-4000-8000-000000000002";
const turnId = "30000000-0000-4000-8000-000000000003";
const commandId = "40000000-0000-4000-8000-000000000004";
const scope = { projectId, conversationId };
function legacy(): DirectChatStatus {
  const turn: DirectChatTurn = { id: turnId, commandId, prompt: "Original", phase: "running", events: [], usage: null, error: null,
    requests: [{ id: "permission", kind: "command", text: "Original permission", questions: [], state: "awaiting", response: null, commandId: null }] };
  return { runtimeAvailable: true, signedIn: true, runtimeVersion: null, provider: "codex", error: null, conversations: [],
    conversation: { id: conversationId, projectId, title: "Original", updatedAt: 1, provider: "codex", turns: [turn] },
    viewState: { version: 1, projectId, conversationId, provider: "codex", activeTurn: turn, latestTurn: turn, requestedTurn: null } };
}
function ack(): DirectChatStatus & { viewState: ArchivedOperationView } {
  return { runtimeAvailable: false, signedIn: false, runtimeVersion: null, provider: "codex", error: "Stop requested", conversations: [], conversation: null,
    viewState: { version: 2, projectId, conversationId, provider: "codex",
      active: { state: "held", request: { state: "recoveryRequired", commandId, turnId, reason: "unavailable" } },
      originalControl: { commandId, turnId, stopRequested: true, canRequestStop: true, canReply: false }, requested: null,
      latest: { state: "recoveryRequired", reason: "unavailable" }, history: { state: "recoveryRequired", reason: "unavailable" } } };
}
const deferred = <T,>() => { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done; }); return { promise, resolve }; };
function fixture() {
  const value = legacy();
  const api = { status: vi.fn<DirectChatApi["status"]>().mockResolvedValue(value), stop: vi.fn<DirectChatApi["stop"]>().mockResolvedValue(ack()),
    send: vi.fn<DirectChatApi["send"]>(), prepare: vi.fn<DirectChatApi["prepare"]>(), reply: vi.fn<NonNullable<DirectChatApi["reply"]>>().mockResolvedValue(value) };
  const owner = directChatOwner(api, scope); owner.adopt(value); return { value, api, owner };
}
describe("original legacy Stop", () => {
  it("signals independently while an original positive reply is pending and preserves its busy owner", async () => {
    const { owner, api } = fixture(); const pending = deferred<DirectChatStatus>(); api.reply.mockReturnValue(pending.promise);
    const replying = owner.reply(turnId, "permission", { kind: "approval", decision: "approveOnce" });
    expect(owner.snapshot().busy).toBe(true); await owner.stop();
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ ...scope, turnId });
    expect(owner.snapshot()).toMatchObject({ busy: true, stopPending: false });
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
    pending.resolve(legacy()); await replying;
    expect(owner.snapshot().busy).toBe(false);
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true);
    expect(api.prepare).not.toHaveBeenCalled(); expect(api.send).not.toHaveBeenCalled();
  });
  it.each(["project", "conversation", "turn", "request", "provider"])("rejects a foreign %s acknowledgement before changing the original observation", async kind => {
    const { owner, api, value } = fixture(); const bad = ack(); const view = bad.viewState;
    if (kind === "project") view.projectId = turnId;
    if (kind === "conversation") view.conversationId = turnId;
    if (kind === "turn") { view.originalControl!.turnId = projectId; if (view.active.state === "held") view.active.request.turnId = projectId; }
    if (kind === "request") { view.originalControl!.commandId = projectId; if (view.active.state === "held") view.active.request.commandId = projectId; }
    if (kind === "provider") { view.provider = "claude"; bad.provider = "claude"; }
    api.stop.mockResolvedValue(bad); await owner.stop();
    expect(owner.snapshot().value).toBe(value); expect(owner.snapshot().error).toContain("interrupted");
    expect(owner.snapshot().stopPending).toBe(false);
  });
  it("coalesces Stop without a busy latch and prevents a positive reply during its pending slot", async () => {
    const { owner, api } = fixture(); const waiting = deferred<DirectChatStatus>(); api.stop.mockReturnValue(waiting.promise);
    const first = owner.stop(); await owner.stop(); await owner.reply(turnId, "permission", { kind: "approval", decision: "approveOnce" });
    expect(owner.snapshot()).toMatchObject({ busy: false, stopPending: true });
    expect(api.stop).toHaveBeenCalledTimes(1); expect(api.reply).not.toHaveBeenCalled();
    waiting.resolve(ack()); await first; expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
  });
  it("retains the original unversioned Codex provider default", async () => {
    const { owner, api } = fixture(); const original = legacy();
    delete original.viewState; delete original.provider; delete original.conversation!.provider;
    owner.adopt(original);
    const reply = structuredClone(original); reply.conversation!.turns[0].phase = "stopped";
    api.stop.mockResolvedValue(reply); await owner.stop();
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ ...scope, turnId });
    expect(owner.snapshot().value).toBe(reply); expect(owner.snapshot().error).toBeNull();
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(false);
  });
  it("keeps the acknowledged original Stop when an unversioned absent-provider active observation arrives late", async () => {
    const { owner, api } = fixture(); await owner.stop();
    const retained = owner.snapshot().value!.viewState;
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
    const stale = legacy(); delete stale.viewState; delete stale.provider; delete stale.conversation!.provider;
    owner.adopt(stale);
    expect(owner.snapshot().value!.viewState).toBe(retained);
    expect(owner.snapshot().value!.conversation).toBeNull();
    expect(directChatStopRequested(owner.snapshot().value)).toBe(true);
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true);
    await owner.stop(); expect(api.stop).toHaveBeenCalledTimes(1);
  });
  it("does not reinterpret an absent-provider old reply as the explicit Claude original", async () => {
    const { owner, api } = fixture(); const original = legacy();
    original.provider = "claude"; original.conversation!.provider = "claude"; original.viewState!.provider = "claude";
    owner.adopt(original);
    const reply = legacy(); delete reply.viewState; delete reply.provider; delete reply.conversation!.provider;
    reply.conversation!.turns[0].phase = "stopped";
    api.stop.mockResolvedValue(reply); await owner.stop();
    expect(api.stop).toHaveBeenCalledExactlyOnceWith({ ...scope, turnId });
    expect(owner.snapshot().value).toBe(original); expect(owner.snapshot().error).toContain("interrupted");
    expect(directChatOperationBlocked(owner.snapshot().value)).toBe(true);
  });
  it("rejects conflicting explicit providers even when the preferred view field matches", async () => {
    const { owner, api, value } = fixture(); const reply = ack(); reply.provider = "claude";
    api.stop.mockResolvedValue(reply); await owner.stop();
    expect(owner.snapshot().value).toBe(value); expect(owner.snapshot().error).toContain("interrupted");
  });
  it("retains legacy backend compatibility only for the exact original full observation", async () => {
    const { owner, api } = fixture(); const settled = legacy();
    settled.conversation!.turns[0].phase = "stopped";
    if (settled.viewState?.version === 1) settled.viewState.activeTurn = null;
    api.stop.mockResolvedValue(settled); await owner.stop();
    expect(owner.snapshot().value).toBe(settled); expect(owner.snapshot().error).toBeNull();
  });
});
