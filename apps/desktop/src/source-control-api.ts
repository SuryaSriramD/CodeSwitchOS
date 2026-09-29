import type { SourceControlApi, ScmStatus, ScmDiff, ScmOperation } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createSourceControlApi(invoke: Invoke | null): SourceControlApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Source control requires the native desktop app and a registered local Git project."));
  return {
    getSourceControlStatus: request => call<ScmStatus>("get_source_control_status", request),
    getSourceControlDiff: request => call<ScmDiff>("get_source_control_diff", request),
    startSourceControlOperation: request => call<ScmOperation>("start_source_control_operation", request),
    getSourceControlOperation: request => call<ScmOperation | null>("get_source_control_operation", request),
  };
}
