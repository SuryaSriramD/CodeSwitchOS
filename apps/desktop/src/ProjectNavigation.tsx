import { projectSelectionOwner, submitProjectSelection, incorporateProjectSelection } from "./project-selection-owner";
import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Ellipsis, Folder, FolderOpen, Plus, RefreshCw, Search, SquarePen } from "lucide-react";
import type { AppSnapshot, CoordinatorApi, OpenProjectRequest, ProjectCatalogView } from "@codeswitchos/shared";
import type { DirectChatPhase, DirectChatSummary } from "./direct-chat-api";
import { ConversationSidebar } from "./ConversationSidebar";
import { conversationOwner } from "./project-conversations-owner";
import { notifyProjectCatalogOwner, projectCatalogOwner, validateProjectCatalog, validateProjectOpenReceipt } from "./Projects";
import "./ProjectNavigation.css";

export type NavigationConversation = DirectChatSummary & { projectId: string; phase?: DirectChatPhase | null; needsAttention: boolean };
export type NavigationCatalogue = { conversations: NavigationConversation[]; nextCursor: string | null };
export type NavigationChatApi = { catalogue?: (request: { projectIds?: string[]; query?: string; cursor?: string; limit?: number }) => Promise<NavigationCatalogue> };

export type ProjectNavigationProps = {
  api: CoordinatorApi;
  snapshot: AppSnapshot;
  onSnapshot: (snapshot: AppSnapshot) => void;
  onOpened: (changed: boolean) => void;
  onNewChat: () => void;
  onManageProjects: () => void;
  onOpenFolder?: () => void;
  onManageConversations: () => void;
  /** The app keeps navigation inert until its saved workspace is available. */
  disabled?: boolean;
  newChat?: boolean;
  /** Direct chat owns its own history; legacy plans remain a separate tool. */
  directConversations?: ReactNode;
  chatApi?: NavigationChatApi;
  selectedConversationId?: string | null;
  onSelectConversation?: (projectId: string, conversationId: string) => void;
  footer?: ReactNode;
  brandActions?: ReactNode;
};

const collapsedKey = "codeswitchos.navigation.collapsed.v1";
function readCollapsedProjects(): Set<string> {
  try { const value: unknown = JSON.parse(localStorage.getItem(collapsedKey) ?? "[]"); return new Set(Array.isArray(value) ? value.filter((id): id is string => typeof id === "string").slice(0, 64) : []); }
  catch { return new Set(); }
}

/** Navigation uses the same project and conversation request owners as their management screens. */
export function ProjectNavigation({ api, snapshot, onSnapshot, onOpened, onNewChat, onManageProjects, onOpenFolder, onManageConversations, disabled = false, newChat = false, directConversations, chatApi, selectedConversationId, onSelectConversation, footer, brandActions }: ProjectNavigationProps) {
  const native = api.transport === "native";
  const projectOwner = projectCatalogOwner(api);
  const conversations = conversationOwner(api);
  useSyncExternalStore(conversations.subscribe, conversations.snapshot, conversations.snapshot);
  const scope = useMemo(() => ({ api, projectId: snapshot.project?.id ?? null, revision: snapshot.revision, disabled, active: true }),
    [api, snapshot.project?.id, snapshot.revision, disabled]);
  const current = useRef(scope);
  current.current = scope;
  const callbacks = useRef({ onSnapshot, onOpened, onSelectConversation });
  callbacks.current = { onSnapshot, onOpened, onSelectConversation };
  const sequence = useRef(0);
  const [catalog, setCatalog] = useState<{ scope: typeof scope; value: ProjectCatalogView } | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [, redraw] = useState(0);
  const [visibleCount, setVisibleCount] = useState(8);
  const [collapsedProjects, setCollapsedProjects] = useState<Set<string>>(readCollapsedProjects);
  const live = (captured: typeof scope) => captured.active && current.current === captured && !captured.disabled;
  const view = catalog?.scope === scope ? catalog.value : null;
  // Keep the last verified rows in place while the current selection is refreshed.
  // Only `view` can authorize a write; displayed rows from an older scope stay inert.
  const displayedCatalog = catalog?.scope.api === api ? catalog.value : null;
  const direct = !!chatApi?.catalogue || directConversations !== undefined;
  const [query, setQuery] = useState("");
  const [search, setSearch] = useState("");
  const [chatCatalogue, setChatCatalogue] = useState<{ api: NavigationChatApi; query: string; value: NavigationCatalogue } | null>(null);
  const [chatLoading, setChatLoading] = useState(false);
  const [chatError, setChatError] = useState<string | null>(null);
  const chatSequence = useRef(0);
  const chatPending = useRef<number | null>(null);
  const chatCatalogueRef = useRef(chatCatalogue);
  chatCatalogueRef.current = chatCatalogue;
  const catalogueAvailable = !!chatApi?.catalogue && (!native || !!displayedCatalog?.projects.length);
  const chatCurrent = useRef({ api: chatApi, query: search, disabled: disabled || !catalogueAvailable });
  chatCurrent.current = { api: chatApi, query: search, disabled: disabled || !catalogueAvailable };
  const chatView = chatCatalogue && chatCatalogue.api === chatApi && chatCatalogue.query === search ? chatCatalogue.value : null;
  useEffect(() => { const timer = setTimeout(() => setSearch(query.trim()), 150); return () => clearTimeout(timer); }, [query]);
  async function refreshConversations(append = false) {
    if (!chatApi?.catalogue || disabled || !catalogueAvailable) return;
    const previous = chatCatalogueRef.current;
    const prior = previous && previous.api === chatApi && previous.query === search ? previous.value : null;
    const cursor = append ? prior?.nextCursor : undefined;
    if (append && !cursor) return;
    const captured = chatCurrent.current, ticket = ++chatSequence.current;
    const matches = () => ticket === chatSequence.current && chatCurrent.current.api === captured.api && chatCurrent.current.query === captured.query && !chatCurrent.current.disabled;
    chatPending.current = ticket;
    setChatLoading(true); setChatError(null);
    try {
      let value = await chatApi.catalogue({ query: search || undefined, cursor: cursor ?? undefined, limit: 100 });
      if (!matches()) return;
      const rows = new Map((append ? prior?.conversations ?? [] : []).map(row => [`${row.projectId}:${row.id}`, row]));
      const seenCursors = new Set<string>();
      for (;;) {
        for (const row of value.conversations) rows.set(`${row.projectId}:${row.id}`, row);
        // Refresh every already displayed page before replacing the catalogue.
        // Retain the old complete view if any page fails or the scope changes.
        if (append || !value.nextCursor || rows.size >= (prior?.conversations.length ?? 0)) break;
        if (seenCursors.has(value.nextCursor)) throw new Error("Conversation history changed while loading. Refresh to try again.");
        seenCursors.add(value.nextCursor);
        value = await chatApi.catalogue({ query: search || undefined, cursor: value.nextCursor, limit: 100 });
        if (!matches()) return;
      }
      setChatCatalogue({ api: chatApi, query: search, value: { conversations: [...rows.values()], nextCursor: value.nextCursor } });
    } catch (failure) {
      if (matches()) setChatError(failure instanceof Error ? failure.message : "Conversations could not be loaded.");
    } finally {
      if (matches()) setChatLoading(false);
      if (chatPending.current === ticket) chatPending.current = null;
    }
  }
  useEffect(() => {
    if (!catalogueAvailable) { setChatCatalogue(null); setChatError(null); setChatLoading(false); }
    void refreshConversations();
    const timer = setInterval(() => { if (document.visibilityState !== "hidden" && chatPending.current === null) void refreshConversations(); }, 5000);
    return () => { clearInterval(timer); chatSequence.current++; chatPending.current = null; };
  }, [chatApi, search, disabled, catalogueAvailable, snapshot.project?.id, selectedConversationId]);
  useEffect(() => {
    try { localStorage.setItem(collapsedKey, JSON.stringify([...collapsedProjects].slice(0, 64))); } catch { /* Optional navigation preference. */ }
  }, [collapsedProjects]);
  const locked = disabled || projectOwner.choosing || projectOwner.running || !!projectOwner.pending || (!direct && !!conversations.pending);

  async function refresh() {
    if (!native || disabled || projectOwner.choosing || projectOwner.running) return;
    const captured = scope;
    const ticket = ++sequence.current;
    setLoading(true);
    setError(null);
    try {
      const selection = projectSelectionOwner(api);
      if (selection) { await selection.discover(); projectOwner.pending = selection.request; redraw(value => value + 1); }
      const next = await api.getProjectCatalog();
      if (!live(captured) || ticket !== sequence.current) return;
      validateProjectCatalog(next);
      if (next.projectRevision !== captured.revision || next.selectedProjectId !== captured.projectId) {
        const latest = await api.getSnapshot();
        if (!live(captured) || ticket !== sequence.current) return;
        if (latest.revision < next.projectRevision) throw new Error("The project selection is changing. Refresh projects to continue.");
        callbacks.current.onSnapshot(latest);
        return;
      }
      setCatalog({ scope: captured, value: next });
    } catch (failure) {
      if (live(captured) && ticket === sequence.current) {
        setError(typeof failure === "string" ? failure : failure instanceof Error ? failure.message : "Projects could not be loaded. Refresh to try again.");
      }
    } finally { if (live(captured) && ticket === sequence.current) setLoading(false); }
  }

  useEffect(() => {
    scope.active = true;
    setLoading(false);
    setError(null);
    const blocked = () => !direct && !!conversations.pending;
    projectOwner.selectionBlocked = blocked;
    const changed = () => {
      if (!live(scope)) return;
      redraw(value => value + 1);
      if (!projectOwner.choosing && !projectOwner.running && !projectOwner.pending) void refresh();
    };
    projectOwner.listeners.add(changed);
    // Notify the management screen as soon as the conversation owner's lock changes.
    let hadPending = !!conversations.pending;
    const unsubscribe = conversations.subscribe(() => {
      const next = !!conversations.pending;
      if (next !== hadPending) { hadPending = next; notifyProjectCatalogOwner(projectOwner); }
    });
    void refresh();
    return () => {
      scope.active = false;
      sequence.current++;
      projectOwner.listeners.delete(changed);
      unsubscribe();
      if (projectOwner.selectionBlocked === blocked) projectOwner.selectionBlocked = undefined;
    };
  }, [scope, projectOwner, conversations, direct]);

  useEffect(() => {
    setVisibleCount(8);
  }, [api]);
  useEffect(() => {
    // A project opened from the folder picker can sit beyond the initial page.
    const selectedIndex = displayedCatalog?.projects.findIndex(project => project.id === scope.projectId) ?? -1;
    if (selectedIndex >= 0) setVisibleCount(value => Math.max(value, Math.ceil((selectedIndex + 1) / 8) * 8));
  }, [displayedCatalog, scope.projectId]);
  useEffect(() => { if (scope.projectId) expandProject(scope.projectId); }, [scope.projectId]);

  function expandProject(projectId: string) {
    setCollapsedProjects(previous => {
      if (!previous.has(projectId)) return previous;
      const next = new Set(previous); next.delete(projectId); return next;
    });
  }

  async function selectProject(projectId: string, conversationId?: string) {
    if (!native || locked || loading || !view || projectOwner.running || projectOwner.pending || (!direct && conversations.pending)) return;
    if (projectId === view.selectedProjectId) { expandProject(projectId); callbacks.current.onOpened(false); if (conversationId) callbacks.current.onSelectConversation?.(projectId, conversationId); return; }
    if (!view.projects.some(project => project.id === projectId)) return;
    const captured = scope;
    const request: OpenProjectRequest = {
      commandId: crypto.randomUUID(), expectedProjectId: view.selectedProjectId,
      expectedProjectRevision: view.projectRevision, expectedCatalogRevision: view.revision,
      operation: { kind: "select", projectId },
    };
    sequence.current++;
    projectOwner.running = true;
    projectOwner.pending = request;
    setError(null);
    notifyProjectCatalogOwner(projectOwner);
    try {
      const receipt = await submitProjectSelection(api, request);
      validateProjectOpenReceipt(receipt, request);
      const latest = await api.getSnapshot();
      if (latest.revision < receipt.projectRevision) throw new Error("The saved selection needs a workspace refresh.");
      await incorporateProjectSelection(api, request, receipt, latest);
      if (projectOwner.pending === request) projectOwner.pending = null;
      // Background workspace refreshes may advance the scope while opening. A
      // completed selection still applies if no different project took its place.
      const active = current.current;
      if (active.active && active.api === captured.api && !active.disabled && active.revision <= latest.revision &&
          (active.projectId === captured.projectId || active.projectId === receipt.projectId)) {
        callbacks.current.onSnapshot(latest);
        if (latest.project?.id === receipt.projectId) {
          expandProject(receipt.projectId);
          callbacks.current.onOpened(latest.project.id !== captured.projectId);
          if (conversationId) callbacks.current.onSelectConversation?.(receipt.projectId, conversationId);
        }
      }
    } catch {
      if (live(captured)) setError("The project change needs attention. Check its saved outcome in Projects.");
    } finally {
      projectOwner.running = false;
      const selection = projectSelectionOwner(api); if (selection) projectOwner.pending = selection.request;
      notifyProjectCatalogOwner(projectOwner);
    }
  }

  const allProjects = native ? displayedCatalog?.projects ?? [] : snapshot.project ? [snapshot.project] : [];
  const matchingProjects = search && chatApi?.catalogue ? allProjects.filter(project => chatView?.conversations.some(row => row.projectId === project.id)) : allProjects;
  const projects = matchingProjects.slice(0, visibleCount);
  return <nav className="project-navigation" aria-label="Projects and conversations">
    <div className="pn-brand-row"><span className="pn-brand">CodeSwitchOS</span>{brandActions && <div className="pn-brand-actions">{brandActions}</div>}</div>
    <button type="button" className="pn-new-chat" disabled={locked} onClick={onNewChat}><SquarePen size={16} aria-hidden /><span>New chat</span></button>
    <button type="button" className="pn-open-folder" disabled={locked} onClick={onOpenFolder ?? onManageProjects}><FolderOpen size={16} aria-hidden /><span>Open folder</span></button>
    {chatApi?.catalogue && <label className="pn-search"><Search size={14} aria-hidden /><input type="search" aria-label="Search conversation titles" placeholder="Search chats" value={query} onChange={event => { setQuery(event.target.value); setVisibleCount(8); }} /></label>}
    <div className="pn-project-scroll">
    <div className="pn-section-heading"><span>Projects</span><div>
      {native && <button type="button" className="pn-icon-button" aria-label="Refresh project navigation" disabled={disabled || loading || projectOwner.running || projectOwner.choosing}
        onClick={() => { void refresh(); void refreshConversations(); }}><RefreshCw size={12} aria-hidden /></button>}
      <button type="button" className="pn-icon-button" aria-label={onOpenFolder ? "Open project folder" : "Projects"} title={onOpenFolder ? "Open folder (⌘O)" : "Add or manage projects"} disabled={locked}
        onClick={onOpenFolder ?? onManageProjects}><Plus size={14} aria-hidden /></button>
      {onOpenFolder && <button type="button" className="pn-icon-button" aria-label="Manage projects" title="Manage projects" onClick={onManageProjects}>
        <Ellipsis size={14} aria-hidden /></button>}
    </div></div>
    <ul className="pn-projects">{projects.map(project => {
      const selected = project.id === snapshot.project?.id;
      const expanded = !!search || !collapsedProjects.has(project.id);
      const chats = chatView?.conversations.filter(row => row.projectId === project.id) ?? [];
      return <li key={project.id} className={`pn-project${selected ? " pn-project-selected" : ""}`}>
        <div className="pn-project-row">
          <button type="button" className="pn-project-open" title={project.rootPath} aria-label={`Open project ${project.name}`}
            aria-current={selected ? "true" : undefined} disabled={locked || (native && (loading || !view))}
            onClick={() => native ? void selectProject(project.id) : onOpened(false)}>
            {selected ? <FolderOpen size={15} aria-hidden /> : <Folder size={15} aria-hidden />}<span>{project.name}</span>
          </button>
          {(chatApi?.catalogue || selected) && <button type="button" className="pn-icon-button pn-disclosure" aria-label={`${expanded ? "Collapse" : "Expand"} project ${project.name}`}
            aria-expanded={expanded} disabled={!!search} aria-controls={`project-conversations-${project.id}`} onClick={() => setCollapsedProjects(previous => {
              const next = new Set(previous); if (expanded) next.add(project.id); else next.delete(project.id); return next;
            })}>
            {expanded ? <ChevronDown size={12} aria-hidden /> : <ChevronRight size={12} aria-hidden />}
          </button>}
        </div>
        {(chatApi?.catalogue || selected) && <div id={`project-conversations-${project.id}`} className="pn-project-conversations" hidden={!expanded}>
          {chatApi?.catalogue ? <>
            <ul className="pn-chats">{chats.map(chat => {
              const running = ["queued", "preparing", "running", "stopping"].includes(chat.phase ?? "");
              const status = chat.needsAttention ? "Needs attention" : running ? "Running" : null;
              return <li key={chat.id}><button type="button" className="pn-chat" title={chat.title}
                aria-current={!newChat && selected && selectedConversationId === chat.id ? "page" : undefined}
                disabled={locked || (native && (loading || !view))} onClick={() => void selectProject(project.id, chat.id)}>
                <span className="pn-chat-title">{chat.title}</span>{status && <span className={`pn-chat-state ${chat.needsAttention ? "pn-attention" : "pn-running"}`} role="img" aria-label={status} title={status} />}
              </button></li>;
            })}</ul>
            {!chats.length && !chatLoading && !search && <p className="pn-note pn-empty-chats">No conversations yet</p>}
          </> : direct ? directConversations : native && !disabled ? <ConversationSidebar api={api} projectId={project.id} projectRevision={snapshot.revision}
            compact newChat={newChat} disabled={locked || loading} onSelected={onOpened} onManage={onManageConversations} />
            : !native && snapshot.team ? <button type="button" className="pn-preview-conversation" disabled={disabled} aria-label={`${snapshot.team.objective} (preview)`}
              aria-current={newChat ? undefined : "page"} onClick={() => onOpened(false)}><span>{snapshot.team.objective}</span><small>Preview</small></button>
              : !native ? <p className="pn-note">No conversations yet</p> : null}
        </div>}
      </li>;
    })}</ul>
    {matchingProjects.length > visibleCount && <button type="button" className="pn-show-more" onClick={() => setVisibleCount(value => value + 8)}>Show more projects</button>}
    {chatView?.nextCursor && <button type="button" className="pn-show-more" disabled={chatLoading} onClick={() => void refreshConversations(true)}>Show more conversations</button>}
    {chatLoading && !chatView && <p className="pn-note" role="status">Loading conversations…</p>}
    {chatError && <div className="pn-note pn-error" role="alert">{chatError}<button type="button" className="pn-show-more" onClick={() => void refreshConversations()}>Retry conversations</button></div>}
    {search && !chatLoading && !chatError && !projects.length && <p className="pn-note">No conversations match “{search}”.</p>}
    {native && loading && <p className="pn-note" role="status">Loading projects…</p>}
    {!search && !loading && !error && !projects.length && <p className="pn-note">{native ? "Add a folder to start a project." : "Open a preview project to get started."}</p>}
    {projectOwner.pending && <p className="pn-note" role="status">{projectOwner.running
      ? projectOwner.pending.operation.kind === "remove" ? "Removing project…" : "Opening project…"
      : "A project change needs recovery."}</p>}
    {projectOwner.choosing && <p className="pn-note" role="status">Choose a folder in the open dialog.</p>}
    {error && <p className="pn-note pn-error" role="alert">{error}</p>}
    {(error || projectOwner.pending) && <button type="button" className="pn-show-more" onClick={onManageProjects}>Open Projects</button>}
    </div>
    {footer && <div className="pn-footer">{footer}</div>}
  </nav>;
}
