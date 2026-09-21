import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

describe("read-only supervisor history IPC", () => {
  it("makes only the explicit read and never falls back to simulated status", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("unavailable");
    const api = createCoordinatorApi();
    const request = { selection: { expectedProjectId: "project", expectedTeamId: "team", expectedSelectionRevision: 1 }, expectedTeamRevision: 3, targetAssignmentId: null, after: null, limit: 8 };
    expect(invoke).not.toHaveBeenCalled(); await expect(api.getSupervisorInstructions(request)).rejects.toBe("unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("get_supervisor_instructions", { request });
    vi.mocked(isTauri).mockReturnValue(false); await expect(createCoordinatorApi().getSupervisorInstructions(request)).rejects.toThrow(/browser preview/);
    expect(invoke).toHaveBeenCalledOnce();
  });
});
