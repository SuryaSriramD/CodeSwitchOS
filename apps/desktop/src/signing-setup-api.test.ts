import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

describe("signing inspection IPC", () => {
  it("calls only the no-argument native read on explicit request", async () => {
    vi.mocked(isTauri).mockReturnValue(true);
    const result = { state: "metadataCompatibleUnverified", reasons: [], readOnly: true, keychainAcceptanceObserved: false, executionAvailable: false };
    vi.mocked(invoke).mockResolvedValue(result);
    const api = createCoordinatorApi(); expect(invoke).not.toHaveBeenCalled();
    await expect(api.inspectExperimentSigning()).resolves.toBe(result);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("inspect_experiment_signing");
  });
  it("preserves native failures without simulated signing facts", async () => {
    vi.mocked(isTauri).mockReturnValue(true); vi.mocked(invoke).mockRejectedValue("unavailable");
    await expect(createCoordinatorApi().inspectExperimentSigning()).rejects.toBe("unavailable");
    expect(invoke).toHaveBeenCalledExactlyOnceWith("inspect_experiment_signing");
  });
  it("rejects browser reads without invoking native commands", async () => {
    vi.mocked(isTauri).mockReturnValue(false);
    await expect(createCoordinatorApi().inspectExperimentSigning()).rejects.toThrow(/browser preview/);
    expect(invoke).not.toHaveBeenCalled();
  });
});
