import type {
  ConversationCatalogView, ConversationListRequest, ConversationReceipt, ConversationRequest,
} from "@codeswitchos/shared";

const bytes = (value: string) => new TextEncoder().encode(value).length;
export const conversationId = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0;
export const conversationTitle = (value: unknown): value is string => typeof value === "string"
  && value.trim() === value && value.length > 0 && bytes(value) <= 256
  && !/[\u0000-\u001f\u007f-\u009f]/.test(value);
export const conversationObjective = (value: unknown): value is string => typeof value === "string"
  && value.trim().length > 0 && bytes(value) <= 16384
  && !/[\u0000-\u0008\u000b-\u001f\u007f-\u009f]/.test(value);
function requireConversation(ok: unknown): asserts ok {
  if (!ok) throw new Error("The saved conversation response could not be verified. Refresh before trying again.");
}
function shape(value: unknown, keys: string[]): asserts value is Record<string, unknown> {
  requireConversation(value !== null && typeof value === "object" && !Array.isArray(value));
  requireConversation(Object.keys(value).length === keys.length && keys.every(key => Object.hasOwn(value, key)));
}
export function validateConversationRequest(request: ConversationRequest): ConversationRequest {
  shape(request, ["commandId", "expectedProjectId", "expectedProjectRevision", "expectedCatalogRevision", "expectedSelectionRevision", "expectedConversationId", "operation"]);
  requireConversation(typeof request.commandId === "string" && /^[A-Za-z0-9_.:-]{1,128}$/.test(request.commandId));
  requireConversation(conversationId(request.expectedProjectId) && integer(request.expectedProjectRevision)
    && integer(request.expectedCatalogRevision) && request.expectedCatalogRevision < Number.MAX_SAFE_INTEGER
    && integer(request.expectedSelectionRevision)
    && (request.expectedConversationId === null || conversationId(request.expectedConversationId)));
  const operation = request.operation;
  requireConversation(operation !== null && typeof operation === "object");
  if (operation.kind === "create") {
    shape(operation, ["kind", "title", "objective", "supervisorProvider"]);
    requireConversation(conversationTitle(operation.title) && conversationObjective(operation.objective)
      && ["claude", "codex"].includes(operation.supervisorProvider));
  } else if (operation.kind === "select") {
    shape(operation, ["kind", "conversationId"]);
    requireConversation(conversationId(operation.conversationId));
  } else {
    shape(operation, ["kind", "conversationId", "title"]);
    requireConversation(operation.kind === "rename" && conversationId(operation.conversationId) && conversationTitle(operation.title));
  }
  if (operation.kind !== "rename") requireConversation(request.expectedSelectionRevision < Number.MAX_SAFE_INTEGER);
  return request;
}
export function validateConversationCatalog(value: ConversationCatalogView, request: ConversationListRequest): ConversationCatalogView {
  shape(value, ["projectId", "projectRevision", "revision", "selectionRevision", "selectedConversationId", "conversations", "limit", "executionAvailable"]);
  requireConversation(conversationId(value.projectId) && value.projectId === request.expectedProjectId
    && integer(value.projectRevision) && value.projectRevision === request.expectedProjectRevision
    && integer(value.revision) && integer(value.selectionRevision) && value.limit === 64 && value.executionAvailable === false
    && Array.isArray(value.conversations) && value.conversations.length <= 64);
  for (const row of value.conversations) {
    shape(row, ["conversationId", "teamId", "title", "titleRedacted", "planState"]);
    requireConversation(conversationId(row.conversationId) && conversationId(row.teamId) && conversationTitle(row.title)
      && typeof row.titleRedacted === "boolean" && ["reserved", "registered"].includes(row.planState));
  }
  requireConversation(new Set(value.conversations.map(row => row.conversationId)).size === value.conversations.length
    && new Set(value.conversations.map(row => row.teamId)).size === value.conversations.length);
  requireConversation(value.conversations.length === 0
    ? value.selectedConversationId === null && value.selectionRevision === 0
    : conversationId(value.selectedConversationId) && value.selectionRevision > 0
      && value.conversations.some(row => row.conversationId === value.selectedConversationId));
  requireConversation(bytes(JSON.stringify(value)) <= 128 * 1024);
  return value;
}
export function validateConversationReceipt(value: ConversationReceipt, request: ConversationRequest, teamId?: string): ConversationReceipt {
  shape(value, ["commandId", "operation", "projectId", "conversationId", "teamId", "selectedConversationId", "catalogRevision", "selectionRevision", "reservationPersisted", "duplicate", "executionAvailable"]);
  requireConversation(value.commandId === request.commandId && value.operation === request.operation.kind
    && value.projectId === request.expectedProjectId && conversationId(value.projectId)
    && conversationId(value.conversationId) && conversationId(value.teamId) && conversationId(value.selectedConversationId) && (teamId === undefined || value.teamId === teamId)
    && integer(value.catalogRevision) && value.catalogRevision === request.expectedCatalogRevision + 1
    && integer(value.selectionRevision) && value.selectionRevision === request.expectedSelectionRevision + (request.operation.kind === "rename" ? 0 : 1)
    && value.reservationPersisted === true && typeof value.duplicate === "boolean" && value.executionAvailable === false);
  if (request.operation.kind !== "create") requireConversation(value.conversationId === request.operation.conversationId);
  requireConversation(value.selectedConversationId === (request.operation.kind === "rename" ? request.expectedConversationId : value.conversationId));
  return value;
}
