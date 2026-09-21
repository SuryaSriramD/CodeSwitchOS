import type { NativeExperimentApi } from "@codeswitchos/shared";
import { validateNativeExperimentHistory, validateNativeExperimentView, validatePositiveRequest, validatePrepareRequest, validateRestrictedRequest, validateStopRequest } from "./native-experiment-validation";

type Invoke = (command: string, args?: Record<string, unknown>) => Promise<unknown>;
/** No calls on construction; no browser fallback or automatic mutation/retry. */
export function createNativeExperimentApi(invoke: Invoke | null): NativeExperimentApi {
  const call = (command: string, args?: Record<string, unknown>) => {
    if (!invoke) return Promise.reject(new Error("Native experiment controls are unavailable in browser preview."));
    return args === undefined ? invoke(command) : invoke(command, args);
  };
  return {
    prepareNativeExperiment: async request => validateNativeExperimentView(await call("prepare_native_experiment", { request: validatePrepareRequest(request) })),
    runExperimentPositiveControl: async request => validateNativeExperimentView(await call("run_experiment_positive_control", { request: validatePositiveRequest(request) })),
    runExperimentRestrictedCanary: async request => validateNativeExperimentView(await call("run_experiment_restricted_canary", { request: validateRestrictedRequest(request) })),
    getNativeExperimentStatus: async () => { const value = await call("get_native_experiment_status"); return value === null ? null : validateNativeExperimentView(value); },
    getNativeExperimentHistory: async () => validateNativeExperimentHistory(await call("get_native_experiment_history")),
    stopNativeExperiment: async request => validateNativeExperimentView(await call("stop_native_experiment", { request: validateStopRequest(request) })),
  };
}
