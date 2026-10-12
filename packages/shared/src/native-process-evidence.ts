import type { EvidenceSearchDates } from "./evidence-search-dates";
import type { WorkingCopyBinding } from "./working-copy";

/** Retained native process evidence never grants execution authority. */
export interface NativeTaskDefinition { taskId: string; version: string }
export interface NativeProcessDescriptor {
  requestId: string; projectId: string; originalProjectRevision: number;
  binding: WorkingCopyBinding; kind: "ptyShell" | "namedTask";
  canonicalCwd: string; program: string; args: string[];
  definition: NativeTaskDefinition | null;
  nativeServiceSessionId: string | null;
}
export interface NativeProcessIntent {
  format: number; descriptor: NativeProcessDescriptor; processRunId: string;
  projectLifecycleGeneration: number; coreInstance: string; coreGeneration: number;
  preparedAtMs: number; originalDescriptorDigest: string;
  retainedDescriptorDigest: string; descriptorRedacted: boolean; redactionVersion: number;
}
export type NativeProcessData =
  | { kind: "launchIssued" }
  | { kind: "spawnObserved"; startedAtMs: number }
  | { kind: "launchNotStarted" | "spawnFailed" | "observationUnknown"; detail: string }
  | { kind: "leaderExited"; startedAtMs: number; endedAtMs: number;
      durationMs: number; exitCode: number | null; signal: string | null };
export interface NativeProcessObservation {
  eventId: string; sequence: number;
  source: "nativeLauncher" | "nativeWaitid" | "packagedTaskHost";
  observedAtMs: number; recordedAtMs: number; data: NativeProcessData;
  detailRedacted: boolean; outputCoverage: "omitted";
  descendantSettlement: "unverified";
}
export interface NativeProcessReceipt {
  projectId: string; processRunId: string; commandId: string; eventId: string | null;
  revision: number; projectSequence: number; requestDigest: string;
  duplicate: boolean; executionAvailable: false;
}
export interface NativeProcessHistory {
  intent: NativeProcessIntent; receipt: NativeProcessReceipt;
  observations: NativeProcessObservation[]; liveCoreMatches: boolean;
  observationPending: boolean;
  phase: "prepared" | "launchIssued" | "spawnObserved" | "launchNotStarted"
       | "spawnFailed" | "leaderExited" | "unknown";
  executionAvailable: false;
}
export interface NativeProcessBatch {
  format: number; receipt: NativeProcessReceipt;
  intent: NativeProcessIntent | null; observation: NativeProcessObservation | null;
}
export interface NativeProcessPage {
  batches: NativeProcessBatch[]; nextRevision: number | null;
  throughRevision: number | null; hasMore: boolean; executionAvailable: false;
}
export type NativeProcessEvidenceRole = "intent" | "observation";
/** Exact historical native receipt, independent of provider conversation IDs. */
export interface NativeProcessEvidenceRef {
  projectId: string; processRunId: string; commandId: string;
  projectSequence: number; revision: number; eventId: string | null; requestDigest: string;
}
export interface NativeProcessEvidenceSearchRequest {
  recordedDates?: EvidenceSearchDates;
  projectId: string; query: string; processRunId: string | null;
  role: NativeProcessEvidenceRole | null; limit: number;
}
export interface NativeProcessEvidenceSearchHit {
  reference: NativeProcessEvidenceRef; role: NativeProcessEvidenceRole;
  recordedAt: string; preview: string; previewTruncated: boolean; retainedRedacted: boolean;
  outputOmitted: true; descendantUnverified: true; executionAvailable: false;
}
export interface NativeProcessEvidenceSearchResult {
  projectId: string; lifecycleGeneration: number; matches: NativeProcessEvidenceSearchHit[];
  hasMore: boolean; executionAvailable: false;
}
export interface NativeProcessEvidenceReadRequest { reference: NativeProcessEvidenceRef }
export interface NativeProcessEvidenceReadResult {
  projectId: string; lifecycleGeneration: number; reference: NativeProcessEvidenceRef;
  role: NativeProcessEvidenceRole; batch: NativeProcessBatch;
  outputOmitted: true; descendantUnverified: true; executionAvailable: false;
}
export interface NativeProcessEvidenceApi {
  searchNativeProcessEvidence(request: NativeProcessEvidenceSearchRequest): Promise<NativeProcessEvidenceSearchResult>;
  readNativeProcessEvidenceBatch(request: NativeProcessEvidenceReadRequest): Promise<NativeProcessEvidenceReadResult>;
}
export interface TerminalEvidence {
  requestId: string; processRunId: string; receipt: NativeProcessReceipt;
  persistence: "retained" | "pending"; pendingObservations: number;
  detail: string | null; executionAvailable: false;
}
export interface TerminalHistoryInput { projectId: string; processRunId: string }
/** Read only: absence is an unobserved request, never permission to dispatch. */
export interface TerminalRequestInspectInput { projectId: string; requestId: string }
/** A Stop acknowledgment is not a process/descendant settlement receipt. */
export interface TerminalRequestStopResult extends TerminalRequestInspectInput {
  found: boolean; stopRequested: boolean; executionAvailable: false;
}
export interface TerminalEvidencePageInput {
  projectId: string; afterRevision?: number | null;
  throughRevision?: number | null; limit: number; // 1..16
}
export interface TaskStartInput {
  requestId: string; sessionId: string; binding: WorkingCopyBinding;
  expectedProjectId: string; expectedProjectRevision: number;
  taskId: string; version: string;
}
export interface TaskStartResult {
  taskRunId: string; receipt: NativeProcessReceipt;
  persistence: "retained" | "pending"; duplicate: boolean; executionAvailable: false;
}

export interface TerminalStartInput {
  requestId: string; expectedProjectId: string; expectedProjectRevision: number;
  workingCopy?: WorkingCopyBinding; rows: number; cols: number;
}
