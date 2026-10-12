import type { LearningNativePin, LearningScope } from "./learning";
export interface ReviewSettingsRequest { scope: LearningScope; commandId: string; expectedRevision: number; enabled: boolean }
export interface ReviewSettings { format: 1; project: string; revision: number; enabled: boolean; originalRequest: ReviewSettingsRequest | null }
export type ReviewPhase = "queued" | "cancelled" | "attemptReserved" | "submissionUnknown" | "proposalAvailable" | "rejected" | "expired";
export interface ReviewJob {
  format: 1; original: string; project: string; revision: number; sequence: number;
  lifecycleGeneration: number; settingsRevision: number; queuedAtMs: number; evidenceDigest: string;
  evidence: { pin: LearningNativePin; sourceDigest: string; redactedDigest: string; redactedContext: string; omissions: string[] };
  attempt?: { original: string; manifestDigest: string; settingsRevision: number; lifecycleGeneration: number; policyDigest: string; reservedAtMs: number; admission?: Record<string, unknown> };
  phase: ReviewPhase; attempts: number; deadlineSeconds: 120; executionAvailable: false;
}
export interface ReviewQueue {
  project: string; settings: ReviewSettings | null; jobs: ReviewJob[]; after: number;
  upperBound: number; hasMore: boolean; quotaRemaining: number | null; executionAvailable: false; omissions: string[];
}
export type ReviewMetadataOperation =
  | { kind: "history"; request: { project: string; after: number; upperBound: number | null; limit: number } }
  | { kind: "settings"; request: ReviewSettingsRequest }
  | { kind: "cancel"; request: { project: string; original: string; expectedRevision: number; commandId: string } };
export interface ReviewMetadataRequest { requestId: string; operation: ReviewMetadataOperation }
export type ReviewMetadataResult = { kind: "history"; value: ReviewQueue } | { kind: "settings"; value: ReviewSettings } | { kind: "cancel"; value: ReviewJob };
export interface ReviewMetadataView {
  requestId: string; project: string; stopped: boolean; returned: boolean; joined: boolean;
  recoveryRequired: boolean; result: ReviewMetadataResult | null; error: string | null; publication: string | null;
}
export interface LearningReviewApi {
  submitLearningReviewMetadata(request: ReviewMetadataRequest): Promise<ReviewMetadataView>;
  getLearningReviewMetadataStatus(requestId: string): Promise<ReviewMetadataView>;
  listLearningReviewMetadata(): Promise<ReviewMetadataView[]>;
  stopLearningReviewMetadata(requestId: string): Promise<void>;
  acknowledgeLearningReviewMetadata(requestId: string, publication: string): Promise<void>;
}
