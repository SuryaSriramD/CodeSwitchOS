import type { Provider } from "./index";
/** Exact observations only. References carry no execution or lasting read grant. */
export interface CheckpointSearchSource {
  epoch: string; revision: string; lifecycleRevision: string;
  canonicalBodySha256: string; canonicalBodyBytes: string;
}
export interface CheckpointSearchReference {
  projectId: string; conversationId: string; checkpointCommandId: string; expectedDigest: string;
  headerSource: CheckpointSearchSource; handoffSource: CheckpointSearchSource | null;
}
export interface CheckpointSearchRequest {
  projectId: string; query: string; provider: Provider | null; conversationId: string | null;
  cursor: string | null; limit: number;
}
export interface CheckpointSearchHit { title: string; provider: Provider; reference: CheckpointSearchReference }
export interface CheckpointSearchPage {
  projectId: string; inspectedConversations: number; unavailableConversations: number;
  matches: CheckpointSearchHit[]; nextCursor: string | null;
  titleOnly: true; discoveryComplete: false; executionAvailable: false;
}
export type CheckpointSearchObservation = { state: "available"; page: CheckpointSearchPage }
  | { state: "unavailable"; reason: string };
export interface CheckpointSearchApi {
  searchCheckpointEvidence(request: CheckpointSearchRequest): Promise<unknown>;
  readSearchedCheckpointEvidence(request: { reference: CheckpointSearchReference }): Promise<unknown>;
}
