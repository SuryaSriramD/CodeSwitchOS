import type { DependencyInputsApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createDependencyInputsApi(invoke: Invoke | null): DependencyInputsApi {
  const call = <T>(command: string, request?: unknown): Promise<T> =>
    invoke
      ? invoke<T>(command, request === undefined ? undefined : { request })
      : Promise.reject(new Error("Exact artifact consumption requires the native desktop app. Browser preview cannot prepare or select dependency inputs."));
  return {
    getDependencyInputs: (r) => call("get_dependency_inputs", r),
    getDependencyArtifacts: (r) => call("get_dependency_artifacts", r),
    changeDependencyInput: (r) => call("change_dependency_input", r),
    getDependencyInputReceipt: (r) => call("get_dependency_input_receipt", r),
    prepareDependencyWorkspace: (r) => call("prepare_dependency_workspace", r),
    getDependencyWorkspaceOwners: () => call("get_dependency_workspace_owners"),
    retryDependencyWorkspaceAck: (r) => call("retry_dependency_workspace_ack", r),
  };
}
