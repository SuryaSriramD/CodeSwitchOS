import { describe, expect, it, vi } from "vitest";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { createCoordinatorApi } from "./api";
import { createNativeExperimentApi } from "./native-experiment-api";
import { digest, history, id, view } from "./native-experiment-test-fixtures";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), isTauri: vi.fn() }));

describe("explicit native experiment IPC", () => {
  it("maps all six native operations to exact v1 request wrappers and no-arg reads", async () => {
    vi.mocked(isTauri).mockReturnValue(true); const api = createCoordinatorApi(); expect(invoke).not.toHaveBeenCalled();
    const prepare = { commandId: id(1), expectedCapacityRevision: 0 as const };
    const positive = { experimentId: id(2), commandId: id(3), expectedIntentRevision: 1 as const, expectedIntentDigest: digest(10) };
    const restricted = { ...positive, commandId: id(4), expectedPositiveRevision: 2 as const, expectedPositiveDigest: digest(12) };
    vi.mocked(invoke).mockResolvedValue(view()); await api.prepareNativeExperiment(prepare);
    expect(invoke).toHaveBeenLastCalledWith("prepare_native_experiment", { request: prepare });
    vi.mocked(invoke).mockResolvedValue(view("positiveRunning", 6)); await api.runExperimentPositiveControl(positive);
    expect(invoke).toHaveBeenLastCalledWith("run_experiment_positive_control", { request: positive });
    vi.mocked(invoke).mockResolvedValue(view("restrictedRunning", 8)); await api.runExperimentRestrictedCanary(restricted);
    expect(invoke).toHaveBeenLastCalledWith("run_experiment_restricted_canary", { request: restricted });
    vi.mocked(invoke).mockResolvedValue(null); await expect(api.getNativeExperimentStatus()).resolves.toBeNull();
    expect(invoke).toHaveBeenLastCalledWith("get_native_experiment_status");
    vi.mocked(invoke).mockResolvedValue(history()); await api.getNativeExperimentHistory();
    expect(invoke).toHaveBeenLastCalledWith("get_native_experiment_history");
    vi.mocked(invoke).mockResolvedValue(view("stopped", 10)); await api.stopNativeExperiment({ experimentId: id(2) });
    expect(invoke).toHaveBeenLastCalledWith("stop_native_experiment", { request: { experimentId: id(2) } }); expect(invoke).toHaveBeenCalledTimes(6);
  });
  it("browser methods reject without native calls and malformed requests never invoke", async () => {
    vi.mocked(isTauri).mockReturnValue(false); const browser = createCoordinatorApi();
    const calls = [() => browser.getNativeExperimentStatus(), () => browser.getNativeExperimentHistory(), () => browser.prepareNativeExperiment({ commandId: id(1), expectedCapacityRevision: 0 }), () => browser.stopNativeExperiment({ experimentId: id(2) })];
    for (const call of calls) await expect(call()).rejects.toThrow(/browser preview/); expect(invoke).not.toHaveBeenCalled();
    const native = createNativeExperimentApi(vi.mocked(invoke)); await expect(native.stopNativeExperiment({ experimentId: "bad" })).rejects.toThrow(/could not be verified/); expect(invoke).not.toHaveBeenCalled();
  });
  it("preserves native failures and rejects malformed responses without fallback", async () => {
    const native = createNativeExperimentApi(vi.mocked(invoke)); vi.mocked(invoke).mockRejectedValue("uncertain"); await expect(native.getNativeExperimentStatus()).rejects.toBe("uncertain");
    vi.mocked(invoke).mockResolvedValue({ ...view(), executionAvailable: true }); await expect(native.getNativeExperimentStatus()).rejects.toThrow(/could not be verified/);
    vi.mocked(invoke).mockResolvedValue({ ...history(), arbitraryPath: "/outside" }); await expect(native.getNativeExperimentHistory()).rejects.toThrow(/could not be verified/);
  });
});
