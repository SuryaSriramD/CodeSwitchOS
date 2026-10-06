import type { NativeProcessEvidenceApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** Construction performs no reads, process launches, or receipt recovery. */
export function createNativeProcessEvidenceApi(invoke: Invoke | null): NativeProcessEvidenceApi {
  const read = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Native process evidence requires the desktop app."));
  return {
    searchNativeProcessEvidence: request => read("search_native_process_evidence", request),
    readNativeProcessEvidenceBatch: request => read("read_native_process_evidence_batch", request),
  };
}
