import type { ConversationCatalogView, ConversationReceipt, ConversationRequest, CoordinatorApi } from "@codeswitchos/shared";
import { createDemoApi } from "./demo";

// Synthetic structural/lifecycle fixtures. Actual Rust producer bytes are tested separately.
export const PROJECT = "10000000-0000-4000-8000-000000000001";
export const OTHER_PROJECT = "10000000-0000-4000-8000-000000000002";
export const FIRST = "20000000-0000-4000-8000-000000000001";
export const SECOND = "20000000-0000-4000-8000-000000000002";
export const FIRST_TEAM = "30000000-0000-4000-8000-000000000001";
export const SECOND_TEAM = "30000000-0000-4000-8000-000000000002";
export const scope = { expectedProjectId: PROJECT, expectedProjectRevision: 7 };
export function catalog(overrides: Partial<ConversationCatalogView> = {}): ConversationCatalogView {
  return { projectId: PROJECT, projectRevision: 7, revision: 2, selectionRevision: 2,
    selectedConversationId: FIRST, limit: 64, executionAvailable: false,
    conversations: [
      { conversationId: FIRST, teamId: FIRST_TEAM, title: "First conversation", titleRedacted: false, planState: "registered" },
      { conversationId: SECOND, teamId: SECOND_TEAM, title: "Second conversation", titleRedacted: false, planState: "reserved" },
    ], ...overrides };
}
export function request(overrides: Partial<ConversationRequest> = {}): ConversationRequest {
  return { commandId: "synthetic-conversation-command", ...scope, expectedCatalogRevision: 2,
    expectedSelectionRevision: 2, expectedConversationId: FIRST,
    operation: { kind: "select", conversationId: SECOND }, ...overrides };
}
export function receipt(original: ConversationRequest, overrides: Partial<ConversationReceipt> = {}): ConversationReceipt {
  const target = original.operation.kind === "create" ? SECOND : original.operation.conversationId;
  return { commandId: original.commandId, operation: original.operation.kind, projectId: original.expectedProjectId,
    conversationId: target, teamId: target === FIRST ? FIRST_TEAM : SECOND_TEAM,
    selectedConversationId: original.operation.kind === "rename" ? original.expectedConversationId! : target,
    catalogRevision: original.expectedCatalogRevision + 1,
    selectionRevision: original.expectedSelectionRevision + (original.operation.kind === "rename" ? 0 : 1),
    reservationPersisted: true, duplicate: false, executionAvailable: false, ...overrides };
}
export function apiFixture(overrides: Partial<CoordinatorApi> = {}): CoordinatorApi {
  return { ...createDemoApi(), transport: "native", getConversationCatalog: async () => catalog(),
    changeConversation: async original => receipt(original), getConversationReceipt: async () => null, ...overrides };
}
export function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
}
