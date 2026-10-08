import type { FileEvidenceApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args: Record<string, unknown>) => Promise<T>;
export function createFileEvidenceApi(invoke: Invoke | null): FileEvidenceApi {
  async function read<T>(command: string, request: unknown): Promise<T> {
    if (!invoke) throw new Error("Saved file evidence requires the native desktop app.");
    return invoke<T>(command, { request });
  }
  return {
    searchFileEvidence: request => read("search_file_evidence", request),
    readFileEvidence: request => read("read_file_evidence", request),
  };
}
