import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { AlertCircle, CheckCircle2, FileDiff, FileText, FolderOpen, RefreshCw, Search, X } from "lucide-react";
import type { CoordinatorApi, ProjectDiffEntry, ProjectDiffView, ProjectFileDiffView } from "@codeswitchos/shared";
import "./ProjectDiff.css";

type Api = Pick<CoordinatorApi, "transport" | "getProjectDiff" | "getProjectFileDiff">;
const labels: Record<ProjectDiffEntry["content"], string> = {
  text: "Text", binary: "Binary — no text patch", tooLarge: "Oversized — content unavailable",
  unsafePath: "Symlink or special path — content unavailable", conflicted: "Index conflict — patch unavailable", unavailable: "Content unavailable",
};
const digest = (value: string) => /^[a-f0-9]{64}$/.test(value);
const message = (error: unknown) => typeof error === "string" ? error : error instanceof Error ? error.message : "Inspection could not complete. Refresh the changed-file list.";
const sameEntry = (a: ProjectDiffEntry, b: ProjectDiffEntry) => a.id === b.id && a.path === b.path && a.oldPath === b.oldPath && a.layer === b.layer && a.change === b.change && a.content === b.content && a.oldBytes === b.oldBytes && a.newBytes === b.newBytes;
const byteLength = (value: string) => new TextEncoder().encode(value).byteLength;
const fixedLimits = { maxPaths: 10000, maxChanges: 200, maxFileBytes: 262144, maxTotalBytes: 67108864, maxPatchBytes: 65536, maxLines: 4000 };
const pathValid = (value: unknown): value is string => typeof value === "string" && value.length > 0 && byteLength(value) <= 4096 && !/[\\:\u0000-\u001f\u007f-\u009f\u2000-\u200f\u202a-\u202e\u2060-\u206f\ufeff]/.test(value) && value.split("/").every(part => part !== "" && part !== "." && part !== ".." && part.replace(/[ .]+$/, "").toLowerCase() !== ".git");
const sizeValid = (value: number | null) => value === null || Number.isSafeInteger(value) && value >= 0;
function entryValid(entry: ProjectDiffEntry) {
  return digest(entry.id) && pathValid(entry.path) && (entry.oldPath === null || pathValid(entry.oldPath)) &&
    ["staged", "working"].includes(entry.layer) && ["added", "modified", "deleted", "renamed", "conflicted", "unavailable"].includes(entry.change) && Object.hasOwn(labels, entry.content) &&
    (entry.change === "renamed" ? entry.oldPath !== null : entry.oldPath === null) && sizeValid(entry.oldBytes) && sizeValid(entry.newBytes);
}
function validate(view: ProjectDiffView, projectId: string, revision: number) {
  const data = view.inspection;
  if (view.projectId !== projectId || view.projectRevision !== revision || !digest(data.inspectionDigest) || !digest(data.indexDigest) ||
    Object.entries(fixedLimits).some(([key, cap]) => data.limits[key as keyof typeof fixedLimits] !== cap) ||
    data.entries.length > 200 || !Number.isSafeInteger(data.totalChanges) || data.totalChanges < data.entries.length || data.totalChanges > 20000 ||
    !Number.isSafeInteger(data.visitedPaths) || data.visitedPaths < 0 || data.visitedPaths > 10000 ||
    new Set(data.entries.map(e => e.id)).size !== data.entries.length || data.entries.some(e => !entryValid(e)))
    throw new Error("The inspection does not match the selected project or has invalid entry identities. Refresh the workspace.");
}
/** Explicit reads of the current original project. No live/model or write actions. */
export function ProjectDiff({ api, projectId, projectRevision }: { api: Api; projectId: string | null; projectRevision: number }) {
  const scope = useMemo(() => ({ api, projectId, projectRevision, active: true }), [api, projectId, projectRevision]);
  const current = useRef(scope); current.current = scope;
  const listSequence = useRef(0); const fileSequence = useRef(0); const reading = useRef(false);
  const [saved, setSaved] = useState<{ scope: typeof scope; view: ProjectDiffView } | null>(null);
  const [opened, setOpened] = useState<{ scope: typeof scope; view: ProjectFileDiffView } | null>(null);
  const [loading, setLoading] = useState(false); const [fileLoading, setFileLoading] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [selected, setSelected] = useState<{ scope: typeof scope; inspectionDigest: string; entryId: string } | null>(null);
  const [query, setQuery] = useState("");
  const [layer, setLayer] = useState<"all" | ProjectDiffEntry["layer"]>("all");
  const live = (candidate: typeof scope) => candidate.active && current.current === candidate;
  useEffect(() => { scope.active = true; reading.current = false; setLoading(false); setFileLoading(null); setError(null); setSelected(null); setQuery(""); setLayer("all"); return () => { scope.active = false; }; }, [scope]);
  const view = saved?.scope === scope ? saved.view : null;
  const selectedEntry = selected?.scope === scope && view && selected.inspectionDigest === view.inspection.inspectionDigest
    ? view.inspection.entries.find(entry => entry.id === selected.entryId) ?? null : null;
  const file = opened?.scope === scope && opened.view.file.inspectionDigest === view?.inspection.inspectionDigest
    && opened.view.file.entry.id === selectedEntry?.id ? opened.view.file : null;
  const entries = view?.inspection.entries ?? [];
  const normalizedQuery = query.trim().toLocaleLowerCase();
  const filtered = entries.filter(entry => (layer === "all" || entry.layer === layer)
    && (!normalizedQuery || entry.path.toLocaleLowerCase().includes(normalizedQuery) || entry.oldPath?.toLocaleLowerCase().includes(normalizedQuery)));
  const staged = entries.filter(entry => entry.layer === "staged").length;
  const working = entries.length - staged;
  let inHunk = false;
  const patchLines = (file?.patch?.split("\n") ?? []).map(text => {
    if (text.startsWith("@@")) { inHunk = true; return { text, kind: "hunk" }; }
    if (!inHunk && (text.startsWith("+++ ") || text.startsWith("--- "))) return { text, kind: "metadata" };
    return { text, kind: text.startsWith("+") ? "addition" : text.startsWith("-") ? "deletion" : "context" };
  });
  const additions = patchLines.filter(line => line.kind === "addition").length;
  const deletions = patchLines.filter(line => line.kind === "deletion").length;
  async function refresh() {
    if (api.transport !== "native" || !projectId || reading.current) return;
    const owner = scope; const seq = ++listSequence.current; ++fileSequence.current;
    reading.current = true; setLoading(true); setFileLoading(null); setSaved(null); setOpened(null); setSelected(null); setError(null);
    try {
      const next = await api.getProjectDiff({ expectedProjectId: projectId, expectedProjectRevision: projectRevision });
      if (!live(owner) || seq !== listSequence.current) return;
      validate(next, projectId, projectRevision); setSaved({ scope: owner, view: next });
    } catch (cause) { if (live(owner) && seq === listSequence.current) setError(message(cause)); }
    finally { if (live(owner) && seq === listSequence.current) { reading.current = false; setLoading(false); } }
  }
  async function open(entry: ProjectDiffEntry) {
    if (!view || !projectId || loading) return;
    const owner = scope; const seq = ++fileSequence.current; const exact = view.inspection.inspectionDigest;
    setSelected({ scope: owner, inspectionDigest: exact, entryId: entry.id });
    setOpened(null); setError(null);
    // Unsupported entries can be inspected without attempting to read their contents.
    // Selecting one also retires any in-flight patch for a previously selected file.
    if (entry.content !== "text") { setFileLoading(null); return; }
    setFileLoading(entry.id);
    try {
      const next = await api.getProjectFileDiff({ expectedProjectId: projectId, expectedProjectRevision: projectRevision, inspectionDigest: exact, entryId: entry.id });
      if (!live(owner) || seq !== fileSequence.current) return;
      if (next.projectId !== projectId || next.projectRevision !== projectRevision || next.file.inspectionDigest !== exact || !sameEntry(next.file.entry, entry) || (next.file.patch !== null && (typeof next.file.patch !== "string" || byteLength(next.file.patch) > 65536)))
        throw new Error("The file reply does not match this inspection. Refresh the changed-file list.");
      setOpened({ scope: owner, view: next });
    } catch (cause) { if (live(owner) && seq === fileSequence.current) { setError(message(cause)); setSaved(null); } }
    finally { if (live(owner) && seq === fileSequence.current) setFileLoading(null); }
  }
  return <section className="project-diff" aria-label="Local project diff">
    <header className="project-diff-header">
      <div className="project-diff-heading"><span className="project-diff-eyebrow">YOUR WORKSPACE</span>
        <div className="project-diff-title"><h1>Changes</h1><span className="project-diff-readonly">Read only</span></div>
        <p>Review the staged and working-tree changes in your project.</p>
      </div>
      <button className="button secondary project-diff-refresh" disabled={api.transport !== "native" || !projectId || loading} onClick={() => void refresh()}>
        <RefreshCw size={14} aria-hidden="true" className={loading ? "project-diff-spinning" : undefined} />{loading ? "Inspecting…" : "Refresh changed files"}
      </button>
    </header>
    {api.transport !== "native" ? <div className="project-diff-empty" role="status"><FileDiff size={30} aria-hidden="true" />
      <h3>Changes are available in the desktop app</h3><p>Project diff is unavailable in browser preview. Open the native desktop app.</p>
    </div> : !projectId ? <div className="project-diff-empty" role="status"><FolderOpen size={30} aria-hidden="true" />
      <h3>Choose a project to review</h3><p>Open a local Git project first.</p>
    </div> : <>
      {error && <div className="project-diff-error" role="alert"><AlertCircle size={18} aria-hidden="true" /><div><strong>Changes could not be loaded</strong><p>{error}</p></div></div>}
      {!view && <div className="project-diff-empty" role={loading ? "status" : undefined} aria-busy={loading}>
        {loading ? <RefreshCw size={28} aria-hidden="true" className="project-diff-spinning" /> : <FileDiff size={30} aria-hidden="true" />}
        <h3>{loading ? "Checking your project…" : error ? "Refresh to try again" : "Review what changed"}</h3>
        <p>{loading ? "Reading the current staged and working-tree changes." : error
          ? "The previous inspection has been cleared. Refresh changed files for a current view."
          : "Choose Refresh changed files to inspect the current checkout."}</p>
      </div>}
      {view && <>
        <div className="project-diff-summary">
          <p role="status"><strong>{view.inspection.totalChanges}</strong> change {view.inspection.totalChanges === 1 ? "entry" : "entries"} observed
            <span className="project-diff-summary-separator">·</span><span>{staged} staged · {working} working{view.inspection.truncated ? " shown" : ""}</span></p>
          <span>Checked <time dateTime={view.observedAt}>{new Date(view.observedAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time></span>
        </div>
        {view.inspection.truncated && <p className="project-diff-notice" role="status">Showing the first {view.inspection.entries.length} change entries. This is partial coverage.</p>}
        {!entries.length ? <div className="project-diff-empty project-diff-clean"><CheckCircle2 size={32} aria-hidden="true" /><h3>No changes to review</h3>
          <p>No changes were found within this inspection’s supported scope.</p>
        </div> : <div className="project-diff-workspace">
          <aside className="project-diff-files" aria-label="Changed files">
            <div className="project-diff-file-tools">
              <label className="project-diff-search"><Search size={14} aria-hidden="true" /><span className="project-diff-sr-only">Filter changed files</span>
                <input type="search" value={query} onChange={event => setQuery(event.target.value)} placeholder="Find a file…" />
              </label>
              <div className="project-diff-filters" role="group" aria-label="Filter change layer">
                {(["all", "staged", "working"] as const).map(value => <button type="button" key={value} aria-pressed={layer === value}
                  onClick={() => setLayer(value)}>{value === "all" ? "All" : value === "staged" ? "Staged" : "Working"}<span>{value === "all" ? entries.length : value === "staged" ? staged : working}</span></button>)}
              </div>
              <div className="project-diff-file-count">{filtered.length} of {entries.length} changes</div>
            </div>
            <ul className="project-diff-list">{filtered.map(entry => {
              const slash = entry.path.lastIndexOf("/");
              const filename = entry.path.slice(slash + 1);
              const directory = slash < 0 ? null : entry.path.slice(0, slash);
              return <li key={entry.id}>
                <button type="button" className={`project-diff-file${entry.id === selectedEntry?.id ? " selected" : ""}`}
                  onClick={() => void open(entry)} disabled={fileLoading === entry.id} aria-pressed={entry.id === selectedEntry?.id}
                  aria-label={entry.content === "text" ? `View ${entry.layer} patch for ${entry.path}` : `Inspect ${entry.layer} file ${entry.path}`} title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}>
                  <FileText size={16} aria-hidden="true" className="project-diff-file-icon" />
                  <span className="project-diff-file-copy"><strong>{filename}</strong>{directory && <span className="project-diff-directory">{directory}</span>}
                    {entry.oldPath && <span className="project-diff-old-path">From {entry.oldPath}</span>}
                    <span className="project-diff-file-meta">{entry.layer === "staged" ? "Staged" : "Working tree"}</span>
                    {entry.content !== "text" && <span className="project-diff-file-meta">{labels[entry.content]}</span>}
                  </span>
                  <span className={`project-diff-change project-diff-change-${entry.change}`} title={entry.change} aria-label={entry.change}>{entry.change === "unavailable" ? "?" : entry.change.slice(0, 1).toUpperCase()}</span>
                </button>
              </li>;
            })}</ul>
            {!filtered.length && <div className="project-diff-no-matches"><Search size={20} aria-hidden="true" /><p>No matching files</p><button type="button" onClick={() => { setQuery(""); setLayer("all"); }}>Clear filters</button></div>}
          </aside>
          <div className="project-diff-viewer" aria-label="File review">
            {!selectedEntry ? <div className="project-diff-empty project-diff-select-empty"><FileDiff size={32} aria-hidden="true" /><h3>Select a file to review</h3><p>Choose a changed file to see its patch and details.</p></div> : <>
              <div className="project-diff-file-heading"><div><span className="project-diff-file-breadcrumb">{selectedEntry.layer === "staged" ? "STAGED CHANGE" : "WORKING TREE CHANGE"}</span><h3>{selectedEntry.path}</h3>
                {selectedEntry.oldPath && <p>Renamed from <code>{selectedEntry.oldPath}</code></p>}</div>
                {file?.patch && <span className="project-diff-line-stats" aria-label={`${additions} added lines and ${deletions} removed lines${file.patchTruncated ? " in displayed patch" : ""}`}><span>+{additions}</span><span>−{deletions}</span>{file.patchTruncated && <small>shown</small>}</span>}
              </div>
              {!filtered.some(entry => entry.id === selectedEntry.id) && <div className="project-diff-filtered-selection">This file is hidden by your filters.<button type="button" onClick={() => { setQuery(""); setLayer("all"); }}><X size={12} aria-hidden="true" />Clear filters</button></div>}
              {fileLoading === selectedEntry.id ? <div className="project-diff-empty project-diff-select-empty" role="status"><RefreshCw size={24} aria-hidden="true" className="project-diff-spinning" /><h3>Loading patch…</h3><p>Checking that this file still matches the inspection.</p></div>
                : selectedEntry.content !== "text" ? <div className="project-diff-empty project-diff-select-empty"><FileText size={30} aria-hidden="true" /><h3>{labels[selectedEntry.content]}</h3><p>This change is listed, but a text comparison is not available.</p>
                  <dl className="project-diff-size"><div><dt>Before</dt><dd>{selectedEntry.oldBytes === null ? "Unavailable" : `${selectedEntry.oldBytes.toLocaleString()} bytes`}</dd></div><div><dt>After</dt><dd>{selectedEntry.newBytes === null ? "Unavailable" : `${selectedEntry.newBytes.toLocaleString()} bytes`}</dd></div></dl>
                </div> : file && <article className="project-diff-patch" aria-label={`Patch for ${file.entry.path}`}>
                  <div className="project-diff-patch-caption"><span>{file.entry.layer === "staged" ? "HEAD → index" : "Index → working tree"}</span><span>Rechecked against this inspection</span></div>
                  {file.patchTruncated && <p className="project-diff-notice" role="status">Patch exceeds the fixed display bounds; this is not a complete diff.</p>}
                  {file.patch !== null ? file.patch ? <pre tabIndex={0} aria-label={`Diff content for ${file.entry.path}`}><code>{patchLines.map((line, index) => <Fragment key={index}><span className={`project-diff-line ${line.kind}`}>{line.text}</span>{index < patchLines.length - 1 ? "\n" : ""}</Fragment>)}</code></pre>
                    : <div className="project-diff-empty project-diff-select-empty"><FileDiff size={28} aria-hidden="true" /><h3>Metadata change</h3><p>Only metadata changed; there are no text hunks.</p></div>
                    : <div className="project-diff-empty project-diff-select-empty"><FileDiff size={28} aria-hidden="true" /><h3>No text preview</h3><p>Text patch unavailable at these bounds.</p></div>}
                </article>}
            </>}
          </div>
        </div>}
        <details className="project-diff-inspection"><summary>Inspection identity and limits</summary><dl><dt>HEAD</dt><dd><code>{view.inspection.head ?? "Unborn branch"}</code></dd><dt>Inspection digest</dt><dd><code>{view.inspection.inspectionDigest}</code></dd><dt>Index digest</dt><dd><code>{view.inspection.indexDigest}</code></dd><dt>Observed</dt><dd>{new Date(view.observedAt).toLocaleString()} · {view.inspection.visitedPaths.toLocaleString()} paths visited</dd></dl>
          <p>Up to {view.inspection.limits.maxPaths.toLocaleString()} visited paths, {view.inspection.limits.maxChanges} displayed entries, {view.inspection.limits.maxFileBytes.toLocaleString()} bytes per text candidate, and {view.inspection.limits.maxPatchBytes.toLocaleString()} patch bytes. Standard physical .git checkouts and index versions 2–3 only. Linked worktrees, packed object databases, shallow/redirected metadata and sparse indexes are unsupported. Packed refs are supported separately. Unsafe or non-UTF8 path spellings are rejected; symlink contents and submodules are not followed.</p>
          <p>Local .gitignore and .git/info/exclude rules apply to untracked paths; global ignore configuration is not loaded. Byte-identical renames are paired.</p>
        </details>
      </>}
      <p className="project-diff-footnote">Read-only inspection of your original project. External edits can occur after any inspection.</p>
    </>}
  </section>;
}
