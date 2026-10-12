import type { ChatExportApi, ChatExportCancelRequest, ChatExportMemoryInput, ChatExportCheckpointSelector, ChatExportOperation, ChatExportPreviewSeal } from "@codeswitchos/shared";

export type ExportApi = Partial<ChatExportApi> & { transport: string };
export function exportSource(api: ExportApi): readonly unknown[] { return [api.transport, api.getChatExportContext, api.listChatExportOperations, api.previewChatExport, api.previewCheckpointExport, api.previewMemoryExport, api.saveChatExport, api.inspectChatExport, api.cancelChatExport]; }
export function sameExportSource(a: readonly unknown[], b: readonly unknown[]) { return a.length === b.length && a.every((v,i)=>v === b[i]); }
export function captureExportSource(api: ExportApi) { return {signature:exportSource(api), api:{transport:api.transport,getChatExportContext:api.getChatExportContext,listChatExportOperations:api.listChatExportOperations,previewChatExport:api.previewChatExport,previewCheckpointExport:api.previewCheckpointExport,previewMemoryExport:api.previewMemoryExport,saveChatExport:api.saveChatExport,inspectChatExport:api.inspectChatExport,cancelChatExport:api.cancelChatExport}}; }
interface Cell<T> { current: T }
interface ExportOwner {
  selected: Cell<string | null>;
  sources: Cell<Map<string, ReturnType<typeof captureExportSource>>>;
  unresolved: Cell<string | null>;
  observed: Cell<Map<string, ChatExportOperation>>;
  previewSelections: Cell<Map<string, ChatExportCheckpointSelector>>;
  memorySelections: Cell<Map<string, ChatExportMemoryInput>>;
  approved: Cell<Map<string, ChatExportPreviewSeal>>;
  cancelAttempt: Cell<ChatExportCancelRequest | null>;
}
const owners = new WeakMap<object, Map<string, ExportOwner>>();

/** View lifetime does not own a submitted native effect or its recovery handle. */
export function chatExportOwner(api: object, projectId: string): ExportOwner {
  let projects = owners.get(api);
  if (!projects) { projects = new Map(); owners.set(api, projects); }
  let owner = projects.get(projectId);
  if (!owner) {
    owner = {
      sources: { current: new Map() },
      selected: { current: null }, unresolved: { current: null },
      previewSelections: { current: new Map() },
      memorySelections: { current: new Map() },
      observed: { current: new Map() }, approved: { current: new Map() },
      cancelAttempt: { current: null },
    };
    projects.set(projectId, owner);
  }
  return owner;
}
