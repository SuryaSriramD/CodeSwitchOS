import type { EvidenceSearchDates } from "./evidence-search-dates";
import type { ManagedProbeStopReason } from "./managed-runtime-probe";

export type NativeCheckOutcome = "exitZero" | "exitNonzero" | "interrupted" | "unknown";
/** An immutable historical observation, never authority to execute a check. */
export interface NativeCheckEvidenceRef {
  format: 1; projectId: string; batchId: string; commandId: string;
  eventId: string; eventSequence: number; revision: number; sourceDigest: string;
}
export interface NativeCheckEvidenceSearchRequest {
  recordedDates?: EvidenceSearchDates;
  projectId: string; query: string; batchId: string | null;
  outcome: NativeCheckOutcome | null; limit: number;
}
export interface NativeCheckEvidenceSearchHit {
  reference: NativeCheckEvidenceRef; recordedAt: string; title: string; preview: string;
  previewTruncated: boolean; outcome: NativeCheckOutcome; syntheticRuntime: boolean;
  executionAvailable: false;
}
export interface NativeCheckEvidenceSearchResult {
  projectId: string; lifecycleGeneration: number; matches: NativeCheckEvidenceSearchHit[];
  hasMore: boolean; omissions: string[]; executionAvailable: false;
}
export interface NativeCheckResult {
  index: number; actionId: string; dispatchId: string; runnerInstance: string;
  launchDigest: string; outcome: NativeCheckOutcome; reason: ManagedProbeStopReason | null;
  exitCode: number | null; signal: number | null; output: { hash: string; size: number } | null;
  rawOutputDigest: string | null; outputComplete: boolean; discardedBytes: number;
  treeUnchanged: boolean; currentInputs: boolean; descendantQuiescenceVerified: boolean;
  workspaceReconciled: boolean; candidateValidated: boolean;
}
export interface NativeCheckEvidenceReadRequest { reference: NativeCheckEvidenceRef }
export interface NativeCheckEvidenceReadResult {
  projectId: string; lifecycleGeneration: number; reference: NativeCheckEvidenceRef;
  recordedAt: string; title: string; purpose: string; program: string; arguments: string[];
  relativeCwd: string; checkId: string; definitionRevision: number; definitionDigest: string;
  runtimeId: string; runtimeDigest: string; syntheticRuntime: boolean;
  result: NativeCheckResult; omissions: string[]; executionAvailable: false;
}
export interface NativeCheckEvidenceApi {
  searchNativeCheckEvidence(request: NativeCheckEvidenceSearchRequest): Promise<NativeCheckEvidenceSearchResult>;
  readNativeCheckEvidence(request: NativeCheckEvidenceReadRequest): Promise<NativeCheckEvidenceReadResult>;
}
