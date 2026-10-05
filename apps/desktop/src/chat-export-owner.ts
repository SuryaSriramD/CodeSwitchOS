import type { ChatExportCancelRequest, ChatExportOperation, ChatExportPreviewSeal } from "@codeswitchos/shared";

interface Cell<T> { current: T }
interface ExportOwner {
  selected: Cell<string | null>;
  unresolved: Cell<string | null>;
  observed: Cell<Map<string, ChatExportOperation>>;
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
      selected: { current: null }, unresolved: { current: null },
      observed: { current: new Map() }, approved: { current: new Map() },
      cancelAttempt: { current: null },
    };
    projects.set(projectId, owner);
  }
  return owner;
}
