import type { LearningCandidateRef, LearningScope } from "./learning";
export type MemoryOperation = { kind: "enable" | "disable" | "pin" | "unpin" | "reject" | "expire" | "delete" } | { kind: "supersede"; replacement: LearningCandidateRef } | { kind: "rollback"; revision: number };
export interface MemoryControl {
  format: 1; revision: number; original: string; project: string; proposal: string; candidate: LearningCandidateRef;
  stage: { commandId: string; eventId: string; eventSequence: number; revision: number };
  metadata: { hash: string; size: number }; resources: { hash: string; size: number }[];
  selectionRevision: number; selectionDigest: string; lifecycleGeneration: number; lifecycleRevision: number;
  operation: MemoryOperation; state: { status: "enabled" | "disabled" | "rejected" | "expired" | "deleted" | "superseded"; pinned: boolean; supersededBy: LearningCandidateRef | null };
  previousDigest: string | null; guards: { key: string; expectedRevision: number }[];
}
export interface MemoryView { project: string; proposal: string; record: MemoryControl | null; selectionRevision: number | null; unavailable: boolean; inferenceAvailable: false; omissions: string[] }
export interface MemoryHistory { project: string; proposal: string; currentRevision: number; nextBefore: number | null; records: MemoryControl[]; historicalDataOnly: true }
export type MemoryMetadataOperation =
 | { kind: "inspect"; scope: LearningScope; candidate: LearningCandidateRef }
 | { kind: "change"; request: { original: string; scope: LearningScope; candidate: LearningCandidateRef; expectedRevision: number; expectedSelectionRevision: number; operation: MemoryOperation } }
 | { kind: "history"; scope: LearningScope; candidate: LearningCandidateRef; before: number | null; limit: number }
 | { kind: "original"; scope: LearningScope; candidate: LearningCandidateRef; original: string };
export interface MemoryMetadataRequest { requestId: string; operation: MemoryMetadataOperation }
export type MemoryMetadataResult = { kind: "view"; value: MemoryView } | { kind: "history"; value: MemoryHistory };
export interface MemoryMetadataView { requestId: string; project: string; stopped: boolean; returned: boolean; joined: boolean; recoveryRequired: boolean; result: MemoryMetadataResult | null; error: string | null; publication: string | null }
export interface LearningMemoryApi {
 submitLearningMemoryMetadata(request: MemoryMetadataRequest): Promise<MemoryMetadataView>;
 getLearningMemoryMetadataStatus(requestId: string): Promise<MemoryMetadataView>;
 listLearningMemoryMetadata(): Promise<MemoryMetadataView[]>;
 stopLearningMemoryMetadata(requestId: string): Promise<void>;
 acknowledgeLearningMemoryMetadata(requestId: string, publication: string): Promise<void>;
}
