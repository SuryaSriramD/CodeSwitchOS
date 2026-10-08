import type { FileEvidenceReadResult, FileEvidenceSearchRequest, FileEvidenceSearchResult } from "@codeswitchos/shared";
export { id, snapshot } from "./native-check-evidence-test-fixtures";
import { id } from "./native-check-evidence-test-fixtures";
export const request: FileEvidenceSearchRequest = { projectId: id(1), query: "result.txt", requestId: null, phase: null, limit: 20 };
export function exact(): FileEvidenceReadResult {
  return { projectId: id(1), lifecycleGeneration: 0, observation: {
    reference: { format: 1, projectId: id(1), requestId: id(2), originalCommandId: `file-entry:${id(2)}:${id(1)}:${"a".repeat(64)}:3`, eventId: id(3), eventSequence: 5, revision: 3, sourceDigest: "b".repeat(64) },
    recordedAt: "2026-10-08T12:00:00Z", action: "createFile", path: "result.txt", destination: null, workingCopyId: "original", phase: "completed", detail: null, originallyRetainedWriteFence: true, executionAvailable: false,
  }, omissions: ["File contents and current ownership are not inferred."], executionAvailable: false };
}
export function results(): FileEvidenceSearchResult { const value = exact(); return { projectId: value.projectId, lifecycleGeneration: value.lifecycleGeneration, matches: [value.observation], hasMore: false, omissions: value.omissions, executionAvailable: false }; }
