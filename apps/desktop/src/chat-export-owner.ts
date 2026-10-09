import type { ChatExportCancelRequest, ChatExportCheckpointSelector, ChatExportOperation, ChatExportPreviewSeal } from "@codeswitchos/shared";

interface Cell<T> { current: T }
interface ExportOwner {
  selected: Cell<string | null>;
  unresolved: Cell<string | null>;
  observed: Cell<Map<string, ChatExportOperation>>;
  previewSelections: Cell<Map<string, ChatExportCheckpointSelector>>;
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
      previewSelections: { current: new Map() },
      observed: { current: new Map() }, approved: { current: new Map() },
      cancelAttempt: { current: null },
    };
    projects.set(projectId, owner);
  }
  return owner;
}
