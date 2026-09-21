import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

describe("experiment workspace history IPC", () => {
  it("makes only the no-argument explicit native read and preserves failures", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("native unavailable");
    const api = createCoordinatorApi(); expect(invoke).not.toHaveBeenCalled();
    await expect(api.getExperimentWorkspace()).rejects.toBe("native unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_experiment_workspace");
  });
  it("rejects development/browser reads without native calls or simulated evidence", async () => {
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getExperimentWorkspace()).rejects.toThrow(/browser preview/);
    expect(invoke).not.toHaveBeenCalled();
  });
});
