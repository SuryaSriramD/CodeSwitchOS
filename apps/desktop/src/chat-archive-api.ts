import type { ChatArchiveApi, CheckpointSearchApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

/** Explicit local reads/recovery only. Constructing this adapter has no effects. */
export function createChatArchiveApi(invoke: Invoke | null): ChatArchiveApi & CheckpointSearchApi {
  const call = <T>(command: string, request?: unknown): Promise<T> => {
    if (!invoke) return Promise.reject(new Error("Saved chat evidence requires the native desktop app."));
    return request === undefined ? invoke<T>(command) : invoke<T>(command, { request });
  };
  return {
    searchCheckpointEvidence: request => call("search_direct_chat_checkpoints", request),
    readSearchedCheckpointEvidence: request => call("read_searched_direct_chat_checkpoint", request),
    searchChatEvidence: request => call("search_chat_evidence", request),
    readChatEvidenceEvent: request => call("read_chat_evidence_event", request),
    readDirectChatArchivePage: request => call("read_direct_chat_archive_page", request),
    readDirectChatArchiveRaw: request => call("read_direct_chat_archive_raw", request),
    getDirectChatArchiveBackfill: () => call("get_direct_chat_archive_backfill"),
    advanceDirectChatArchiveBackfill: request => call("advance_direct_chat_archive_backfill", request),
  };
}
