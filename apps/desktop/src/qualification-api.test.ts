import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

describe("read-only qualification IPC", () => {
  it("makes only the explicit bounded history call and never falls back to demo evidence", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    vi.mocked(invoke).mockRejectedValue("native unavailable");
    const api = createCoordinatorApi();
    const request = { jobId: "00000000-0000-4000-8000-000000000001", expectedJobRevision: 1, after: null, limit: 8 };
    expect(invoke).not.toHaveBeenCalled();
    await expect(api.getWorkerQualification(request)).rejects.toBe("native unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_worker_qualification", { request });
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getWorkerQualification(request)).rejects.toThrow(/browser preview/);
    expect(invoke).toHaveBeenCalledOnce();
  });
});
