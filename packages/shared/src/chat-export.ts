import type { CheckpointSearchSource } from "./checkpoint-search";
/** Portable exports retain evidence and never confer execution authority. */
export interface ChatExportTotals {
  events: number; normalizedBytes: number; capturedRawReferences: number;
  referencedRawBytes: number; omittedRaw: number; unavailableRaw: number; recoveredHistoricalEvents: number;
}
export interface ChatExportCoverage { domain: string; status: string; reason: string }
export interface ChatExportCheckpointSelector {
  conversationId: string; checkpointCommandId: string; expectedDigest: string;
  /** Exact search/read observation; absent retains the original selector format. */
  expectedSources?: { header: CheckpointSearchSource; handoff: CheckpointSearchSource | null };
}
export interface ChatExportCheckpointSelection {
  previewOperationId: string; codec: "codeswitchos.continuation-checkpoint.evidence.v1";
  count: number; selectors: ChatExportCheckpointSelector[]; normalizedBytes: number; digest: string;
  maxSelected: 16; maxNormalizedBytes: 1048576;
}
export interface ChatExportCheckpointProgress { afterIndex: number; normalizedBytes: number; digest: string }
export interface ChatExportMemorySelector { proposal: string; original: string; revision: number; candidate: { projectId: string; proposalId: string; version: number; candidateDigest: string } }
export interface ChatExportMemoryInput { activeSelectionRevision: number | null; controls: ChatExportMemorySelector[] }
export interface ChatExportMemorySelection extends ChatExportMemoryInput { previewOperationId: string; codec: "codeswitchos.learning-memory.evidence.v1"; count: number; normalizedBytes: number; digest: string; maxSelected: 17; maxNormalizedBytes: 1048576 }
export interface ChatExportMemoryProgress { afterIndex: number; normalizedBytes: number; digest: string }
export interface ChatExportPreviewSeal {
  format: string; projectId: string; lifecycleGeneration: number; throughSequence: number;
  totals: ChatExportTotals; evidenceDigest: string; previewDigest: string;
  checkpoints?: ChatExportCheckpointSelection;
  memory?: ChatExportMemorySelection;
  domainCoverage: ChatExportCoverage[]; omissions: string[];
}
export interface ChatExportSaveSeal {
  previewDigest: string; manifestSha256: string; manifestBytes: number; partCount: number;
  retainedBlobFiles: number; writtenBytes: number; fileName: string;
}
export interface ChatExportProgress {
  checkpoints?: ChatExportCheckpointProgress;
  memory?: ChatExportMemoryProgress;
  revision: number; afterSequence: number; totals: ChatExportTotals; evidenceDigest: string;
  writtenBytes: number; partCount: number; retainedBlobFiles: number;
}
export type ChatExportPhase =
  | { phase: "preparing" | "choosingDestination" | "writing" | "cancelRequested" }
  | { phase: "ready"; seal: ChatExportPreviewSeal }
  | { phase: "saved"; seal: ChatExportSaveSeal }
  | { phase: "cancelled"; partial: boolean }
  | { phase: "failed" | "interrupted"; reason: string; partial: boolean };
export type ChatExportOperation = ChatExportPhase & {
  operationId: string; controlRevision: number; projectId: string; lifecycleGeneration: number;
  checkpoints?: ChatExportCheckpointSelection;
  memory?: ChatExportMemorySelection;
  operationKind: "preview" | "save"; watermark: number; progress: ChatExportProgress;
  domainCoverage: ChatExportCoverage[]; omissions: string[]; fileName: string | null; executionAvailable: false;
};
export interface ChatExportContext {
  projectId: string; lifecycleGeneration: number; available: boolean;
  domainCoverage: ChatExportCoverage[]; omissions: string[]; executionAvailable: false;
}
export interface ChatExportPreviewRequest { requestId: string; expectedRevision: 0; projectId: string; expectedLifecycleGeneration: number }
export interface ChatExportCheckpointRequest extends ChatExportPreviewRequest { checkpoints: ChatExportCheckpointSelector[] }
export interface ChatExportMemoryRequest extends ChatExportPreviewRequest, ChatExportMemoryInput {}
export interface ChatExportSaveRequest extends ChatExportPreviewRequest { previewOperationId: string; expectedPreviewRevision: number; previewDigest: string }
export interface ChatExportInspectRequest { projectId: string; operationId: string }
export interface ChatExportCancelRequest extends ChatExportInspectRequest { requestId: string; expectedRevision: number }
export interface ChatExportListRequest { projectId: string; afterOperationId: string | null; throughOperationId: string | null; limit: number }
export interface ChatExportPage {
  projectId: string; lifecycleGeneration: number; operations: ChatExportOperation[];
  nextOperationId: string | null; throughOperationId: string | null; hasMore: boolean; executionAvailable: false;
}
export interface ChatExportApi {
  getChatExportContext(request: { projectId: string }): Promise<ChatExportContext>;
  listChatExportOperations(request: ChatExportListRequest): Promise<ChatExportPage>;
  previewMemoryExport?(request: ChatExportMemoryRequest): Promise<ChatExportOperation>;
  previewCheckpointExport?(request: ChatExportCheckpointRequest): Promise<ChatExportOperation>;
  previewChatExport(request: ChatExportPreviewRequest): Promise<ChatExportOperation>;
  saveChatExport(request: ChatExportSaveRequest): Promise<ChatExportOperation>;
  inspectChatExport(request: ChatExportInspectRequest): Promise<ChatExportOperation | null>;
  cancelChatExport(request: ChatExportCancelRequest): Promise<ChatExportOperation>;
}
