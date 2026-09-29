import { afterEach, describe, expect, it, vi } from "vitest";
import { EditorRecovery } from "./recovery";
import type { EditorCheckpointRequest, EditorDraftCheckpoint, EditorRecoveryView, IdeApi } from "./api";
const binding = { projectId: "one", workingCopyId: "original", rootGeneration: "root-a" };
const document: EditorDraftCheckpoint = { binding, path: "src/a.ts", content: "unsaved", baseContent: "base", baseVersion: "v1", selectionLine: 4 };
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { resolve, promise }; }
function fixture(ready = true) {
  let view: EditorRecoveryView = { epoch: 8, sequence: 0, documents: [document] };
  const api = { available: true, openRecovery: vi.fn(async () => structuredClone(view)), checkpointRecovery: vi.fn(async (request: EditorCheckpointRequest) => {
    const documents = [...view.documents];
    for (const change of request.changes) {
      const path = change.kind === "upsert" ? change.document.path : change.path;
      const index = documents.findIndex(value => value.path === path); if (index >= 0) documents.splice(index, 1);
      if (change.kind === "upsert") documents.push(change.document);
    }
    view = { epoch: request.epoch, sequence: request.sequence, documents }; return structuredClone(view);
  }) } as unknown as IdeApi;
  const restored = vi.fn(); const recovery = new EditorRecovery(api, vi.fn(), restored);
  recovery.setReady(ready);
  return { api, restored, recovery };
}
afterEach(() => vi.useRealTimers());
describe("acknowledged editor checkpoint stream", () => {
  it("waits for startup readiness and keeps queued drafts through offline maintenance", async () => {
    vi.useFakeTimers(); const f = fixture(false), rendererId = f.recovery.rendererId;
    f.recovery.queue({ kind: "upsert", document });
    await f.recovery.open(); await f.recovery.flush(); await vi.advanceTimersByTimeAsync(1000);
    expect(f.api.openRecovery).not.toHaveBeenCalled(); expect(f.api.checkpointRecovery).not.toHaveBeenCalled();
    expect(f.recovery.error).toBeNull(); expect(f.recovery.unsaved).toBe(true);
    f.recovery.dispose();
    expect(f.api.openRecovery).not.toHaveBeenCalled();
    f.recovery.setReady(true); await f.recovery.open();
    expect(f.api.openRecovery).toHaveBeenCalledExactlyOnceWith({ rendererId });
    expect(f.restored).toHaveBeenCalledExactlyOnceWith([document]);
    f.recovery.setReady(false); await vi.advanceTimersByTimeAsync(1000); await f.recovery.flush();
    expect(f.api.checkpointRecovery).not.toHaveBeenCalled();
    f.recovery.setReady(true); await vi.advanceTimersByTimeAsync(500);
    expect(f.api.openRecovery).toHaveBeenCalledTimes(1);
    expect(f.api.checkpointRecovery).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ rendererId, epoch: 8, sequence: 1 }));
    f.recovery.dispose();
  });
  it("retains a genuine open error until manual retry and reuses the same renderer", async () => {
    vi.useFakeTimers(); const f = fixture(false);
    vi.mocked(f.api.openRecovery!).mockRejectedValueOnce(new Error("checkpoint database is unavailable"));
    f.recovery.setReady(true); await f.recovery.open();
    const request = vi.mocked(f.api.openRecovery!).mock.calls[0][0];
    expect(f.recovery.error).toMatch(/checkpoint database is unavailable/);
    f.recovery.queue({ kind: "upsert", document });
    f.recovery.setReady(false); f.recovery.setReady(true); await vi.advanceTimersByTimeAsync(1000);
    expect(f.api.openRecovery).toHaveBeenCalledTimes(1); expect(f.recovery.error).toMatch(/checkpoint database is unavailable/);
    await f.recovery.open(); await f.recovery.flush();
    expect(f.api.openRecovery).toHaveBeenNthCalledWith(2, request); expect(f.recovery.error).toBeNull();
    expect(f.recovery.unsaved).toBe(false); f.recovery.dispose();
  });
  it("defers an in-flight open's restore and flush while startup becomes unavailable", async () => {
    vi.useFakeTimers(); const f = fixture(false), opened = deferred<EditorRecoveryView>();
    vi.mocked(f.api.openRecovery!).mockReturnValueOnce(opened.promise);
    f.recovery.setReady(true); f.recovery.queue({ kind: "upsert", document });
    const flush = f.recovery.flush(); f.recovery.setReady(false);
    opened.resolve({ epoch: 8, sequence: 0, documents: [document] }); await flush;
    expect(f.restored).not.toHaveBeenCalled(); expect(f.api.checkpointRecovery).not.toHaveBeenCalled();
    f.recovery.setReady(true); await vi.advanceTimersByTimeAsync(500);
    expect(f.restored).toHaveBeenCalledExactlyOnceWith([document]); expect(f.api.openRecovery).toHaveBeenCalledTimes(1);
    expect(f.api.checkpointRecovery).toHaveBeenCalledTimes(1); f.recovery.dispose();
  });
  it("serializes flushes that were both waiting for native recovery to open", async () => {
    vi.useFakeTimers(); const f = fixture(false), opened = deferred<EditorRecoveryView>(), saved = deferred<EditorRecoveryView>();
    vi.mocked(f.api.openRecovery!).mockReturnValueOnce(opened.promise);
    vi.mocked(f.api.checkpointRecovery!).mockReturnValueOnce(saved.promise);
    f.recovery.setReady(true); f.recovery.queue({ kind: "upsert", document });
    const first = f.recovery.flush(), second = f.recovery.flush();
    opened.resolve({ epoch: 8, sequence: 0, documents: [] });
    await f.recovery.open(); await Promise.resolve();
    expect(f.api.checkpointRecovery).toHaveBeenCalledTimes(1);
    saved.resolve({ epoch: 8, sequence: 1, documents: [document] }); await Promise.all([first, second]);
    expect(f.recovery.unsaved).toBe(false); f.recovery.dispose();
  });
  it("restores encrypted-service drafts and fences a late edit with a later tombstone", async () => {
    vi.useFakeTimers(); const f = fixture(); await f.recovery.open();
    expect(f.restored).toHaveBeenCalledWith([document]);
    f.recovery.queue({ kind: "upsert", document: { ...document, content: "new draft" } });
    await f.recovery.flush();
    f.recovery.queue({ kind: "remove", binding, path: document.path }); await f.recovery.flush();
    expect(f.recovery.view).toMatchObject({ epoch: 8, sequence: 2, documents: [] });
    expect(f.api.checkpointRecovery).toHaveBeenLastCalledWith(expect.objectContaining({ sequence: 2, changes: [{ kind: "remove", binding, path: document.path }] }));
    f.recovery.dispose();
  });
  it("retries an unconfirmed checkpoint verbatim before sending newer edits", async () => {
    vi.useFakeTimers(); const f = fixture(); await f.recovery.open();
    vi.mocked(f.api.checkpointRecovery!).mockRejectedValueOnce(new Error("lost reply"));
    f.recovery.queue({ kind: "upsert", document }); await f.recovery.flush();
    const original = vi.mocked(f.api.checkpointRecovery!).mock.calls[0][0];
    f.recovery.setReady(false); f.recovery.queue({ kind: "remove", binding, path: document.path });
    await f.recovery.flush(); f.recovery.setReady(true); await vi.advanceTimersByTimeAsync(1000);
    expect(f.api.checkpointRecovery).toHaveBeenCalledTimes(1); expect(f.recovery.error).toMatch(/lost reply/);
    await f.recovery.flush();
    expect(vi.mocked(f.api.checkpointRecovery!).mock.calls[1][0]).toEqual(original);
    await f.recovery.flush();
    expect(f.recovery.view?.documents).toEqual([]); expect(f.recovery.view?.sequence).toBe(2);
    f.recovery.dispose();
  });
  it("coalesces successive edits while preserving the latest text and rejects mismatched acknowledgments", async () => {
    vi.useFakeTimers(); const f = fixture(); await f.recovery.open();
    f.recovery.queue({ kind: "upsert", document }); f.recovery.queue({ kind: "upsert", document: { ...document, content: "latest" } });
    vi.mocked(f.api.checkpointRecovery!).mockResolvedValueOnce({ epoch: 9, sequence: 1, documents: [] });
    await f.recovery.flush();
    expect(f.api.checkpointRecovery).toHaveBeenCalledWith(expect.objectContaining({ changes: [{ kind: "upsert", document: { ...document, content: "latest" } }] }));
    expect(f.recovery.error).toMatch(/did not match/); expect(f.recovery.unsaved).toBe(true);
    f.recovery.dispose();
  });
});
