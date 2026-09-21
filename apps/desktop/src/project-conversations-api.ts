import type { ProjectConversationsApi } from "@codeswitchos/shared";

type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createProjectConversationsApi(invoke: Invoke | null): ProjectConversationsApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke
    ? invoke<T>(command, { request })
    : Promise.reject(new Error("Saved project conversations require the desktop app. Browser preview does not save or select production teams."));
  return {
    getConversationCatalog: request => call("get_conversation_catalog", request),
    changeConversation: request => call("change_conversation", request),
    getConversationReceipt: request => call("get_conversation_receipt", request),
  };
}
