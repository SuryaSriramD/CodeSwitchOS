import type { EvidenceSearchDates } from "./evidence-search-dates";
/** Historical native filesystem observations; no field authorizes replay. */
export type FileEvidencePhase = "prepared" | "running" | "completed" | "rejected" | "unknown";
export type FileEvidenceAction = "createFile" | "createDirectory" | "rename" | "trash";
export interface FileEvidenceRef {
  format: 1; projectId: string; requestId: string; originalCommandId: string;
  eventId: string; eventSequence: number; revision: number; sourceDigest: string;
}
export interface FileEvidenceObservation {
  reference: FileEvidenceRef; recordedAt: string; action: FileEvidenceAction; path: string;
  destination: string | null; workingCopyId: string; phase: FileEvidencePhase; detail: string | null;
  originallyRetainedWriteFence: boolean; executionAvailable: false;
}
export interface FileEvidenceSearchRequest {
  recordedDates?: EvidenceSearchDates;
  projectId: string; query: string; requestId: string | null; phase: FileEvidencePhase | null; limit: number;
}
export interface FileEvidenceSearchResult {
  projectId: string; lifecycleGeneration: number; matches: FileEvidenceObservation[];
  hasMore: boolean; omissions: string[]; executionAvailable: false;
}
export interface FileEvidenceReadRequest { reference: FileEvidenceRef }
export interface FileEvidenceReadResult {
  projectId: string; lifecycleGeneration: number; observation: FileEvidenceObservation;
  omissions: string[]; executionAvailable: false;
}
export interface FileEvidenceApi {
  searchFileEvidence(request: FileEvidenceSearchRequest): Promise<FileEvidenceSearchResult>;
  readFileEvidence(request: FileEvidenceReadRequest): Promise<FileEvidenceReadResult>;
}
