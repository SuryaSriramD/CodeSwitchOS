import type { ChatProvider, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";
import { validHistoryIdentity, type HistoryIdentity } from "./direct-chat-history";

export type ArchiveRecovery = "unavailable" | "invalidContent" | "inconsistentObservation" | "responseBudgetExceeded";
export type ExactOperationTurn = { commandId: string; turnId: string | null } & (
  { state: "available"; turn: DirectChatTurn }
  | { state: "redacted" }
  | { state: "recoveryRequired"; reason: ArchiveRecovery }
);
export interface ArchivedOriginalControl {
  commandId: string;
  turnId: string;
  stopRequested: boolean;
  canRequestStop: true;
  canReply: false;
}
export interface ArchivedOperationView {
  version: 2;
  projectId: string;
  conversationId: string;
  provider: ChatProvider | null;
  active: { state: "empty" } | { state: "held"; request: ExactOperationTurn }
    | { state: "recoveryRequired"; reason: ArchiveRecovery };
  latest: { state: "available"; turn: DirectChatTurn | null }
    | { state: "recoveryRequired"; reason: ArchiveRecovery };
  requested: ExactOperationTurn | null;
  originalControl?: ArchivedOriginalControl;
  history: { state: "available"; throughOrdinal: number; nextCursor: string | null; identity?: HistoryIdentity; pageSize?: number }
    | { state: "recoveryRequired"; reason: ArchiveRecovery };
}

const uuid = (value: unknown): value is string => typeof value === "string"
  && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(value)
  && value !== "00000000-0000-0000-0000-000000000000";
const record = (value: unknown): value is Record<string, unknown> => !!value && typeof value === "object" && !Array.isArray(value);
const recovery = (value: unknown) => record(value) && value.state === "recoveryRequired"
  && ["unavailable", "invalidContent", "inconsistentObservation", "responseBudgetExceeded"].includes(String(value.reason));
const turn = (value: unknown): value is DirectChatTurn => record(value) && uuid(value.id) && uuid(value.commandId)
  && typeof value.prompt === "string" && Array.isArray(value.events)
  && ["queued", "preparing", "running", "completed", "failed", "stopping", "stopped", "interrupted"].includes(String(value.phase));
function exact(value: unknown): value is ExactOperationTurn {
  if (!record(value) || !uuid(value.commandId) || !(value.turnId === null || uuid(value.turnId))) return false;
  if (value.state === "available") return turn(value.turn) && value.turnId === value.turn.id && value.commandId === value.turn.commandId;
  if (value.state === "redacted") return uuid(value.turnId);
  return recovery(value);
}

/** IPC observations never grant execution. In particular, a held owner may
 * retain a terminal protocol phase, or no readable content at all. */
export function validateArchivedOperationView(value: DirectChatStatus, view: ArchivedOperationView): void {
  const conversation = value.conversation;
  if (!record(view) || view.version !== 2 || !uuid(view.projectId) || !uuid(view.conversationId)
    || ![null, "claude", "codex"].includes(view.provider)
    || !record(view.active) || !(view.active.state === "empty" || recovery(view.active)
      || (view.active.state === "held" && exact(view.active.request) && uuid(view.active.request.turnId)))
    || !record(view.latest) || !(recovery(view.latest) || (view.latest.state === "available" && (view.latest.turn === null || turn(view.latest.turn))))
    || !(view.requested === null || exact(view.requested))
    || !record(view.history) || !(recovery(view.history) || (view.history.state === "available"
      && Number.isSafeInteger(view.history.throughOrdinal) && view.history.throughOrdinal >= 0
      && (view.history.nextCursor === null || (typeof view.history.nextCursor === "string" && view.history.nextCursor.length > 0 && view.history.nextCursor.length <= 8192))
      && ((view.history.identity === undefined && view.history.pageSize === undefined)
        || (validHistoryIdentity(view.history.identity) && Number.isInteger(view.history.pageSize) && view.history.pageSize! >= 1 && view.history.pageSize! <= 100))))
    || (view.provider !== null && value.provider !== undefined && view.provider !== value.provider)
    || (conversation && (conversation.projectId !== view.projectId || conversation.id !== view.conversationId
      || view.provider !== (conversation.provider ?? value.provider)))
    || (view.history.state === "available" && (!conversation || view.provider === null))
    || (view.history.state === "recoveryRequired" && conversation !== null)) {
    throw Error("The archived conversation operation observation is incomplete or belongs to another scope.");
  }
  const control = view.originalControl;
  // A retained native control supplies its original provider even when the
  // historical body cannot. Null is valid only without such a control.
  if (control !== undefined && (view.provider === null || !record(control)
    || Object.keys(control).sort().join(",") !== "canReply,canRequestStop,commandId,stopRequested,turnId"
    || !uuid(control.commandId) || !uuid(control.turnId) || typeof control.stopRequested !== "boolean"
    || control.canRequestStop !== true || control.canReply !== false || view.active.state !== "held"
    || control.commandId !== view.active.request.commandId || control.turnId !== view.active.request.turnId)) {
    throw Error("The original Stop control does not match the retained native operation.");
  }
  const observed = [view.active.state === "held" ? view.active.request : null, view.requested,
    view.latest.state === "available" && view.latest.turn ? { commandId: view.latest.turn.commandId, turnId: view.latest.turn.id } : null];
  const visible = [...(conversation?.turns.map(item => ({ commandId: item.commandId, turnId: item.id })) ?? []), ...observed];
  for (const item of observed) {
    if (item && visible.some(other => other && ((other.turnId !== null && other.turnId === item.turnId && other.commandId !== item.commandId)
      || (other.commandId === item.commandId && other.turnId !== null && item.turnId !== null && other.turnId !== item.turnId)))) {
      throw Error("The archived request identity conflicts with the visible history.");
    }
  }
}
