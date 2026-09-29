import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi } from "@codeswitchos/shared";
import { conversationOwner, type ConversationPending } from "./project-conversations-owner";
import { projectCatalogOwner } from "./Projects";

type Props = {
  api: CoordinatorApi;
  projectId: string | null;
  projectRevision: number;
  onSelected: (changed: boolean) => void;
  onManage: () => void;
  compact?: boolean;
  disabled?: boolean;
  newChat?: boolean;
};

export function ConversationSidebar({ api, projectId, projectRevision, onSelected, onManage, compact = false, disabled = false, newChat = false }: Props) {
  const owner = conversationOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const mounted = useRef(false);
  const location = useRef({ owner, projectId, projectRevision, epoch: 0 });
  if (location.current.owner !== owner || location.current.projectId !== projectId
    || location.current.projectRevision !== projectRevision) {
    location.current = { owner, projectId, projectRevision, epoch: location.current.epoch + 1 };
  }
  const selectedCallback = useRef(onSelected);
  selectedCallback.current = onSelected;
  const activeRequest = useRef<object | null>(null);
  const [actionError, setActionError] = useState(false);
  const [visibleCount, setVisibleCount] = useState(8);

  useEffect(() => {
    mounted.current = true;
    activeRequest.current = null;
    setActionError(false);
    setVisibleCount(8);
    owner.setScope(projectId ? { expectedProjectId: projectId, expectedProjectRevision: projectRevision } : null);
    void owner.refresh();
    return () => { mounted.current = false; };
  }, [owner, projectId, projectRevision]);
  useEffect(() => {
    if (owner.evidence && !activeRequest.current) void owner.refresh();
  }, [owner, owner.evidence]);

  if (api.transport !== "native") return <p className="sidebar-conversation-note">Open the desktop app to use saved conversations.</p>;
  const view = owner.catalog?.projectId === projectId && owner.catalog.projectRevision === projectRevision
    ? owner.catalog : null;
  const selected = view?.conversations.find(row => row.conversationId === view.selectedConversationId);
  // The catalog has no timestamps: preserve its order, keeping the current conversation visible.
  const rows = selected
    ? [selected, ...(view?.conversations.filter(row => row !== selected) ?? [])].slice(0, visibleCount)
    : view?.conversations.slice(0, visibleCount) ?? [];
  const scopeMatches = owner.scope?.expectedProjectId === projectId
    && owner.scope?.expectedProjectRevision === projectRevision;
  const projectOwner = projectCatalogOwner(api);
  const canSelect = !disabled && !!view && scopeMatches && !owner.pending && !owner.catalogBusy && !owner.catalogError
    && !projectOwner.running && !projectOwner.pending;

  const select = async (conversationId: string) => {
    if (!canSelect || owner.pending || projectOwner.running || projectOwner.pending || activeRequest.current || conversationId === view?.selectedConversationId) return;
    const epoch = location.current.epoch;
    const operation = {};
    activeRequest.current = operation;
    const current = () => mounted.current && location.current.epoch === epoch
      && location.current.owner === owner && owner.scope?.expectedProjectId === projectId
      && owner.scope?.expectedProjectRevision === projectRevision;
    setActionError(false);
    try {
      const completion = owner.change({ kind: "select", conversationId });
      // change() retains its exact request before its first asynchronous provider call.
      const pending = owner.pending as ConversationPending | null;
      await completion;
      const currentPending = owner.pending as ConversationPending | null;
      if (!current() || !pending || currentPending !== pending || !pending.receipt
        || pending.request.operation.kind !== "select" || pending.request.operation.conversationId !== conversationId
        || pending.request.expectedProjectId !== projectId || pending.request.expectedProjectRevision !== projectRevision) return;
      // Only this sidebar's authenticated completed request may be finished here.
      if (!owner.finish()) return;
      void owner.refresh();
      if (current()) selectedCallback.current(true);
    } catch {
      if (current()) setActionError(true);
    } finally {
      if (activeRequest.current === operation) activeRequest.current = null;
    }
  };

  return <section className={compact ? "compact-conversation-list" : undefined} aria-label="Saved conversations">
    {!compact && <div className="sidebar-section-label conversation-list-heading">CONVERSATIONS</div>}
    <ul className="conversation-list">
      {rows.map(row => <li key={row.conversationId}>
        <button type="button" className={`conversation-list-item${!newChat && row.conversationId === view?.selectedConversationId ? " selected" : ""}`}
          aria-current={!newChat && row.conversationId === view?.selectedConversationId ? "page" : undefined}
          disabled={!canSelect}
          onClick={() => row.conversationId === view?.selectedConversationId ? onSelected(false) : void select(row.conversationId)}>
          {row.title}{row.titleRedacted ? " (redacted)" : ""}
        </button>
      </li>)}
    </ul>
    {!!view && view.conversations.length > visibleCount && <button type="button" className="conversation-list-item conversation-show-more"
      onClick={() => setVisibleCount(value => value + 8)}>Show more conversations</button>}
    {!projectId && <p className="sidebar-conversation-note">Choose a project to see its conversations.</p>}
    {projectId && owner.catalogBusy && <p className="sidebar-conversation-note" role="status">Loading conversations…</p>}
    {projectId && view && !view.conversations.length && <p className="sidebar-conversation-note">No saved conversations yet.</p>}
    {owner.pending && <p className="sidebar-conversation-note" role="status">
      {owner.pending.awaiting ? "Saving conversation selection…" : "A conversation change needs attention. Open Plan review to finish it."}
    </p>}
    {(owner.catalogError || actionError) && <p className="sidebar-conversation-note" role="alert">Conversations need attention. Open Plan review to refresh or recover.</p>}
    {(!compact || owner.pending || owner.catalogError || actionError) && <button type="button" className="conversation-list-item" onClick={onManage}>
      {owner.pending || owner.catalogError || actionError ? "Open Plan review" : "Manage conversations"}
    </button>}
  </section>;
}
