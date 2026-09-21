import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
beforeEach(() => { vi.mocked(invoke).mockReset(); });
describe("managed runtime probe IPC", () => {
  it("forwards only explicit exact requests without generating replacement identities or fallback", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("native unavailable");
    const api = createCoordinatorApi(); const start = { commandId: "start", probeId: "probe", jobId: "job", expectedJobRevision: 8 }; const stop = { commandId: "stop", probeId: "probe", jobId: "job" };
    expect(invoke).not.toHaveBeenCalled();
    await expect(api.startManagedRuntimeProbe(start)).rejects.toBe("native unavailable");
    await expect(api.stopManagedRuntimeProbe(stop)).rejects.toBe("native unavailable");
    await expect(api.getManagedRuntimeProbe({ jobId: "job" })).rejects.toBe("native unavailable");
    expect(vi.mocked(invoke).mock.calls).toEqual([["start_managed_runtime_probe", { request: start }], ["stop_managed_runtime_probe", { request: stop }], ["get_managed_runtime_probe", { request: { jobId: "job" } }]]);
  });
  it("rejects all probe operations in browser preview", async () => {
    vi.mocked(isTauri).mockReturnValue(false); const api = createCoordinatorApi();
    await expect(api.startManagedRuntimeProbe({ commandId: "s", probeId: "p", jobId: "j", expectedJobRevision: 8 })).rejects.toThrow(/browser preview/);
    await expect(api.stopManagedRuntimeProbe({ commandId: "s", probeId: "p", jobId: "j" })).rejects.toThrow(/browser preview/);
    await expect(api.getManagedRuntimeProbe({ jobId: "j" })).rejects.toThrow(/browser preview/); expect(invoke).not.toHaveBeenCalled();
  });
});
