import type { NativeCheckEvidenceReadResult, NativeCheckEvidenceSearchRequest, NativeCheckEvidenceSearchResult } from "@codeswitchos/shared";
import { id, snapshot } from "./project-history-test-fixtures";
export { id, snapshot };
export const request: NativeCheckEvidenceSearchRequest = { projectId: id(1), query: "merged", batchId: null, outcome: null, limit: 20 };
export function exact(): NativeCheckEvidenceReadResult {
  return {
    projectId: id(1), lifecycleGeneration: 0,
    reference: { format: 1, projectId: id(1), batchId: id(2), commandId: `integration-check:${id(2)}:003`, eventId: id(3), eventSequence: 20, revision: 3, sourceDigest: "a".repeat(64) },
    recordedAt: "2026-10-08T01:00:00Z", title: "Merged input check", purpose: "Verify merged inputs",
    program: "/bin/sh", arguments: ["-c", "test -f source.txt"], relativeCwd: ".", checkId: id(4), definitionRevision: 2, definitionDigest: "b".repeat(64),
    runtimeId: id(5), runtimeDigest: "c".repeat(64), syntheticRuntime: true,
    result: { index: 0, actionId: id(6), dispatchId: id(7), runnerInstance: id(8), launchDigest: "d".repeat(64), outcome: "exitZero", reason: "processExited", exitCode: 0, signal: null, output: { hash: "e".repeat(64), size: 42 }, rawOutputDigest: "f".repeat(64), outputComplete: true, discardedBytes: 0, treeUnchanged: true, currentInputs: true, descendantQuiescenceVerified: false, workspaceReconciled: false, candidateValidated: false },
    omissions: ["Output references retained, not output bodies."], executionAvailable: false,
  };
}
export function results(): NativeCheckEvidenceSearchResult {
  const e = exact();
  return { projectId: e.projectId, lifecycleGeneration: e.lifecycleGeneration, matches: [{ reference: e.reference, recordedAt: e.recordedAt, title: e.title, preview: "Retained merged input check", previewTruncated: false, outcome: e.result.outcome, syntheticRuntime: e.syntheticRuntime, executionAvailable: false }], hasMore: false, omissions: ["Unattributed legacy records are omitted."], executionAvailable: false };
}
