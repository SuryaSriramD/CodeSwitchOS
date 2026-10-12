import type { ChatExportApi } from "@codeswitchos/shared";
type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export function createChatExportApi(invoke: Invoke | null): ChatExportApi {
  const call = <T>(command: string, request: unknown): Promise<T> => invoke ? invoke<T>(command, { request }) : Promise.reject(new Error("Chat archive exports require the native desktop app."));
  return {
    getChatExportContext: request => call("get_chat_export_context", request),
    listChatExportOperations: request => call("list_chat_export_operations", request),
    previewMemoryExport: request => call("preview_memory_export", request),
    previewCheckpointExport: request => call("preview_checkpoint_export", request),
    previewChatExport: request => call("preview_chat_export", request),
    saveChatExport: request => call("save_chat_export", request),
    inspectChatExport: request => call("inspect_chat_export", request),
    cancelChatExport: request => call("cancel_chat_export", request),
  };
}
