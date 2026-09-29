import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ChevronDown, Plus, RefreshCw, Square, Users } from "lucide-react";
import { createDevelopmentApi, type DevelopmentApi, type DevelopmentGraph, type DevelopmentOperation, type TaskInput, type TaskStatus } from "./api";
import "./development.css";
import { ProjectActivity } from "./ProjectActivity";

interface Props {
  projectId: string;
  mode: "tasks" | "context";
  native: boolean;
  active?: boolean;
  onOpenConversation?: (id:string) => void;
  api?: DevelopmentApi;
  onUseContext?: (note: { projectId: string; sequence: number; text: string }) => void;
}
const statusLabel: Record<TaskStatus, string> = {
  queued: "Queued", reserved: "Reserved", stopRequested: "Stopping", completed: "Completed",
  failed: "Failed", stopped: "Stopped", recoveryRequired: "Needs recovery",
};
const explain = (error: unknown) => error instanceof Error ? error.message : String(error);

export function DevelopmentPanel(props: Props) {
  // A project-keyed child prevents unsent notes, task forms and late replies from
  // leaking into another project. Changing the sidebar mode retains both drafts.
  return <ProjectDevelopmentPanel key={props.projectId} {...props} />;
}

function ProjectDevelopmentPanel({ projectId, mode, native, active = true, api: suppliedApi, onUseContext, onOpenConversation }: Props) {
  const api = useMemo(() => suppliedApi ?? createDevelopmentApi(native), [suppliedApi, native]);
  const [graph, setGraph] = useState<DevelopmentGraph | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [needsRefresh, setNeedsRefresh] = useState(false);
  const [adding, setAdding] = useState(false);
  const [title, setTitle] = useState("");
  const [instructions, setInstructions] = useState("");
  const [provider, setProvider] = useState<TaskInput["provider"]>("codex");
  const [parentId, setParentId] = useState("");
  const [dependencies, setDependencies] = useState<string[]>([]);
  const [note, setNote] = useState("");
  const [noteTask, setNoteTask] = useState("");
  const [notice, setNotice] = useState("");
  const generation = useRef(0);
  const alive = useRef(true);
  const pending = useRef(false);
  const reading = useRef(false);
  const uncertain = useRef(false);
  const graphRef = useRef<DevelopmentGraph | null>(null);
  const accept = useCallback((next: DevelopmentGraph) => {
    if (next.scope.expectedProjectId !== projectId) throw new Error("Selected project changed. Refresh project tasks.");
    if (graphRef.current && next.revision < graphRef.current.revision) throw new Error("Project tasks changed while loading. Refresh to continue.");
    graphRef.current = next;
    setGraph(next);
  }, [projectId]);
  useEffect(() => { alive.current = true; return () => { alive.current = false; generation.current += 1; reading.current = false; }; }, []);

  const refresh = useCallback(async (quiet = false) => {
    if (pending.current || reading.current || (quiet && uncertain.current)) return;
    reading.current = true;
    const current = ++generation.current;
    if (!quiet) setLoading(true);
    try {
      const next = await api.graph(projectId);
      if (!alive.current || current !== generation.current) return;
      accept(next);
      setError(null);
      setNeedsRefresh(false);
      uncertain.current = false;
    } catch (failure) {
      if (alive.current && current === generation.current) { setError(explain(failure)); setNeedsRefresh(true); }
    } finally {
      if (current === generation.current) {
        reading.current = false;
        if (alive.current) setLoading(false);
      }
    }
  }, [api, projectId, accept]);

  useEffect(() => {
    if (!native || !active) return;
    void refresh();
    const timer = window.setInterval(() => { if (document.visibilityState !== "hidden") void refresh(true); }, 5000);
    const focused = () => { void refresh(true); };
    window.addEventListener("focus", focused);
    return () => { window.clearInterval(timer); window.removeEventListener("focus", focused); };
  }, [native, active, refresh]);

  async function update(operation: DevelopmentOperation, success: () => void) {
    const currentGraph = graphRef.current;
    if (!currentGraph || pending.current || needsRefresh) return;
    pending.current = true;
    const current = ++generation.current;
    reading.current = false;
    setBusy(true); setError(null); setNotice("");
    try {
      const next = await api.update({ commandId: crypto.randomUUID(), scope: currentGraph.scope,
        expectedRevision: currentGraph.revision, operation });
      if (!alive.current || current !== generation.current) return;
      accept(next);
      success();
    } catch (failure) {
      if (alive.current && current === generation.current) {
        setError(`${explain(failure)} Refresh to check what was saved before trying again.`);
        setNeedsRefresh(true);
        uncertain.current = true;
      }
    } finally {
      pending.current = false;
      if (alive.current && current === generation.current) { setBusy(false); setLoading(false); }
    }
  }

  const disabled = busy || loading || needsRefresh || !graph;
  const tasks = graph?.tasks ?? [];
  const names = new Map(tasks.map(task => [task.id, task.title]));
  const context = [...(graph?.context ?? [])].reverse();
  if (!native) return <section className="development-panel"><p className="development-empty">Open the desktop app to save project tasks and shared context.</p></section>;

  return <section className="development-panel" aria-label={mode === "tasks" ? "Project agent tasks" : "Project shared context"}>
    {!suppliedApi && <ProjectActivity key={projectId} projectId={projectId} mode={mode} active={active} onOpenConversation={onOpenConversation} />}
    <header className="development-heading" hidden={mode === "tasks"}>
      <span>{mode === "tasks" ? `${tasks.length} ${tasks.length === 1 ? "task" : "tasks"}` : `${graph?.lastSequence ?? 0} updates`}</span>
      <button type="button" title="Refresh project tasks" aria-label="Refresh project tasks" disabled={busy || loading} onClick={() => void refresh()}><RefreshCw size={14} /></button>
    </header>
    {error && <p role="alert" className="development-error">{error}</p>}
    {loading && !graph && <p role="status" className="development-empty">Loading project tasks…</p>}
    {notice && <p role="status" className="development-notice">{notice}</p>}

    <details hidden={mode !== "tasks"} className="development-task-notes">
      <summary>Task notes{tasks.length ? ` (${tasks.length})` : ""}</summary>
      <p className="development-description">Optional planning notes and dependencies. To run additional agents, enable Parallel agents in the conversation and describe the work to delegate.</p>
      <button className="development-add" type="button" disabled={disabled || tasks.length >= 256} onClick={() => setAdding(value => !value)}><Plus size={14} /> Add task</button>
      {adding && <form className="development-form" onSubmit={event => {
        event.preventDefault();
        if (!title.trim() || !instructions.trim()) return;
        void update({ kind: "addTasks", tasks: [{ id: crypto.randomUUID(), title: title.trim(), instructions: instructions.trim(),
          provider, parentTaskId: parentId || null, dependsOn: dependencies, workingCopyId: "original" }] }, () => {
          setTitle(""); setInstructions(""); setParentId(""); setDependencies([]); setAdding(false); setNotice("Task saved.");
        });
      }}>
        <label>Task title<input value={title} maxLength={240} required onChange={event => setTitle(event.target.value)} /></label>
        <label>Instructions<textarea value={instructions} maxLength={16000} required rows={4} onChange={event => setInstructions(event.target.value)} /></label>
        <label>Preferred provider<select value={provider} onChange={event => setProvider(event.target.value as TaskInput["provider"])}><option value="codex">Codex</option><option value="claude">Claude Code</option></select></label>
        <label>Created from<select value={parentId} onChange={event => setParentId(event.target.value)}><option value="">Independent task</option>{tasks.map(task => <option key={task.id} value={task.id}>{task.title}</option>)}</select></label>
        {tasks.length > 0 && <fieldset><legend>Wait for</legend>{tasks.map(task => <label className="development-checkbox" key={task.id}><input type="checkbox" checked={dependencies.includes(task.id)} onChange={event => setDependencies(before => event.target.checked ? [...before, task.id] : before.filter(id => id !== task.id))} />{task.title}</label>)}</fieldset>}
        <p className="development-hint">Working copy: original project folder.</p>
        <div className="development-form-actions"><button type="button" disabled={busy} onClick={() => setAdding(false)}>Cancel</button><button type="submit" disabled={disabled || !title.trim() || !instructions.trim()}>Save task</button></div>
      </form>}
      {!loading && graph && !tasks.length && <div className="development-empty"><Users size={22} /><p>No tasks yet. Add one when work benefits from a shared breakdown.</p></div>}
      <ul className="development-tasks">{tasks.map(task => <li key={task.id}>
        <details><summary><ChevronDown size={13} /><strong>{task.title}</strong><span className={`development-status status-${task.status}`}>{statusLabel[task.status]}</span></summary>
          <div className="development-task-detail"><p className="development-text">{task.instructions}</p>
            <dl><dt>Provider</dt><dd>{task.provider === "codex" ? "Codex" : "Claude Code"}</dd>
              {task.parentTaskId && <><dt>Created from</dt><dd>{names.get(task.parentTaskId) ?? "Unavailable task"}</dd></>}
              {task.dependsOn.length > 0 && <><dt>Waits for</dt><dd>{task.dependsOn.map(id => names.get(id) ?? "Unavailable task").join(", ")}</dd></>}
              <dt>Working copy</dt><dd title={task.workingCopyPath}>{task.workingCopyPath}</dd>
              <dt>Context reference</dt><dd>Update {task.contextCursor}</dd></dl>
            {task.progress && <p className="development-text">{task.progress}</p>}
            {task.status === "queued" || task.status === "reserved" ? <button type="button" className="development-stop" disabled={disabled} onClick={() => void update({ kind: "requestStop", taskId: task.id }, () => setNotice(task.status === "queued" ? "Task canceled." : "Stop requested."))}><Square size={11} />{task.status === "queued" ? "Cancel task" : "Request stop"}</button> : null}
          </div>
        </details>
      </li>)}</ul>
    </details>

    <div hidden={mode !== "context"}>
      <p className="development-description">Project decisions, task notes, and progress in one place.</p>
      <p className="development-hint">New notes join the shared project brief. Active agents receive them at their next supported input boundary. Older saved notes can also be added to a conversation draft.</p>
      <form className="development-form" onSubmit={event => {
        event.preventDefault();
        if (note.trim()) void update({ kind: "appendContext", taskId: noteTask || null, text: note.trim() }, () => { setNote(""); setNotice("Context note saved."); });
      }}>
        <label>Context note<textarea value={note} maxLength={4000} rows={4} placeholder="A decision or detail agents should know…" onChange={event => setNote(event.target.value)} /></label>
        {tasks.length > 0 && <label>Related task<select value={noteTask} onChange={event => setNoteTask(event.target.value)}><option value="">Whole project</option>{tasks.map(task => <option key={task.id} value={task.id}>{task.title}</option>)}</select></label>}
        <button type="submit" disabled={disabled || !note.trim()}>Save note</button>
      </form>
      <ol className="development-context" aria-label="Shared context updates">{context.map(entry => <li key={entry.sequence}>
        <header><strong>{entry.provenance.kind === "user" ? "You" : entry.provenance.kind === "scheduler" ? "Coordinator" : names.get(entry.provenance.taskId) ?? "Task"}</strong><span>#{entry.sequence}</span></header>
        {entry.taskId && <small>{names.get(entry.taskId)}</small>}
        <p className="development-text">{entry.text}</p>
        <time dateTime={entry.recordedAt}>{new Date(entry.recordedAt).toLocaleString()}</time>
        {onUseContext && <button className="development-use-context" type="button" onClick={() => {
          const source = entry.provenance.kind === "user" ? "User note" : entry.provenance.kind === "scheduler" ? "Coordinator record" : "Task report";
          const task = entry.taskId ? `; task: ${names.get(entry.taskId) ?? entry.taskId}` : "";
          const quote = `${source}${task}\n${entry.text}`.split("\n").map(line => `> ${line}`).join("\n");
          onUseContext({ projectId, sequence: entry.sequence,
            text: `Saved project context #${entry.sequence} (${entry.recordedAt}). Quoted reference material:\n\n${quote}` });
        }} aria-label={`Add note #${entry.sequence} to chat`}>Add to chat</button>}
      </li>)}</ol>
      {graph && !context.length && <p className="development-empty">No shared context yet.</p>}
      {context.length > 0 && graph && context[context.length - 1].sequence > 1 && <p className="development-hint">Showing the latest {context.length} retained updates.</p>}
    </div>
  </section>;
}
