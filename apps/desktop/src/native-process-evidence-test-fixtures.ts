import type { NativeProcessEvidenceReadResult, NativeProcessEvidenceRole, NativeProcessEvidenceSearchRequest, NativeProcessEvidenceSearchResult } from "@codeswitchos/shared";
import { id, snapshot } from "./project-history-test-fixtures";

export { id, snapshot };
export const request: NativeProcessEvidenceSearchRequest = { projectId: id(1), query: "shell", processRunId: null, role: null, limit: 20 };
export function exact(role: NativeProcessEvidenceRole = "observation"): NativeProcessEvidenceReadResult {
  const reference = { projectId: id(1), processRunId: id(2), commandId: role === "intent" ? id(3) : id(4), projectSequence: role === "intent" ? 1 : 4, revision: role === "intent" ? 1 : 4, eventId: role === "intent" ? null : id(4), requestDigest: "a".repeat(64) };
  return { projectId: id(1), lifecycleGeneration: 0, reference, role, batch: {
    format: 1, receipt: { ...reference, duplicate: false, executionAvailable: false },
    intent: role === "intent" ? { format: 1, descriptor: { requestId: id(3), projectId: id(1), originalProjectRevision: 7, binding: { projectId: id(1), workingCopyId: "original", rootGeneration: "c".repeat(64) }, kind: "ptyShell", canonicalCwd: "/projects/first", program: "/bin/zsh", args: ["-l"], definition: null, nativeServiceSessionId: null }, processRunId: id(2), projectLifecycleGeneration: 0, coreInstance: id(5), coreGeneration: 1, preparedAtMs: 1000, originalDescriptorDigest: "a".repeat(64), retainedDescriptorDigest: "a".repeat(64), descriptorRedacted: false, redactionVersion: 1 } : null,
    observation: role === "observation" ? { eventId: id(4), sequence: 3, source: "nativeWaitid", observedAtMs: 1500, recordedAtMs: 1600, data: { kind: "leaderExited", startedAtMs: 1100, endedAtMs: 1500, durationMs: 400, exitCode: 0, signal: null }, detailRedacted: false, outputCoverage: "omitted", descendantSettlement: "unverified" } : null,
  }, outputOmitted: true, descendantUnverified: true, executionAvailable: false };
}
export function results(role: NativeProcessEvidenceRole = "observation"): NativeProcessEvidenceSearchResult {
  return { projectId: id(1), lifecycleGeneration: 0, matches: [{ reference: exact(role).reference, role, recordedAt: "2026-10-06T01:00:00Z", preview: role === "intent" ? "Retained shell launch" : "Retained leader exit", previewTruncated: false, retainedRedacted: false, outputOmitted: true, descendantUnverified: true, executionAvailable: false }], hasMore: false, executionAvailable: false };
}
