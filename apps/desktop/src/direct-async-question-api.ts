import type { ChatArchiveEventRequest } from "@codeswitchos/shared";

/** Exact historical evidence only. These values never revive a pending RPC. */
export interface DirectQuestionEvidenceGroup {
  identity: string;
  projectId: string;
  conversationId: string;
  turnId: string;
  originatingRequestId: string;
  runId: string;
  nativeThreadId: string;
  nativeTurnId: string;
  itemId: string;
  messageSequence: number;
  recordedAt: string;
  workingCopy: { projectId: string; workingCopyId: string; rootGeneration: string };
  lifecycleGeneration: number;
  rawEvidence: ChatArchiveEventRequest;
  assistantEvidence: ChatArchiveEventRequest;
  questions: { title: string; options: string[] | null }[];
  executionAvailable: false;
}
export interface DirectQuestionPageRequest {
  projectId: string;
  conversationId: string;
  afterRevision: number | null;
  throughRevision: number | null;
  limit: number;
}
export interface DirectQuestionPage {
  projectId: string;
  conversationId: string;
  groups: DirectQuestionEvidenceGroup[];
  nextRevision: number | null;
  throughRevision: number | null;
  hasMore: boolean;
  unavailableCount: number;
  coverage: "exactDeliveredHistoricalQuestions";
  executionAvailable: false;
}
export interface DirectQuestionReadRequest {
  projectId: string;
  conversationId: string;
  turnId: string;
  rawEvidence: ChatArchiveEventRequest;
  assistantEvidence: ChatArchiveEventRequest;
  expectedIdentity: string;
}
