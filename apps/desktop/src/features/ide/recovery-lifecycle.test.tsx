import { StrictMode } from "react";
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { EditorCheckpointRequest, EditorRecoveryView, IdeApi } from "./api";
import { useIdeWorkspace } from "./workspace";

const binding = { projectId: "one", workingCopyId: "original", rootGeneration: "root-one" };
const document = { binding, path: "main.ts", content: "draft", baseContent: "base", baseVersion: "v1", selectionLine: 1 };
function fixture() {
  const view: EditorRecoveryView = { epoch: 4, sequence: 0, documents: [] };
  const api = {
    available: true,
    listDirectory: vi.fn(async ({ expectedProjectId, path }) => ({ projectId: expectedProjectId, path, entries: [], truncated: false })),
    openRecovery: vi.fn(async () => structuredClone(view)),
    checkpointRecovery: vi.fn(async (request: EditorCheckpointRequest) => ({ ...view, epoch: request.epoch, sequence: request.sequence })),
  } satisfies Partial<IdeApi>;
  return { api: api as unknown as IdeApi };
}
afterEach(() => { cleanup(); vi.useRealTimers(); });

describe("editor recovery across native startup", () => {
  it("retains one owner through readiness, project changes and StrictMode effect replay", async () => {
    vi.useFakeTimers(); const { api } = fixture();
    const hook = renderHook(({ runtimeReady, projectId }) => useIdeWorkspace({ api, runtimeReady, projectId, projectRevision: 1 }), {
      initialProps: { runtimeReady: false, projectId: null as string | null }, wrapper: StrictMode,
    });
    const workspace = hook.result.current, rendererId = workspace.recovery.rendererId;
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(1000); });
    expect(api.openRecovery).not.toHaveBeenCalled();
    await act(async () => { hook.rerender({ runtimeReady: true, projectId: "one" }); });
    expect(hook.result.current).toBe(workspace);
    expect(api.openRecovery).toHaveBeenCalledExactlyOnceWith({ rendererId });
    await act(async () => {
      workspace.recovery.queue({ kind: "upsert", document });
      hook.rerender({ runtimeReady: false, projectId: "one" });
    });
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(1000); });
    expect(api.checkpointRecovery).not.toHaveBeenCalled();
    await act(async () => { hook.rerender({ runtimeReady: true, projectId: "two" }); });
    await act(async () => { await vi.advanceTimersByTimeAsync(500); });
    expect(api.openRecovery).toHaveBeenCalledTimes(1); expect(hook.result.current).toBe(workspace);
    expect(api.checkpointRecovery).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ rendererId, changes: [{ kind: "upsert", document }] }));
    await act(async () => { hook.rerender({ runtimeReady: false, projectId: "two" }); workspace.recovery.queue({ kind: "remove", binding, path: document.path }); });
    hook.unmount();
    expect(api.checkpointRecovery).toHaveBeenCalledTimes(1);
  });

  it("keeps a real startup failure visible on focus and retries only when requested", async () => {
    vi.useFakeTimers(); const { api } = fixture();
    vi.mocked(api.openRecovery!).mockRejectedValueOnce(new Error("encrypted checkpoint is unavailable"));
    const hook = renderHook(({ runtimeReady }) => useIdeWorkspace({ api, runtimeReady, projectId: null, projectRevision: 1 }), { initialProps: { runtimeReady: false } });
    await act(async () => { hook.rerender({ runtimeReady: true }); });
    expect(hook.result.current.recovery.error).toMatch(/encrypted checkpoint is unavailable/);
    await act(async () => { window.dispatchEvent(new Event("focus")); await vi.advanceTimersByTimeAsync(1000); });
    expect(api.openRecovery).toHaveBeenCalledTimes(1);
    vi.mocked(api.openRecovery!).mockRejectedValueOnce(new Error("checkpoint remains unavailable"));
    await act(async () => { expect(await hook.result.current.flushRecovery()).toBe(false); });
    expect(api.openRecovery).toHaveBeenCalledTimes(2); expect(hook.result.current.recovery.error).toMatch(/checkpoint remains unavailable/);
    await act(async () => { expect(await hook.result.current.flushRecovery()).toBe(true); });
    expect(api.openRecovery).toHaveBeenCalledTimes(3); expect(hook.result.current.recovery.error).toBeNull();
    await act(async () => { hook.rerender({ runtimeReady: false }); });
    expect(await hook.result.current.flushRecovery()).toBe(false);
    hook.unmount();
  });
});
