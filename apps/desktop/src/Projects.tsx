import { projectSelectionOwner, submitProjectSelection, recoverProjectSelection, incorporateProjectSelection } from "./project-selection-owner";
import { ProjectHistory } from "./ProjectHistory";
import { historyOwner, type HistoryApi } from "./project-history-owner";
import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, Check, ChevronDown, Clock3, Folder, FolderOpen, History, RefreshCw, Search, TriangleAlert, X } from "lucide-react";
import type { AppSnapshot, CoordinatorApi, OpenProjectRequest, ProjectCatalogView, ProjectOpenReceipt } from "@codeswitchos/shared";
import "./Projects.css";

type ProjectApi = Pick<CoordinatorApi, "transport" | "getSnapshot" | "getProjectCatalog" | "openLocalProject" | "getProjectOpenReceipt" | "projectSelection"> & {
  chooseLocalProjectFolder?: (request: { expectedProjectId: string | null; expectedProjectRevision: number }) => Promise<{ name: string; rootPath: string } | null>;
};
type Api = HistoryApi & ProjectApi;
export type ProjectCatalogOwner = { pending: OpenProjectRequest | null; running: boolean; choosing: boolean; listeners: Set<() => void>; selectionBlocked?: () => boolean };
type Owner = ProjectCatalogOwner;
const owners = new WeakMap<object, Owner>();
export function projectCatalogOwner(api: ProjectApi): Owner {
  let owner = owners.get(api);
  if (!owner) { owner = { pending: projectSelectionOwner(api)?.request ?? null, running: false, choosing: false, listeners: new Set() }; owners.set(api, owner); }
  return owner;
}
export const notifyProjectCatalogOwner = (owner: Owner) => { for (const listener of owner.listeners) listener(); };
const notify = notifyProjectCatalogOwner;
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;
const uuid = (value: unknown): value is string => typeof value === "string" && /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/i.test(value);
const bytes = (value: string) => new TextEncoder().encode(value).byteLength;
const message = (error: unknown) => typeof error === "string" ? error : error instanceof Error ? error.message : "The project request could not finish.";
export function validateProjectCatalog(view: ProjectCatalogView) {
  if (!integer(view.revision) || !integer(view.projectRevision) || view.limit !== 64 || view.executionAvailable !== false ||
      !Array.isArray(view.projects) || view.projects.length > 64 || (view.selectedProjectId !== null && !uuid(view.selectedProjectId)) ||
      new Set(view.projects.map(project => project.id)).size !== view.projects.length ||
      view.projects.some(project => !uuid(project.id) || typeof project.name !== "string" || !project.name || bytes(project.name) > 256 ||
        typeof project.rootPath !== "string" || !project.rootPath.startsWith("/") || bytes(project.rootPath) > 4096 ||
        typeof project.createdAt !== "string" || project.createdAt.length > 128) ||
      (view.selectedProjectId !== null && !view.projects.some(project => project.id === view.selectedProjectId))) {
    throw new Error("The saved project list is invalid. Refresh the workspace.");
  }
}
export function validateProjectOpenReceipt(receipt: ProjectOpenReceipt, request: OpenProjectRequest) {
  if (receipt.commandId !== request.commandId || !uuid(receipt.projectId) || receipt.executionAvailable !== false ||
      !integer(receipt.projectRevision) || receipt.projectRevision !== request.expectedProjectRevision + 1 ||
      !integer(receipt.catalogRevision) || receipt.catalogRevision !== request.expectedCatalogRevision + 1 ||
      typeof receipt.duplicate !== "boolean" || (request.operation.kind === "select" && receipt.projectId !== request.operation.projectId) ||
      (request.operation.kind === "remove" && receipt.projectId !== request.expectedProjectId)) {
    throw new Error("The saved outcome does not match this project request.");
  }
}

/** The native picker grants a folder choice; registration remains one retained command. */
export function useProjectFolder({ api, snapshot, onSnapshot, onOpened, onRecoveryNeeded }: {
  api: ProjectApi; snapshot: AppSnapshot | null; onSnapshot: (snapshot: AppSnapshot) => void;
  onOpened: (changed: boolean) => void; onRecoveryNeeded?: () => void;
}) {
  const owner = projectCatalogOwner(api);
  const scope = useMemo(() => ({ api, revision: snapshot?.revision, projectId: snapshot?.project?.id ?? null, active: true }), [api, snapshot?.revision, snapshot?.project?.id]);
  const current = useRef(scope); current.current = scope;
  const callbacks = useRef({ onSnapshot, onOpened, onRecoveryNeeded }); callbacks.current = { onSnapshot, onOpened, onRecoveryNeeded };
  const [error, setError] = useState<string | null>(null);
  const [, redraw] = useState(0);
  const live = (candidate: typeof scope) => candidate.active && current.current === candidate;
  useEffect(() => {
    scope.active = true; setError(null);
    const changed = () => redraw(value => value + 1);
    owner.listeners.add(changed);
    return () => { scope.active = false; owner.listeners.delete(changed); };
  }, [owner, scope]);
  const openFolder = async () => {
    if (!snapshot || api.transport !== "native" || owner.choosing || owner.running || owner.selectionBlocked?.()) return;
    if (owner.pending) { callbacks.current.onRecoveryNeeded?.(); return; }
    if (!api.chooseLocalProjectFolder) { setError("Folder selection is unavailable. Open an updated desktop app."); return; }
    const captured = scope;
    owner.choosing = true; setError(null); notify(owner);
    let request: OpenProjectRequest | null = null;
    try {
      const folder = await api.chooseLocalProjectFolder({ expectedProjectId: captured.projectId, expectedProjectRevision: captured.revision! });
      if (!live(captured) || !folder) return;
      if (typeof folder.name !== "string" || !folder.name.trim() || bytes(folder.name) > 256 ||
          typeof folder.rootPath !== "string" || !folder.rootPath.startsWith("/") || folder.rootPath.includes("\0") || bytes(folder.rootPath) > 4096) throw new Error("The selected folder could not be verified. Choose the folder again.");
      const catalog = await api.getProjectCatalog();
      if (!live(captured)) return;
      validateProjectCatalog(catalog);
      const fresh = await api.getSnapshot();
      if (!live(captured)) return;
      if (fresh.revision !== captured.revision || (fresh.project?.id ?? null) !== captured.projectId ||
          catalog.projectRevision !== captured.revision || catalog.selectedProjectId !== captured.projectId) {
        if (fresh.revision >= captured.revision!) callbacks.current.onSnapshot(fresh);
        throw new Error("The selected project changed while choosing a folder. Open the folder again from the current project.");
      }
      if (owner.pending || owner.running || owner.selectionBlocked?.()) throw new Error("Finish the pending project or conversation request before opening this folder.");
      request = { commandId: crypto.randomUUID(), expectedProjectId: catalog.selectedProjectId, expectedProjectRevision: catalog.projectRevision,
        expectedCatalogRevision: catalog.revision, operation: { kind: "register", name: folder.name, rootPath: folder.rootPath } };
      owner.pending = request; owner.running = true; owner.choosing = false; notify(owner);
      const receipt = await submitProjectSelection(api, request);
      validateProjectOpenReceipt(receipt, request);
      const latest = await api.getSnapshot();
      if (latest.revision < receipt.projectRevision) throw new Error("Saved selection needs a workspace refresh.");
      await incorporateProjectSelection(api, request, receipt, latest);
      owner.pending = null;
      const active = current.current;
      if (active.active && active.api === captured.api && active.revision !== undefined && active.revision <= latest.revision &&
          (active.projectId === captured.projectId || active.projectId === receipt.projectId)) {
        callbacks.current.onSnapshot(latest);
        if (latest.project?.id === receipt.projectId) callbacks.current.onOpened(receipt.projectId !== captured.projectId);
      }
    } catch (failure) {
      if (live(captured)) {
        setError(request ? `${message(failure)} Check the saved outcome before opening another folder.` : message(failure));
        if (request) callbacks.current.onRecoveryNeeded?.();
      }
    } finally {
      owner.choosing = false;
      if (request) { owner.running = false; const selection = projectSelectionOwner(api); if (selection) owner.pending = selection.request; }
      notify(owner);
    }
  };
  return { openFolder, choosing: owner.choosing, error };
}

export function Projects({ api, snapshot, onSnapshot, onOpened, compact = false }: {
  api: Api; snapshot: AppSnapshot; onSnapshot: (snapshot: AppSnapshot) => void; onOpened: (changed: boolean) => void; compact?: boolean;
}) {
  const scope = useMemo(() => ({ api, revision: snapshot.revision, project: snapshot.project?.id ?? null, active: true }), [api, snapshot.revision, snapshot.project?.id]);
  const current = useRef(scope); current.current = scope;
  const callbacks = useRef({ onSnapshot, onOpened }); callbacks.current = { onSnapshot, onOpened };
  const owner = projectCatalogOwner(api);
  const [catalog, setCatalog] = useState<{ scope: typeof scope; view: ProjectCatalogView } | null>(null);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false); const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(owner.pending); const [checkedAbsent, setCheckedAbsent] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(() => Boolean(historyOwner(api).pending || historyOwner(api).running));
  const [, setOwnerRevision] = useState(0);
  const read = useRef(0);
  const live = (candidate: typeof scope) => candidate.active && current.current === candidate;
  const view = catalog?.scope === scope ? catalog.view : null;
  const folder = useProjectFolder({ api, snapshot, onSnapshot, onOpened });
  const locked = busy || owner.running || owner.choosing || Boolean(owner.pending) || Boolean(owner.selectionBlocked?.());
  const visibleProjects = view?.projects.filter(project => `${project.name} ${project.rootPath}`.toLocaleLowerCase().includes(query.trim().toLocaleLowerCase())) ?? [];

  async function refresh() {
    if (api.transport !== "native" || owner.running || owner.choosing) return;
    const captured = scope; const sequence = ++read.current;
    setBusy(true); setError(null); setCheckedAbsent(false);
    try {
      const selection = projectSelectionOwner(api);
      if (selection) {
        await selection.discover();
        owner.pending = selection.request;
        if (live(captured)) setPending(owner.pending);
      }
      const next = await api.getProjectCatalog();
      if (!live(captured) || sequence !== read.current) return;
      validateProjectCatalog(next);
      if (next.projectRevision !== captured.revision || next.selectedProjectId !== captured.project) {
        const latest = await api.getSnapshot();
        if (!live(captured) || sequence !== read.current) return;
        if (latest.revision < next.projectRevision) throw new Error("Workspace selection is changing. Refresh again.");
        onSnapshot(latest); return;
      }
      setCatalog({ scope: captured, view: next });
    } catch (failure) { if (live(captured) && sequence === read.current) { setCatalog(null); setError(message(failure)); } }
    finally { if (live(captured) && sequence === read.current) setBusy(false); }
  }
  useEffect(() => {
    scope.active = true; setCatalog(null); setBusy(false); setError(null); setPending(owner.pending); setCheckedAbsent(false);
    const changed = () => {
      if (!live(scope)) return;
      setPending(owner.pending); setOwnerRevision(value => value + 1);
      if (!owner.running && !owner.choosing && !owner.pending) void refresh();
    };
    owner.listeners.add(changed);
    void refresh();
    return () => { scope.active = false; read.current += 1; owner.listeners.delete(changed); };
  }, [scope]);

  async function accept(receipt: ProjectOpenReceipt, request: OpenProjectRequest, captured: typeof scope) {
    validateProjectOpenReceipt(receipt, request);
    // The original receipt is historical. Read today's selected workspace rather
    // than replaying its old snapshot when another selection has since committed.
    const latest = await api.getSnapshot();
    if (latest.revision < receipt.projectRevision) throw new Error("Saved selection needs a workspace refresh.");
    await incorporateProjectSelection(api, request, receipt, latest);
    owner.pending = null;
    const active = current.current;
    if (active.active && active.api === captured.api && active.revision <= latest.revision &&
        (active.project === captured.project || active.project === receipt.projectId)) {
      setPending(null); setCheckedAbsent(false); callbacks.current.onSnapshot(latest);
      if (request.operation.kind !== "remove" && (latest.project?.id === receipt.projectId || latest.project?.id === captured.project)) {
        callbacks.current.onOpened((latest.project?.id ?? null) !== captured.project);
      }
    }
  }
  async function submit(request: OpenProjectRequest) {
    if (api.transport !== "native" || owner.running || owner.choosing) return;
    const captured = scope;
    owner.running = true; owner.pending = request; setPending(request); setBusy(true); setError(null); setCheckedAbsent(false);
    notify(owner);
    try { await accept(await submitProjectSelection(api, request), request, captured); }
    catch (failure) { if (live(captured)) setError(`${message(failure)} Check the saved outcome before retrying.`); }
    finally { owner.running = false; const selection = projectSelectionOwner(api); if (selection) owner.pending = selection.request; if (live(captured)) setBusy(false); notify(owner); }
  }
  function begin(operation: OpenProjectRequest["operation"]) {
    if (!view || pending || owner.pending || busy || owner.running || owner.choosing || owner.selectionBlocked?.()) return;
    if (operation.kind === "remove" && (operation.projectId === view.selectedProjectId || !view.projects.some(project => project.id === operation.projectId))) return;
    if (operation.kind === "select" && operation.projectId === view.selectedProjectId) { onOpened(false); return; }
    void submit({ commandId: crypto.randomUUID(), expectedProjectId: view.selectedProjectId, expectedProjectRevision: view.projectRevision, expectedCatalogRevision: view.revision, operation });
  }
  async function reconcile() {
    const request = owner.pending;
    if (!request || owner.running) return;
    const captured = scope; owner.running = true; setBusy(true); setError(null); setCheckedAbsent(false);
    notify(owner);
    try {
      const receipt = await recoverProjectSelection(api, request);
      if (receipt) await accept(receipt, request, captured);
      else {
        const selection = projectSelectionOwner(api), noEffect = selection?.noEffect();
        if (selection && noEffect !== null && noEffect !== undefined) {
          if (live(captured)) setError(noEffect);
          await selection.acknowledgeNoEffect();
          owner.pending = null;
          if (live(captured)) setPending(null);
        } else if (live(captured)) {
          if (selection) setError("The original project request has not settled. Check again; no new request has been submitted.");
          else setCheckedAbsent(true);
        }
      }
    } catch (failure) { if (live(captured)) setError(message(failure)); }
    finally { owner.running = false; const selection = projectSelectionOwner(api); if (selection) owner.pending = selection.request; if (live(captured)) setBusy(false); notify(owner); }
  }
  return <div className={`projects-page${compact ? " projects-compact" : ""}`}><section className="projects-collection" aria-label="Local projects">
    <header className="projects-heading">
      {!compact && <div><h1>Projects</h1><p>Open a folder to start coding.</p></div>}
      <div className="projects-heading-actions">
        {api.transport === "native" && <button className="projects-button projects-button-primary" disabled={locked}
          onClick={() => void folder.openFolder()}><FolderOpen size={15} aria-hidden />{folder.choosing ? "Choosing folder…" : "Open folder"}</button>}
        <button className="projects-button projects-button-subtle projects-refresh" aria-label="Refresh projects" title="Refresh projects"
          onClick={() => void refresh()} disabled={api.transport !== "native" || busy || owner.running || owner.choosing}><RefreshCw size={15} aria-hidden /></button>
      </div>
    </header>
    {api.transport !== "native" ? <div className="projects-unavailable"><Folder size={26} strokeWidth={1.5} aria-hidden /><div><h3>Your folders live on your Mac</h3><p role="status">Saved local projects require the native desktop app.</p></div></div> : <>
      {(error || folder.error) && <div className="projects-alert" role="alert"><TriangleAlert size={16} aria-hidden /><p>{error ?? folder.error}</p></div>}
      {pending && <section className="projects-recovery" aria-label="Pending project request">
        <div className="projects-recovery-heading"><Clock3 size={17} aria-hidden /><div><h3>Check the last project request</h3><p>The saved outcome is not yet confirmed. Check it before opening another project.</p></div></div>
        <div className="projects-recovery-actions"><button className="projects-button" disabled={busy || owner.running || owner.choosing} onClick={() => void reconcile()}><RefreshCw size={13} aria-hidden />Check saved outcome</button>
          {api.projectSelection && <button className="projects-button" disabled={owner.choosing} onClick={() => {
            void projectSelectionOwner(api)!.stop().catch(failure => { if (live(scope)) setError(message(failure)); }).finally(() => notify(owner));
          }}>Stop project preparation</button>}
          {checkedAbsent && !api.projectSelection && <><button className="projects-button" disabled={busy || owner.running} onClick={() => void submit(pending)}>Retry same request</button>
            <button className="projects-button projects-button-subtle" disabled={busy || owner.running} onClick={() => { owner.pending = null; setPending(null); setCheckedAbsent(false); notify(owner); }}>Discard saved retry</button></>}
        </div>
        {checkedAbsent && <p className="projects-recovery-note">No saved outcome was found for this exact request. Discarding clears only the local retry; it does not undo a selection or establish the final outcome.</p>}
        <details className="projects-request-details"><summary>Request details</summary><dl><div><dt>Action</dt><dd>{pending.operation.kind === "register" ? `Register ${pending.operation.name}` : pending.operation.kind === "remove" ? "Remove from Projects" : "Open saved project"}</dd></div>
          <div><dt>Request ID</dt><dd><code>{pending.commandId}</code></dd></div></dl><p>Checking a saved outcome does not change the selected project.</p></details>
      </section>}
      <label className="projects-search"><Search size={15} aria-hidden /><input type="search" aria-label="Search saved projects" placeholder="Search projects…" value={query} onChange={event => setQuery(event.target.value)} /></label>
      <div className="projects-list-heading"><h3>Saved projects</h3>
        {(busy || owner.running) && <p role="status"><span className="projects-loading-dot" />{owner.running ? owner.pending?.operation.kind === "remove" ? "Removing project…" : "Opening project…" : "Loading projects…"}</p>}
      </div>
      {view && <>
        {!view.projects.length ? <div className="projects-empty"><FolderOpen size={24} strokeWidth={1.4} aria-hidden /><p>No projects yet. Open a folder to get started.</p></div>
          : !visibleProjects.length ? <p className="projects-empty" role="status">No projects match “{query}”.</p>
          : <ul className="projects-rows" aria-label="Saved project folders">{visibleProjects.map(project => {
            const selected = project.id === view.selectedProjectId;
            return <li className={`projects-row${selected ? " projects-row-selected" : ""}`} key={project.id}>
              <button className="projects-project" aria-label={`Open ${project.name}`} aria-current={selected ? "true" : undefined}
                disabled={locked} onClick={() => begin({ kind: "select", projectId: project.id })}>
              <span className="projects-folder-icon">{selected ? <FolderOpen size={20} strokeWidth={1.5} aria-hidden /> : <Folder size={20} strokeWidth={1.5} aria-hidden />}</span>
              <span className="projects-row-content"><strong>{project.name}</strong><span className="projects-path" title={project.rootPath}>{project.rootPath}</span></span>
              {selected ? <span className="projects-current"><Check size={13} aria-hidden />Current</span> : <ArrowUpRight size={15} aria-hidden />}
              </button>
              {!selected && <button className="projects-button projects-button-subtle projects-remove" disabled={locked}
                aria-label={`Remove ${project.name} from Projects`} title="Remove from Projects. Files and chat history are kept; open the folder again to restore."
                onClick={() => begin({ kind: "remove", projectId: project.id })}><X size={15} aria-hidden /></button>}
            </li>;
          })}</ul>}
      </>}
    </>}
  </section>
  {!compact && snapshot.project && <details className="projects-history-tools" open={historyOpen} onToggle={event => setHistoryOpen(event.currentTarget.open)}>
    <summary><span className="projects-history-icon"><History size={17} aria-hidden /></span><span><strong>History &amp; imports</strong><small>Bring previous work into {snapshot.project.name}</small></span><ChevronDown size={15} aria-hidden /></summary>
    <div className="projects-history-content"><ProjectHistory api={api} snapshot={snapshot}/></div>
  </details>}
  </div>;
}
