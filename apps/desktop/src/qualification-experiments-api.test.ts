import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));
describe("qualification experiment status IPC", () => {
  it("sends a no-argument read and never falls back to simulated status", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("native unavailable");
    const api = createCoordinatorApi(); expect(invoke).not.toHaveBeenCalled();
    await expect(api.getQualificationExperiments()).rejects.toBe("native unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_qualification_experiments");
  });
  it("rejects browser preview without invoking native code", async () => {
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().getQualificationExperiments()).rejects.toThrow(/browser preview/);
    expect(invoke).not.toHaveBeenCalled();
  });
});
