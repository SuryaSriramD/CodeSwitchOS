import type { Provider } from "./index";

export interface ConversationListRequest {
  expectedProjectId: string;
  expectedProjectRevision: number;
}
export type ConversationOperation =
  | { kind: "create"; title: string; objective: string; supervisorProvider: Provider }
  | { kind: "select"; conversationId: string }
  | { kind: "rename"; conversationId: string; title: string };
export interface ConversationRequest extends ConversationListRequest {
  commandId: string;
  expectedCatalogRevision: number;
  expectedSelectionRevision: number;
  expectedConversationId: string | null;
  operation: ConversationOperation;
}
export interface ConversationSummary {
  conversationId: string;
  teamId: string;
  title: string;
  titleRedacted: boolean;
  planState: "reserved" | "registered";
}
export interface ConversationCatalogView {
  projectId: string;
  projectRevision: number;
  revision: number;
  selectionRevision: number;
  selectedConversationId: string | null;
  conversations: ConversationSummary[];
  limit: 64;
  executionAvailable: false;
}
/** Historical acknowledgment only; selectedConversationId is the original selection. */
export interface ConversationReceipt {
  commandId: string;
  operation: ConversationOperation["kind"];
  projectId: string;
  conversationId: string;
  teamId: string;
  selectedConversationId: string;
  catalogRevision: number;
  selectionRevision: number;
  reservationPersisted: true;
  duplicate: boolean;
  executionAvailable: false;
}
export interface ProjectConversationsApi {
  getConversationCatalog(request: ConversationListRequest): Promise<ConversationCatalogView>;
  changeConversation(request: ConversationRequest): Promise<ConversationReceipt>;
  getConversationReceipt(request: ConversationRequest): Promise<ConversationReceipt | null>;
}
