import type { Provider } from "./index";

/** Durable observations are evidence only; none of these references grants execution. */
export interface ChatEvidenceIdentity {
  projectId: string; conversationId: string; turnId: string; originatingRequestId: string;
  runId: string | null; provider: Provider; nativeSessionId: string | null;
  accountBinding: string | null; runtimeVersion: string | null; runtimeFingerprint: string | null;
  requestedModel: string | null; effectiveModel: string | null;
  requestedEffort: string | null; effectiveEffort: string | null; admissionId: string | null;
}
export interface ChatJournalSource {
  projectionKey: string; commandId: string; revision: number;
  snapshotSha256: string; entrySha256: string;
  conversationIndex: number; turnIndex: number; entryIndex: number;
  legacyEventSequence: number | null; omissions: string[];
}
/** Counts and hashes of native transport bytes; no parsed task or writer outcome. */
export interface NativeTransportStream { bytes: number; chunks: number; digest: string }
export type NativeTransportCleanup = { state: "pending" | "failed" } | { state: "drained"; streamComplete: boolean; captureComplete: boolean; cancelled: boolean; timedOut: boolean };
export interface NativeTransportObservation {
  format: 1; batchSequence: number; batchDigest: string;
  stdout: NativeTransportStream; stderr: NativeTransportStream;
  exitObserved: boolean; exitCode: number | null; exitSignal: number | null;
  cleanup: NativeTransportCleanup;
}
export type ChatEvidenceData =
  | { kind: "nativeTransportBatch"; observation: NativeTransportObservation }
  | { kind: "userMessage"; text: string }
  | { kind: "assistantMessage"; text: string; complete: boolean }
  | { kind: "providerObservation"; name: string; summary: string }
  | { kind: "providerCommandResult"; command: string; output: string; exit_code: number | null }
  | { kind: "fileObservation"; summary: string; paths: string[] }
  | { kind: "turnStatus"; phase: string; detail: string | null }
  | { kind: "checkpointReference"; reference: string }
  | { kind: "historicalSnapshot"; source: ChatJournalSource; entry_kind: string; text: string };
export type ChatRawEvidence =
  | { status: "captured"; blob: { hash: string; size: number }; redacted: boolean; redaction_version: number }
  | { status: "omitted" | "unavailable"; reason: string };
export interface ChatEvidenceEvent {
  format: 1 | 2; commandId: string; eventId: string; conversationSequence: number;
  identity: ChatEvidenceIdentity; sourceEventId: string | null;
  coreInstance: string; coreGeneration: number; recordedAt: string;
  data: ChatEvidenceData; normalizedRedacted: boolean; raw: ChatRawEvidence;
}
export interface ChatEvidenceReceipt {
  projectId: string; conversationId: string; commandId: string; revision: number;
  firstConversationSequence: number; lastConversationSequence: number;
  requestDigest: string; duplicate: boolean;
}
export interface ChatArchivePageRequest {
  projectId: string; conversationId: string;
  afterRevision: number | null; throughRevision: number | null; limit: number;
}
export interface ChatArchivePage {
  batches: { receipt: ChatEvidenceReceipt; events: ChatEvidenceEvent[] }[];
  nextRevision: number | null; throughRevision: number | null;
  hasMore: boolean; executionAvailable: false;
}
export interface ChatArchiveEventRequest {
  projectId: string; conversationId: string; commandId: string; eventId: string;
}
export type ChatEvidenceKind = ChatEvidenceData["kind"];
export interface ChatEvidenceSearchRequest {
  projectId: string; query: string; conversationId: string | null;
  provider: Provider | null; kind: ChatEvidenceKind | null; limit: number;
}
export interface ChatEvidenceSearchHit {
  commandId: string; eventId: string; identity: ChatEvidenceIdentity; kind: ChatEvidenceKind;
  recordedAt: string; conversationSequence: number; preview: string; previewTruncated: boolean;
  normalizedRedacted: boolean; raw: ChatRawEvidence; omissions: string[];
}
export interface ChatEvidenceSearchResult {
  projectId: string; lifecycleGeneration: number; matches: ChatEvidenceSearchHit[];
  hasMore: boolean; executionAvailable: false;
}
export interface ChatEvidenceReadResult {
  projectId: string; lifecycleGeneration: number; event: ChatEvidenceEvent; executionAvailable: false;
}
export interface ChatArchiveBackfillProgress {
  format: 1; revision: number; throughJournalRevision: number; afterJournalRevision: number;
  source: { commandId: string; revision: number; snapshotSha256: string; conversation: number; turn: number; entry: number } | null;
  recoveredObservations: number; repeatedSnapshots: number; emptyConversationSnapshots: number;
  unrepresentedJournalRevisions: number; deletedProjectSnapshotEntries: number;
  complete: boolean; executionAvailable: false;
}
export interface ChatArchiveApi {
  searchChatEvidence(request: ChatEvidenceSearchRequest): Promise<ChatEvidenceSearchResult>;
  readChatEvidenceEvent(request: ChatArchiveEventRequest): Promise<ChatEvidenceReadResult>;
  readDirectChatArchivePage(request: ChatArchivePageRequest): Promise<ChatArchivePage>;
  readDirectChatArchiveRaw(request: ChatArchiveEventRequest): Promise<unknown>;
  getDirectChatArchiveBackfill(): Promise<ChatArchiveBackfillProgress | null>;
  advanceDirectChatArchiveBackfill(request: { limit: number }): Promise<ChatArchiveBackfillProgress>;
}
