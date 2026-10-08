import { useEffect, useMemo, useRef, useState } from "react";
import type { ChatProvider, DirectChatApi, DirectChatStatus, DirectChatTurn } from "./direct-chat-api";

import type { DirectHistoryObservation } from "./direct-chat-owner";

export interface HistoryIdentity { epoch: string; lifecycleRevision: number; redactionGeneration: number; }
export interface DirectHistoryPage {
  projectId: string; conversationId: string; provider: ChatProvider;
  identity: HistoryIdentity; throughOrdinal: number; nextCursor: string | null; turns: DirectChatTurn[];
}
export interface DirectHistoryRequest { projectId: string; conversationId: string; cursor: string; limit: number; }
const uuid = (s: unknown): s is string => typeof s === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(s)
  && s !== "00000000-0000-0000-0000-000000000000";
export function validHistoryIdentity(value: unknown): value is HistoryIdentity {
  if (!value || typeof value !== "object") return false;
  const v = value as HistoryIdentity;
  return uuid(v.epoch) && Number.isSafeInteger(v.lifecycleRevision) && v.lifecycleRevision >= 0
    && Number.isSafeInteger(v.redactionGeneration) && v.redactionGeneration > 0;
}
const sameIdentity = (a: HistoryIdentity, b: HistoryIdentity) => a.epoch === b.epoch
  && a.lifecycleRevision === b.lifecycleRevision && a.redactionGeneration === b.redactionGeneration;
export function validateHistoryPage(page: DirectHistoryPage, request: DirectHistoryRequest,
  provider: ChatProvider, identity: HistoryIdentity, throughOrdinal: number): void {
  if (!page || !uuid(page.projectId) || !uuid(page.conversationId)
    || page.projectId !== request.projectId || page.conversationId !== request.conversationId || page.provider !== provider
    || !validHistoryIdentity(page.identity) || !sameIdentity(page.identity, identity)
    || !Number.isSafeInteger(page.throughOrdinal) || page.throughOrdinal < 0 || page.throughOrdinal !== throughOrdinal
    || !(page.nextCursor === null || (typeof page.nextCursor === "string" && page.nextCursor.length > 0 && page.nextCursor.length <= 8192 && page.nextCursor !== request.cursor))
    || !Array.isArray(page.turns) || page.turns.length > request.limit || (page.turns.length === 0 && page.nextCursor !== null)) {
    throw Error("The history page changed or belongs to another conversation. Return to the latest messages.");
  }
  const turns = new Set<string>(), requests = new Set<string>();
  for (const turn of page.turns) {
    if (!turn || !uuid(turn.id) || !uuid(turn.commandId) || turns.has(turn.id) || requests.has(turn.commandId)
      || !["completed", "failed", "stopped", "interrupted"].includes(turn.phase)
      || typeof turn.prompt !== "string" || !Array.isArray(turn.events)) throw Error("The history page has invalid original turn records.");
    turns.add(turn.id); requests.add(turn.commandId);
  }
}

/** One closed-history page only. This hook never adopts an operation observation,
 * creates a pending send, or changes the native Stop/reply target. */
export function useDirectHistory(api: DirectChatApi, value: DirectChatStatus | null | undefined, active: boolean, observation: DirectHistoryObservation) {
  const view = value?.viewState;
  const history = view?.version === 2 && view.history.state === "available" ? view.history : null;
  const identity = history?.identity;
  const scope = view?.version === 2 && history && Number.isInteger(history.pageSize) && history.pageSize! >= 1 && history.pageSize! <= 100 && validHistoryIdentity(identity) && view.provider && active && observation.valid
    ? JSON.stringify([view.projectId, view.conversationId, view.provider, identity, history.pageSize, observation.generation]) : null;
  const owner = useMemo(() => ({}), [api, scope]);
  const live = useRef({ owner, sequence: 0 });
  if (live.current.owner !== owner) live.current = { owner, sequence: live.current.sequence + 1 };
  useEffect(() => () => {
    if (live.current.owner === owner) ++live.current.sequence;
  }, [owner]);
  const [saved, setSaved] = useState<{ owner: object; page: DirectHistoryPage | null; busy: boolean; error: string | null } | null>(null);
  const state = saved?.owner === owner ? saved : null;
  const page = scope ? state?.page ?? null : null;
  const cursor = page ? page.nextCursor : history?.nextCursor;
  const older = async () => {
    if (!scope || !identity || !view || view.version !== 2 || !view.provider || !history || !api.historyPage || !cursor || state?.busy) return;
    const sequence = ++live.current.sequence;
    const request = { projectId: view.projectId, conversationId: view.conversationId, cursor, limit: history.pageSize! };
    setSaved({ owner, page, busy: true, error: null });
    try {
      const next = await api.historyPage(request);
      validateHistoryPage(next, request, view.provider, identity, page?.throughOrdinal ?? history.throughOrdinal);
      if (live.current.owner === owner && live.current.sequence === sequence) setSaved({ owner, page: next, busy: false, error: null });
    } catch {
      if (live.current.owner === owner && live.current.sequence === sequence) setSaved({ owner, page: null, busy: false,
        error: "Older messages could not be authenticated. Refresh the conversation before trying again." });
    }
  };
  const latest = () => { ++live.current.sequence; setSaved({ owner, page: null, busy: false, error: null }); };
  return { page, busy: state?.busy ?? false, error: state?.error ?? null, canLoadOlder: !!(scope && api.historyPage && cursor), older, latest };
}
