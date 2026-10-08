import type { NativeCheckEvidenceApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** Construction performs no reads, process launches, or receipt recovery. */
export function createNativeCheckEvidenceApi(invoke: Invoke | null): NativeCheckEvidenceApi {
  const read = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Native check evidence requires the desktop app."));
  return {
    searchNativeCheckEvidence: request => read("search_native_check_evidence", request),
    readNativeCheckEvidence: request => read("read_native_check_evidence", request),
  };
}
