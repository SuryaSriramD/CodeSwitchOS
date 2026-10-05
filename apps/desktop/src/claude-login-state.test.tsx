import { act, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { ClaudeLoginApi, ClaudeLoginStatus } from "./direct-chat-api";
import { claudeLoginState, getClaudeAuthenticationGeneration, isClaudeAuthenticationBlocked, useClaudeAuthenticationBlocked } from "./claude-login-state";

const idle: ClaudeLoginStatus = { id: null, phase: "idle", message: "Ready", canOpenBrowser: false };
const waiting: ClaudeLoginStatus = { id: "original-attempt", phase: "waiting", message: "Waiting", canOpenBrowser: true };
const completed: ClaudeLoginStatus = { ...waiting, phase: "completed", canOpenBrowser: false };
function deferred<T>() { let resolve!: (value: T) => void; let reject!: (reason: unknown) => void; const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; }
const apiFor = () => ({ start: vi.fn<ClaudeLoginApi["start"]>().mockResolvedValue(waiting), status: vi.fn<ClaudeLoginApi["status"]>().mockResolvedValue(idle), cancel: vi.fn<ClaudeLoginApi["cancel"]>().mockResolvedValue({ ...waiting, phase: "cancelled" }), openBrowser: vi.fn<ClaudeLoginApi["openBrowser"]>().mockResolvedValue(undefined) });
function Gate({ api, label = "execution" }: { api?: ClaudeLoginApi; label?: string }) { const blocked = useClaudeAuthenticationBlocked(api); return <button disabled={blocked}>{label}</button>; }

describe("retained Claude authentication gate", () => {
  it("blocks unknown state and coalesces initial native discovery across subscribers", async () => {
    const api = apiFor(), read = deferred<ClaudeLoginStatus>(); api.status.mockReturnValue(read.promise);
    expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    render(<><Gate api={api} label="first" /><Gate api={api} label="second" /></>);
    expect(screen.getByRole("button", { name: "first" })).toBeDisabled();
    expect(api.status).toHaveBeenCalledExactlyOnceWith(undefined);
    await act(async () => read.resolve(idle));
    expect(screen.getByRole("button", { name: "second" })).toBeEnabled();
    expect(api.start).not.toHaveBeenCalled();
  });

  it("retains discovery failure until explicit native recovery and has no retry loop", async () => {
    const api = apiFor(); api.status.mockRejectedValueOnce(new Error("Unavailable"));
    render(<Gate api={api} />);
    await waitFor(() => expect(claudeLoginState(api).snapshot().error).toContain("Could not check"));
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(api.status).toHaveBeenCalledOnce();
    await act(async () => { await claudeLoginState(api).check(); });
    expect(screen.getByRole("button")).toBeEnabled();
  });

  it("does not make calls or block when no Claude API exists", () => { render(<Gate />); expect(screen.getByRole("button")).toBeEnabled(); expect(isClaudeAuthenticationBlocked()).toBe(false); });

  it("publishes the block before start and freezes the exact original request for recovery", async () => {
    const api = apiFor(), state = claudeLoginState(api);
    await state.check();
    api.start.mockImplementation(async request => {
      expect(isClaudeAuthenticationBlocked(api)).toBe(true);
      expect(Object.isFrozen(request)).toBe(true);
      throw new Error("Lost start reply");
    });
    api.status.mockResolvedValue(waiting);
    await state.start(true);
    const request = api.start.mock.calls[0][0];
    expect(request).toEqual({ commandId: expect.any(String), reauthenticate: true });
    expect(api.status).toHaveBeenLastCalledWith({ commandId: request.commandId });
    await state.start(false);
    expect(api.start).toHaveBeenCalledOnce(); expect(state.snapshot().status?.id).toBe(waiting.id);
  });

  it.each(["idle", "missing", "foreign"])("keeps an original attempt fenced after %s recovery without replay", async mode => {
    const api = apiFor(), state = claudeLoginState(api); await state.check(); await state.start(true);
    if (mode === "missing") api.status.mockRejectedValue(new Error("Original not found"));
    else api.status.mockResolvedValue(mode === "idle" ? idle : { ...completed, id: "another-attempt" });
    await state.check(); await state.start(true);
    expect(state.snapshot().uncertain).toBe(true); expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    expect(state.beginConnectionRefresh()).toBeNull(); expect(api.start).toHaveBeenCalledOnce();
  });

  it("pins a discovered native attempt without inventing an original command", async () => {
    const api = apiFor(), state = claudeLoginState(api); api.status.mockResolvedValue(waiting); await state.check();
    api.status.mockResolvedValue({ ...completed, id: "new-current" }); await state.check();
    expect(api.status).toHaveBeenLastCalledWith(undefined);
    expect(state.snapshot().status?.id).toBe(waiting.id); expect(state.snapshot().uncertain).toBe(true);
    expect(state.beginConnectionRefresh()).toBeNull(); expect(api.start).not.toHaveBeenCalled();
  });

  it("ignores a late poll after exact original cancellation", async () => {
    const api = apiFor(), state = claudeLoginState(api); await state.check(); await state.start(true);
    const read = deferred<ClaudeLoginStatus>(); api.status.mockReturnValue(read.promise);
    const pending = state.check(true); await state.cancel();
    read.resolve(completed); await pending;
    expect(state.snapshot().status?.phase).toBe("cancelled"); expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    expect(api.cancel).toHaveBeenCalledExactlyOnceWith({ id: waiting.id });
  });

  it("only releases the current terminal proof after accepted fresh connection inspection", async () => {
    const api = apiFor(), state = claudeLoginState(api); api.status.mockResolvedValue(completed); await state.check();
    const first = state.beginConnectionRefresh()!; state.finishConnectionRefresh(first, false);
    expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    const second = state.beginConnectionRefresh()!; state.finishConnectionRefresh(second, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(false);
    await state.start(true); state.finishConnectionRefresh(second, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(true);
  });

  it("invalidates a pending account refresh when a newer status read fails", async () => {
    const api = apiFor(), state = claudeLoginState(api); api.status.mockResolvedValue(completed); await state.check();
    const token = state.beginConnectionRefresh()!; api.status.mockRejectedValue(new Error("Revoked")); await state.check();
    state.finishConnectionRefresh(token, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(state.snapshot().refreshing).toBe(false);
    expect(state.snapshot().uncertain).toBe(true);
  });

  it("does not reactivate terminal ownership from a contradictory observation", async () => {
    const api = apiFor(), state = claudeLoginState(api); api.status.mockResolvedValue(completed); await state.check();
    const token = state.beginConnectionRefresh()!; state.finishConnectionRefresh(token, true);
    api.status.mockResolvedValue(waiting); await state.check();
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(state.snapshot().status?.phase).toBe("completed");
    await state.cancel(); expect(api.cancel).not.toHaveBeenCalled();
  });

  it("advances the authentication generation across start-and-settle and status-read ABA", async () => {
    const api = apiFor(), state = claudeLoginState(api); await state.check();
    const before = getClaudeAuthenticationGeneration(api); await state.start(true);
    api.status.mockResolvedValue(completed); await state.check();
    const token = state.beginConnectionRefresh()!; state.finishConnectionRefresh(token, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(false); expect(getClaudeAuthenticationGeneration(api)).toBeGreaterThan(before);
    const settled = getClaudeAuthenticationGeneration(api), next = deferred<ClaudeLoginStatus>(); api.status.mockReturnValue(next.promise);
    const read = state.check(); expect(isClaudeAuthenticationBlocked(api)).toBe(true);
    next.resolve(completed); await read;
    const renewed = state.beginConnectionRefresh()!; state.finishConnectionRefresh(renewed, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(false); expect(getClaudeAuthenticationGeneration(api)).toBeGreaterThan(settled);
    expect(getClaudeAuthenticationGeneration()).toBe(0);
  });

  it("recovers a lost cancellation reply by exact status without replaying or accepting the late response", async () => {
    const api = apiFor(), state = claudeLoginState(api); await state.check(); await state.start(true);
    const reply = deferred<ClaudeLoginStatus>(); api.cancel.mockReturnValue(reply.promise);
    const cancel = state.cancel(); expect(state.snapshot().action).toBe("cancelling");
    api.status.mockResolvedValue({ ...waiting, phase: "cancelled" }); await state.check();
    expect(api.status).toHaveBeenLastCalledWith({ commandId: api.start.mock.calls[0][0].commandId });
    reply.resolve(waiting); await cancel;
    expect(state.snapshot().status?.phase).toBe("cancelled"); expect(state.snapshot().action).toBeNull();
    expect(api.cancel).toHaveBeenCalledOnce(); expect(api.start).toHaveBeenCalledOnce();
  });

  it("fences manual connection-refresh ABA and consumes each refresh proof once", async () => {
    const api = apiFor(), state = claudeLoginState(api); api.status.mockResolvedValue(completed); await state.check();
    const initial = state.beginConnectionRefresh()!; state.finishConnectionRefresh(initial, true);
    const before = getClaudeAuthenticationGeneration(api); expect(isClaudeAuthenticationBlocked(api)).toBe(false);
    const failed = state.beginConnectionRefresh()!;
    expect(isClaudeAuthenticationBlocked(api)).toBe(true); expect(getClaudeAuthenticationGeneration(api)).toBeGreaterThan(before);
    state.finishConnectionRefresh(failed, false);
    const success = state.beginConnectionRefresh()!; state.finishConnectionRefresh(success, true);
    expect(isClaudeAuthenticationBlocked(api)).toBe(false); expect(getClaudeAuthenticationGeneration(api)).toBeGreaterThan(before);
    state.finishConnectionRefresh(success, false);
    state.finishConnectionRefresh(failed, false);
    expect(isClaudeAuthenticationBlocked(api)).toBe(false);
  });
});
