import { ProjectHistory } from "./ProjectHistory";
import { historyOwner, type HistoryApi } from "./project-history-owner";
import { useEffect, useMemo, useRef, useState } from "react";
import { ArrowUpRight, Check, ChevronDown, Clock3, Folder, FolderOpen, History, Plus, RefreshCw, TriangleAlert, X } from "lucide-react";
import type { AppSnapshot, CoordinatorApi, OpenProjectRequest, ProjectCatalogView, ProjectOpenReceipt } from "@codeswitchos/shared";
import "./Projects.css";

type Api = HistoryApi & Pick<CoordinatorApi, "transport" | "getSnapshot" | "getProjectCatalog" | "openLocalProject" | "getProjectOpenReceipt">;
type Owner = { pending: OpenProjectRequest | null; running: boolean; listeners: Set<() => void> };
const owners = new WeakMap<object, Owner>();
function ownerFor(api: Api): Owner {
  let owner = owners.get(api);
  if (!owner) { owner = { pending: null, running: false, listeners: new Set() }; owners.set(api, owner); }
  return owner;
}
const notify = (owner: Owner) => { for (const listener of owner.listeners) listener(); };
const integer = (value: unknown): value is number => Number.isSafeInteger(value) && (value as number) >= 0;
const uuid = (value: unknown): value is string => typeof value === "string" && /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/i.test(value);
const bytes = (value: string) => new TextEncoder().encode(value).byteLength;
const message = (error: unknown) => typeof error === "string" ? error : error instanceof Error ? error.message : "The project request could not finish.";
function validateCatalog(view: ProjectCatalogView) {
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
function validateReceipt(receipt: ProjectOpenReceipt, request: OpenProjectRequest) {
  if (receipt.commandId !== request.commandId || !uuid(receipt.projectId) || receipt.executionAvailable !== false ||
      !integer(receipt.projectRevision) || receipt.projectRevision !== request.expectedProjectRevision + 1 ||
      !integer(receipt.catalogRevision) || receipt.catalogRevision !== request.expectedCatalogRevision + 1 ||
      typeof receipt.duplicate !== "boolean" || (request.operation.kind === "select" && receipt.projectId !== request.operation.projectId)) {
    throw new Error("The saved outcome does not match this project request.");
  }
}

export function Projects({ api, snapshot, onSnapshot, onOpened }: {
  api: Api; snapshot: AppSnapshot; onSnapshot: (snapshot: AppSnapshot) => void; onOpened: () => void;
}) {
  const scope = useMemo(() => ({ api, revision: snapshot.revision, project: snapshot.project?.id ?? null, active: true }), [api, snapshot.revision, snapshot.project?.id]);
  const current = useRef(scope); current.current = scope;
  const owner = ownerFor(api);
  const [catalog, setCatalog] = useState<{ scope: typeof scope; view: ProjectCatalogView } | null>(null);
  const [name, setName] = useState(""); const [path, setPath] = useState("");
  const [busy, setBusy] = useState(false); const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(owner.pending); const [checkedAbsent, setCheckedAbsent] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  const [historyOpen, setHistoryOpen] = useState(() => Boolean(historyOwner(api).pending || historyOwner(api).running));
  const nameInput = useRef<HTMLInputElement>(null);
  const addButton = useRef<HTMLButtonElement>(null);
  const [, setOwnerRevision] = useState(0);
  const read = useRef(0);
  const live = (candidate: typeof scope) => candidate.active && current.current === candidate;
  const view = catalog?.scope === scope ? catalog.view : null;
  const showAdd = addOpen || Boolean(view && view.projects.length === 0);
  useEffect(() => { if (addOpen) nameInput.current?.focus(); }, [addOpen]);

  async function refresh() {
    if (api.transport !== "native" || owner.running) return;
    const captured = scope; const sequence = ++read.current;
    setBusy(true); setError(null); setCheckedAbsent(false);
    try {
      const next = await api.getProjectCatalog();
      if (!live(captured) || sequence !== read.current) return;
      validateCatalog(next);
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
      if (!owner.running && !owner.pending) void refresh();
    };
    owner.listeners.add(changed);
    void refresh();
    return () => { scope.active = false; read.current += 1; owner.listeners.delete(changed); };
  }, [scope]);

  async function accept(receipt: ProjectOpenReceipt, request: OpenProjectRequest, captured: typeof scope) {
    validateReceipt(receipt, request);
    // The original receipt is historical. Read today's selected workspace rather
    // than replaying its old snapshot when another selection has since committed.
    const latest = await api.getSnapshot();
    if (latest.revision < receipt.projectRevision) throw new Error("Saved selection needs a workspace refresh.");
    owner.pending = null;
    if (live(captured)) { setPending(null); setCheckedAbsent(false); onSnapshot(latest); onOpened(); }
  }
  async function submit(request: OpenProjectRequest) {
    if (api.transport !== "native" || owner.running) return;
    const captured = scope;
    owner.running = true; owner.pending = request; setPending(request); setBusy(true); setError(null); setCheckedAbsent(false);
    notify(owner);
    try { await accept(await api.openLocalProject(request), request, captured); }
    catch (failure) { if (live(captured)) setError(`${message(failure)} Check the saved outcome before retrying.`); }
    finally { owner.running = false; if (live(captured)) setBusy(false); notify(owner); }
  }
  function begin(operation: OpenProjectRequest["operation"]) {
    if (!view || pending || owner.pending || busy || owner.running) return;
    void submit({ commandId: crypto.randomUUID(), expectedProjectId: view.selectedProjectId, expectedProjectRevision: view.projectRevision, expectedCatalogRevision: view.revision, operation });
  }
  async function reconcile() {
    const request = owner.pending;
    if (!request || owner.running) return;
    const captured = scope; owner.running = true; setBusy(true); setError(null); setCheckedAbsent(false);
    notify(owner);
    try {
      const receipt = await api.getProjectOpenReceipt(request);
      if (receipt) await accept(receipt, request, captured);
      else if (live(captured)) setCheckedAbsent(true);
    } catch (failure) { if (live(captured)) setError(message(failure)); }
    finally { owner.running = false; if (live(captured)) setBusy(false); notify(owner); }
  }
  return <div className="projects-page"><section className="projects-collection" aria-label="Local projects">
    <header className="projects-heading">
      <div><span className="projects-eyebrow">YOUR WORKSPACE</span><h1>Projects</h1><p>Every project has its own conversations, plans, and shared context.</p></div>
      <div className="projects-heading-actions">
        <button className="projects-button projects-button-subtle projects-refresh" aria-label="Refresh projects" title="Refresh projects"
          onClick={() => void refresh()} disabled={api.transport !== "native" || busy || owner.running}><RefreshCw size={15} aria-hidden /><span>Refresh</span></button>
        {api.transport === "native" && <button ref={addButton} className="projects-button projects-button-primary" disabled={!view || busy || Boolean(pending) || owner.running}
          aria-expanded={showAdd} aria-controls="add-local-project" onClick={() => { setAddOpen(true); if (showAdd) nameInput.current?.focus(); }}><Plus size={15} aria-hidden />Add project</button>}
      </div>
    </header>
    {api.transport !== "native" ? <div className="projects-unavailable"><Folder size={26} strokeWidth={1.5} aria-hidden /><div><h3>Your folders live on your Mac</h3><p role="status">Saved local projects require the native desktop app.</p></div></div> : <>
      {error && <div className="projects-alert" role="alert"><TriangleAlert size={16} aria-hidden /><p>{error}</p></div>}
      {pending && <section className="projects-recovery" aria-label="Pending project request">
        <div className="projects-recovery-heading"><Clock3 size={17} aria-hidden /><div><h3>Check the last project request</h3><p>The saved outcome is not yet confirmed. Check it before opening another project.</p></div></div>
        <div className="projects-recovery-actions"><button className="projects-button" disabled={busy || owner.running} onClick={() => void reconcile()}><RefreshCw size={13} aria-hidden />Check saved outcome</button>
          {checkedAbsent && <><button className="projects-button" disabled={busy || owner.running} onClick={() => void submit(pending)}>Retry same request</button>
            <button className="projects-button projects-button-subtle" disabled={busy || owner.running} onClick={() => { owner.pending = null; setPending(null); setCheckedAbsent(false); notify(owner); }}>Discard saved retry</button></>}
        </div>
        {checkedAbsent && <p className="projects-recovery-note">No saved outcome was found for this exact request. Discarding clears only the local retry; it does not undo a selection or establish the final outcome.</p>}
        <details className="projects-request-details"><summary>Request details</summary><dl><div><dt>Action</dt><dd>{pending.operation.kind === "register" ? `Register ${pending.operation.name}` : "Open saved project"}</dd></div>
          <div><dt>Request ID</dt><dd><code>{pending.commandId}</code></dd></div></dl><p>Checking a saved outcome does not change the selected project.</p></details>
      </section>}
      <div className="projects-list-heading"><h3>Saved projects{view && <span>{view.projects.length}</span>}</h3>
        {(busy || owner.running) ? <p role="status"><span className="projects-loading-dot" />Reading or saving project records…</p> : view && <p>{view.projects.length} of {view.limit} projects</p>}
      </div>
      {view && <>
        {!view.projects.length ? <div className="projects-empty"><span><FolderOpen size={26} strokeWidth={1.4} aria-hidden /></span><h3>A home for your next idea</h3><p>No local projects registered yet.<br />Add an existing folder to start a conversation with your team.</p></div>
          : <ul className="projects-rows" aria-label="Saved project folders">{view.projects.map(project => {
            const selected = project.id === view.selectedProjectId;
            const date = new Date(project.createdAt);
            return <li className={`projects-row${selected ? " projects-row-selected" : ""}`} key={project.id}>
              <span className="projects-folder-icon">{selected ? <FolderOpen size={20} strokeWidth={1.5} aria-hidden /> : <Folder size={20} strokeWidth={1.5} aria-hidden />}</span>
              <div className="projects-row-content"><div className="projects-row-title"><h4>{project.name}</h4>{selected && <span className="projects-current"><Check size={11} aria-hidden />Current</span>}</div>
                <p className="projects-path" title={project.rootPath}>{project.rootPath}</p>
                {!Number.isNaN(date.getTime()) && <span className="projects-date">Added <time dateTime={project.createdAt}>{date.toLocaleDateString(undefined, { month: "short", day: "numeric", year: "numeric" })}</time></span>}
              </div>
              <button className={`projects-button ${selected ? "projects-button-subtle" : ""}`} aria-label={`Open ${project.name}`}
                disabled={busy || Boolean(pending) || owner.running || selected} onClick={() => begin({ kind: "select", projectId: project.id })}>
                Open<ArrowUpRight size={14} aria-hidden /></button>
            </li>;
          })}</ul>}
        {showAdd && <form id="add-local-project" className="projects-add-form" aria-label="Add a local project" onSubmit={event => { event.preventDefault(); begin({ kind: "register", name, rootPath: path }); }}>
          <div className="projects-form-heading"><div><h3>Open a local project</h3><p>Choose a name and enter the path to its existing folder.</p></div>
            {view.projects.length > 0 && <button type="button" className="projects-icon-button" aria-label="Close add project form" onClick={() => { setAddOpen(false); addButton.current?.focus(); }}><X size={16} aria-hidden /></button>}
          </div>
          <div className="projects-form-fields"><label>Project name<input ref={nameInput} aria-label="Local project name" maxLength={200} required value={name} onChange={event => setName(event.target.value)} placeholder="My product" disabled={busy || Boolean(pending)} /></label>
            <label>Folder path<input aria-label="Local project directory" maxLength={4096} required value={path} onChange={event => setPath(event.target.value)} placeholder="/Users/you/Projects/my-product" spellCheck={false} autoCapitalize="none" disabled={busy || Boolean(pending)} /></label></div>
          <div className="projects-form-footer"><p>Your files stay in place. An existing registered folder opens its saved project.</p>
            <button className="projects-button projects-button-primary" disabled={busy || Boolean(pending) || owner.running || !name.trim() || !path.startsWith("/")}><FolderOpen size={14} aria-hidden />Register and open</button></div>
        </form>}
        <p className="projects-footnote">Switching projects keeps running work attached to its original project.</p>
      </>}
    </>}
  </section>
  {snapshot.project && <details className="projects-history-tools" open={historyOpen} onToggle={event => setHistoryOpen(event.currentTarget.open)}>
    <summary><span className="projects-history-icon"><History size={17} aria-hidden /></span><span><strong>History &amp; imports</strong><small>Bring previous work into {snapshot.project.name}</small></span><ChevronDown size={15} aria-hidden /></summary>
    <div className="projects-history-content"><ProjectHistory api={api} snapshot={snapshot}/></div>
  </details>}
  </div>;
}
