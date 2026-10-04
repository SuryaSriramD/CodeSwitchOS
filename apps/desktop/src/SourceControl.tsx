import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { AlignJustify, Check, Columns2, Download, FileText, GitBranch, GitCommitHorizontal, Minus, Plus, RefreshCw, Upload, X } from "lucide-react";
import type { ScmDiff, ScmFileEntry, ScmStatus } from "@codeswitchos/shared";
import { sourceControlOwner, sourceControlUnavailable, terminalOperation, type ScmApi, type SourceControlOwner } from "./source-control-owner";
import "./SourceControl.css";
import { GitWorkspacePanel } from "./GitWorkspacePanel";

export type SourceControlProps = {
  api: ScmApi;
  projectId: string | null;
  projectRevision: number;
  active?: boolean;
  preferredWorkingCopyId?: string | null;
  onDiff: (diff: ScmDiff | null) => void;
  onStatus?: (status: ScmStatus | null) => void;
  onWorkingCopyChange?: (copyId: string) => void;
};
const indexChanged = (entry: ScmFileEntry) => !["", " ", ".", "?", "!"].includes(entry.indexStatus);
const worktreeChanged = (entry: ScmFileEntry) => entry.indexStatus === "?" || !["", " ", ".", "!"].includes(entry.worktreeStatus);
const fileName = (path: string) => path.slice(path.lastIndexOf("/") + 1);

export function SourceControl({ api, projectId, projectRevision, active = true, preferredWorkingCopyId, onDiff, onStatus, onWorkingCopyChange }: SourceControlProps) {
  const owner = useMemo(() => sourceControlOwner(api, projectId ?? ""), [api, projectId]);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const callbacks = useRef({ onDiff, onStatus }); callbacks.current = { onDiff, onStatus };
  const [branchName, setBranchName] = useState("");
  const [branchForm, setBranchForm] = useState(false);
  const [fileFilter, setFileFilter] = useState("");
  const routedCopy = useRef<string | null>(null);
  const current = owner.revision === projectRevision;
  const status = current ? owner.status : null;
  const diff = current ? owner.diff : null;
  useEffect(() => {
    owner.bind(projectRevision); setBranchName(""); setBranchForm(false); setFileFilter("");
    return () => { callbacks.current.onDiff(null); callbacks.current.onStatus?.(null); };
  }, [owner, projectRevision]);
  useEffect(() => {
    if (!active || !projectId || !owner.available) return;
    const refresh = () => { void owner.refresh(); void owner.checkOperation(); };
    refresh();
    const statusTimer = window.setInterval(() => { if (document.visibilityState !== "hidden") void owner.refresh(); }, 5000);
    const operationTimer = window.setInterval(() => { if (owner.pending) void owner.checkOperation(); }, 1200);
    window.addEventListener("focus", refresh);
    const visible = () => { if (document.visibilityState === "visible") refresh(); };
    document.addEventListener("visibilitychange", visible);
    return () => { window.clearInterval(statusTimer); window.clearInterval(operationTimer); window.removeEventListener("focus", refresh); document.removeEventListener("visibilitychange", visible); };
  }, [owner, projectId, projectRevision, active]);
  useEffect(() => { callbacks.current.onDiff(diff); }, [owner, diff, projectRevision]);
  useEffect(() => { callbacks.current.onStatus?.(status); }, [owner, status, projectRevision]);
  useEffect(() => {
    const key = preferredWorkingCopyId ? `${projectId}:${preferredWorkingCopyId}` : null;
    if (!key) { routedCopy.current = null; return; }
    if (routedCopy.current === key || !status) return;
    const copy = status.workingCopies.find(item => item.workingCopyId === preferredWorkingCopyId || item.id === preferredWorkingCopyId || (preferredWorkingCopyId === "original" && item.kind === "original"));
    if (copy) { routedCopy.current = key; owner.selectRepository(copy.id); }
  }, [owner, projectId, preferredWorkingCopyId, status]);

  const selectCopy = (repositoryId: string) => {
    const copy=status?.workingCopies.find(copy=>copy.id===repositoryId);
    setFileFilter(""); owner.selectRepository(repositoryId);
    if(copy)onWorkingCopyChange?.(copy.workingCopyId??(copy.kind==="original"?"original":copy.id));
  };
  const entries = status?.entries ?? [];
  const conflicts = entries.filter(entry => entry.conflicted);
  const staged = entries.filter(entry => !entry.conflicted && indexChanged(entry));
  const changes = entries.filter(entry => !entry.conflicted && worktreeChanged(entry));
  const query = fileFilter.trim().toLocaleLowerCase();
  const matches = (entry: ScmFileEntry) => !query || entry.path.toLocaleLowerCase().includes(query) || !!entry.oldPath?.toLocaleLowerCase().includes(query);
  const matchingCount = entries.filter(matches).length;
  // A collection or filter change starts at page one; file actions retain the rendered status snapshot.
  const pageKey = JSON.stringify([projectId, projectRevision, status?.repositoryId, status?.stateToken, query]);
  const canWrite = current && owner.canWrite;
  const remote = owner.remote;
  const setUpstream = !!status?.branch && status.upstream !== `${remote}/${status.branch}`;
  const selectedCopy = status?.workingCopies.find(copy => copy.id === status.repositoryId);

  return <section className="source-control" aria-label="Source control">
    <header className="scm-heading"><h2>{selectedCopy?.name ?? "Repository"}</h2>
      <button type="button" className="scm-icon-button" aria-label="Refresh source control" title="Refresh source control"
        disabled={!projectId || !owner.available || owner.reading} onClick={() => void owner.refresh()}><RefreshCw size={15} className={owner.reading ? "scm-spin" : undefined} aria-hidden /></button>
    </header>
    {api.transport !== "native" ? <p className="scm-empty" role="status">Source control requires the desktop app. Browser preview does not read or change Git repositories.</p>
      : !owner.available ? <p className="scm-empty" role="status">{sourceControlUnavailable}</p>
        : !projectId ? <p className="scm-empty">Choose a local Git project to see its branches and changes.</p> : <>
          {owner.error && <p className="scm-error" role="alert">{owner.error}</p>}
          {!status && !owner.error && <p className="scm-empty" role="status">{active ? "Reading the working copy…" : "Open source control to inspect the working copy."}</p>}
          {status && <>
            <div className="scm-selectors">
              <label>Working copy<select value={status.repositoryId} disabled={owner.reading} onChange={event => selectCopy(event.target.value)}>
                {status.workingCopies.map(copy => <option key={copy.id} value={copy.id}>{copy.name}{copy.kind === "agent" ? " · agent-owned" : copy.kind === "worktree" ? " · worktree" : ""}</option>)}
              </select></label>
              <div className="scm-branch-row"><GitBranch size={15} aria-hidden /><label className="scm-sr-only" htmlFor="scm-branch">Current branch</label>
                <select id="scm-branch" value={status.branch ?? ""} disabled={!canWrite} onChange={event => { if (event.target.value && event.target.value !== status.branch) void owner.run({ kind: "switchBranch", name: event.target.value }); }}>
                  {!status.branch && <option value="">Detached HEAD</option>}
                  {status.branch && !status.branches.some(branch => branch.name === status.branch) && <option value={status.branch}>{status.branch}</option>}
                  {status.branches.map(branch => <option key={branch.name} value={branch.name}>{branch.name}</option>)}
                </select>
                <button type="button" className="scm-icon-button" aria-label="Create branch" title="Create branch" disabled={!canWrite} aria-expanded={branchForm} onClick={() => setBranchForm(value => !value)}><Plus size={15} aria-hidden /></button>
              </div>
              {branchForm && <form className="scm-new-branch" onSubmit={event => { event.preventDefault(); if (canWrite && branchName.trim()) { void owner.run({ kind: "createBranch", name: branchName.trim() }); setBranchForm(false); } }}>
                <label className="scm-sr-only" htmlFor="scm-new-branch">New branch name</label><input id="scm-new-branch" value={branchName} maxLength={256} placeholder="feature/my-change" onChange={event => setBranchName(event.target.value)} />
                <button type="submit" className="scm-small-button" disabled={!canWrite || !branchName.trim()}>Create</button>
              </form>}
              <p className="scm-tracking">{status.upstream ? <>{status.upstream} · {status.ahead} ahead · {status.behind} behind</> : "No upstream branch"}</p>
            </div>
            {!status.writable && <p className="scm-readonly" role="status">{selectedCopy?.kind === "agent" ? "Agent-owned working copy · read only. " : "Read-only working copy. "}{status.writeBlockedReason ?? selectedCopy?.blockedReason ?? "Git changes must be made through the owning agent or an eligible working copy."}</p>}
            {owner.stale && <p className="scm-readonly" role="status">This status is stale. Refresh before making Git changes.</p>}
            <form className="scm-commit" onSubmit={event => { event.preventDefault(); if (canWrite && staged.length && !conflicts.length && owner.commitDraft.trim()) void owner.run({ kind: "commit", message: owner.commitDraft }); }}>
              <label className="scm-sr-only" htmlFor="scm-commit-message">Commit message</label>
              <textarea id="scm-commit-message" rows={3} maxLength={20000} value={owner.commitDraft} onChange={event => owner.setCommitDraft(event.target.value)} placeholder="Message for staged changes" />
              <button type="submit" className="scm-commit-button" disabled={!canWrite || !staged.length || !!conflicts.length || !owner.commitDraft.trim()}><Check size={14} aria-hidden />Commit staged changes</button>
              <span className="scm-commit-note">Commits include staged files only.</span>
            </form>
            <div className="scm-files">
              {!!entries.length && <div className="scm-file-filter"><label>Filter changed files<input type="search" value={fileFilter} onChange={event => setFileFilter(event.target.value)} placeholder="Path or previous name" /></label>
                {query && <p className="scm-note" role="status">{matchingCount} of {entries.length} files match.</p>}</div>}
              <FileGroup key={`conflicts:${pageKey}`} title="Conflicts" entries={conflicts.filter(matches)} layer="working" owner={owner} status={status} canWrite={canWrite} conflict />
              <FileGroup key={`staged:${pageKey}`} title="Staged changes" entries={staged.filter(matches)} layer="staged" owner={owner} status={status} canWrite={canWrite} />
              <FileGroup key={`changes:${pageKey}`} title="Changes" entries={changes.filter(matches)} layer="working" owner={owner} status={status} canWrite={canWrite} />
              {!!entries.length && !matchingCount && <p className="scm-empty">No changed files match this filter.</p>}
              {!entries.length && <p className="scm-empty"><Check size={17} aria-hidden />Working tree clean</p>}
            </div>
            {owner.diffReading && <p className="scm-note" role="status">Reading the selected diff…</p>}
            {owner.diffError && <p className="scm-error" role="alert">{owner.diffError}</p>}
            <div className="scm-remote">
              <label>Remote<select value={remote} disabled={owner.pending || !status.remotes.length} onChange={event => owner.setRemote(event.target.value)}>
                {!status.remotes.length && <option value="">No remotes configured</option>}
                {status.remotes.map(name => <option key={name} value={name}>{name}</option>)}
              </select></label>
              <div className="scm-remote-actions">
                <button type="button" className="scm-small-button" disabled={!canWrite || !remote} onClick={() => void owner.run({ kind: "fetch", remote })}><Download size={13} aria-hidden />Fetch</button>
                <button type="button" className="scm-small-button" disabled={!canWrite || !status.upstream || !status.branch || !!conflicts.length} title={status.upstream ? `Fast-forward only from ${status.upstream}` : "Set an upstream branch before pulling"} onClick={() => void owner.run({ kind: "pull" })}>Pull</button>
                <button type="button" className="scm-small-button" disabled={!canWrite || !remote || !status.branch || !!conflicts.length} title={setUpstream ? `Push ${status.branch} to ${remote} and set its upstream` : `Push to ${remote}`}
                  aria-label={setUpstream ? "Push and set upstream" : "Push"} onClick={() => { if (status.branch) void owner.run({ kind: "push", remote, branch: status.branch, setUpstream }); }}><Upload size={13} aria-hidden />{setUpstream ? "Publish" : "Push"}</button>
              </div>
              <p className="scm-note">Pull uses the current upstream and fast-forwards only.{setUpstream && status.branch && remote ? ` Publish sets ${remote}/${status.branch} as upstream.` : ""}</p>
            </div>
            <details className="scm-history-worktrees"><summary>History &amp; worktrees</summary><GitWorkspacePanel key={`${status.projectId}:${status.repositoryId}`} status={status} owner={owner} onSelectWorkingCopy={selectCopy} /></details>
          </>}
          {owner.operation && <OperationStatus owner={owner} />}
        </>}
  </section>;
}

const FILE_PAGE_SIZE = 100;
function FileGroup({ title, entries, layer, owner, status, canWrite, conflict = false }: {
  title: string; entries: ScmFileEntry[]; layer: "working" | "staged"; owner: SourceControlOwner; status: ScmStatus; canWrite: boolean; conflict?: boolean;
}) {
  const [page, setPage] = useState(0);
  const lastPage = Math.max(0, Math.ceil(entries.length / FILE_PAGE_SIZE) - 1);
  const currentPage = Math.min(page, lastPage), start = currentPage * FILE_PAGE_SIZE;
  if (!entries.length) return null;
  return <section className={`scm-file-group ${conflict ? "scm-conflicts" : ""}`} aria-label={title}>
    <h3>{title}<span>{entries.length}</span></h3>
    <ul>{entries.slice(start, start + FILE_PAGE_SIZE).map(entry => <li key={entry.path}>
      <button type="button" className="scm-file" aria-label={`View ${layer} diff for ${entry.path}`} title={entry.oldPath ? `${entry.oldPath} → ${entry.path}` : entry.path}
        disabled={owner.stale || owner.reading} aria-pressed={owner.diff?.path === entry.path && owner.diff.layer === layer} onClick={() => void owner.openDiff(entry.path, layer, status)}>
        <FileText size={14} aria-hidden /><span><strong>{fileName(entry.path)}</strong><small>{entry.path.includes("/") ? entry.path.slice(0, entry.path.lastIndexOf("/")) : entry.oldPath ? `from ${entry.oldPath}` : ""}</small></span>
        <em>{conflict ? "!" : layer === "staged" ? entry.indexStatus : entry.worktreeStatus === " " ? entry.indexStatus : entry.worktreeStatus}</em>
      </button>
      <button type="button" className="scm-icon-button" disabled={!canWrite} title={layer === "staged" ? "Unstage" : conflict ? "Stage resolution" : "Stage"}
        aria-label={`${layer === "staged" ? "Unstage" : conflict ? "Stage resolution for" : "Stage"} ${entry.path}`}
        onClick={() => void owner.run({ kind: layer === "staged" ? "unstage" : "stage", paths: [entry.path] }, status)}>
        {layer === "staged" ? <Minus size={14} aria-hidden /> : <Plus size={14} aria-hidden />}
      </button>
    </li>)}</ul>
    {entries.length > FILE_PAGE_SIZE && <nav className="scm-file-pages" aria-label={`${title} pages`}>
      <button type="button" className="scm-small-button" aria-label={`Previous ${title.toLowerCase()} page`} disabled={currentPage === 0} onClick={() => setPage(currentPage - 1)}>Previous</button>
      <span role="status">{start + 1}–{Math.min(start + FILE_PAGE_SIZE, entries.length)} of {entries.length}</span>
      <button type="button" className="scm-small-button" aria-label={`Next ${title.toLowerCase()} page`} disabled={currentPage === lastPage} onClick={() => setPage(currentPage + 1)}>Next</button>
    </nav>}
  </section>;
}

function OperationStatus({ owner }: { owner: SourceControlOwner }) {
  const record = owner.operation!;
  const phase = record.value?.phase;
  const finished = terminalOperation(record.value);
  return <section className="scm-operation" aria-label="Git operation">
    <div className="scm-operation-heading"><GitCommitHorizontal size={15} aria-hidden /><strong>{record.request.action.kind}</strong><span>{phase ?? (record.starting ? "Starting…" : "Outcome unknown")}</span></div>
    {record.value?.message && <p role="status">{record.value.message}</p>}
    {record.error && <p className="scm-error" role="alert">{record.error}</p>}
    {record.value?.reconciliation && <section aria-label="Git reconciliation findings">
      <p>Read-only findings · {record.value.reconciliation.observedAt}</p>
      <ul>{record.value.reconciliation.findings.map((item, index) => <li key={index}><strong>{item.result}</strong>: {item.summary}</li>)}</ul>
      <p>Outcome remains unknown. This working copy stays reserved.</p>
    </section>}
    {!finished && <button type="button" className="scm-small-button" disabled={record.checking} onClick={() => void owner.checkOperation()}>{record.checking ? "Checking operation…" : "Check operation status"}</button>}
    <details><summary>Operation details</summary><p>Request <code>{record.request.requestId}</code></p><p>Working copy <code>{record.request.repositoryId}</code></p>
      {record.value?.output && <pre>{record.value.output.slice(0, 65536)}</pre>}
      {record.value && record.value.output.length > 65536 && <p>Output display is truncated.</p>}
    </details>
  </section>;
}

type PatchLine = { text: string; kind: "addition" | "deletion" | "context" | "hunk" | "metadata"; before: number | null; after: number | null };
function patchLines(patch: string): { lines: PatchLine[]; clipped: boolean } {
  let before = 0, after = 0, inHunk = false;
  const all = patch.split("\n"); if (all.at(-1) === "") all.pop();
  const lines = all.slice(0, 4000).map(line => {
    const hunk = /^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) { before = Number(hunk[1]); after = Number(hunk[2]); inHunk = true; return { text: line, kind: "hunk" as const, before: null, after: null }; }
    if (!inHunk || line.startsWith("\\")) return { text: line, kind: "metadata" as const, before: null, after: null };
    if (line.startsWith("-")) return { text: line, kind: "deletion" as const, before: before++, after: null };
    if (line.startsWith("+")) return { text: line, kind: "addition" as const, before: null, after: after++ };
    return { text: line, kind: "context" as const, before: before++, after: after++ };
  });
  return { lines, clipped: all.length > 4000 };
}
function splitLines(lines: PatchLine[]) {
  const rows: { before: PatchLine | null; after: PatchLine | null; heading?: string }[] = [];
  let removed: PatchLine[] = [], added: PatchLine[] = [];
  const flush = () => { for (let index = 0; index < Math.max(removed.length, added.length); index++) rows.push({ before: removed[index] ?? null, after: added[index] ?? null }); removed = []; added = []; };
  for (const line of lines) {
    if (line.kind === "deletion") { if (added.length) flush(); removed.push(line); }
    else if (line.kind === "addition") added.push(line);
    else { flush(); rows.push(line.kind === "context" ? { before: line, after: line } : { before: null, after: null, heading: line.text }); }
  }
  flush(); return rows;
}

export function SourceControlDiff({ diff, onClose, comparison }: { diff: ScmDiff | null; onClose: () => void; comparison?: string }) {
  const [mode, setMode] = useState<"unified" | "split">(() => typeof window.matchMedia === "function" && window.matchMedia("(min-width: 1100px)").matches ? "split" : "unified");
  useEffect(() => {
    if (typeof window.matchMedia !== "function") return;
    const media = window.matchMedia("(min-width: 1100px)");
    const changed = () => { if (!media.matches) setMode("unified"); };
    media.addEventListener?.("change", changed); return () => media.removeEventListener?.("change", changed);
  }, []);
  const parsed = useMemo(() => patchLines(diff?.patch ?? ""), [diff]);
  const split = useMemo(() => splitLines(parsed.lines), [parsed]);
  return <section className="scm-diff" aria-label="Source control diff">
    <header className="scm-diff-heading"><div><h2>{diff ? fileName(diff.path) : "Changes"}</h2>{diff && <p title={diff.path}>{diff.path} · {comparison ?? (diff.layer === "staged" ? "Staged · HEAD → index" : "Working · index → working tree")}</p>}</div>
      <div className="scm-diff-actions"><div role="group" aria-label="Diff layout">
        <button type="button" className="scm-icon-button" aria-label="Unified diff" title="Unified diff" aria-pressed={mode === "unified"} onClick={() => setMode("unified")}><AlignJustify size={16} aria-hidden /></button>
        <button type="button" className="scm-icon-button" aria-label="Side-by-side diff" title="Side-by-side diff" aria-pressed={mode === "split"} onClick={() => setMode("split")}><Columns2 size={16} aria-hidden /></button>
      </div><button type="button" className="scm-icon-button" aria-label="Close diff" title="Close diff" onClick={onClose}><X size={17} aria-hidden /></button></div>
    </header>
    {!diff ? <p className="scm-diff-empty">Select a changed file to review its diff.</p> : <>
      {(diff.truncated || parsed.clipped) && <p className="scm-diff-notice" role="status">This preview is truncated. Review the complete change before relying on it.</p>}
      {diff.binary ? <p className="scm-diff-empty">Binary file · a text diff is unavailable.</p>
        : !diff.patch ? <p className="scm-diff-empty">{diff.before === null && diff.after === null ? "Text content is unavailable for this change." : "No text hunks. This may be a metadata-only change."}</p>
          : mode === "unified" ? <div className="scm-unified" tabIndex={0} aria-label={`Unified diff for ${diff.path}`}><pre>{parsed.lines.map((line, index) => <span className={`scm-diff-line ${line.kind}`} key={index}><span className="scm-line-number" aria-hidden>{line.before ?? ""}</span><span className="scm-line-number" aria-hidden>{line.after ?? ""}</span><code>{line.text || " "}</code>{"\n"}</span>)}</pre></div>
            : <div className="scm-split" tabIndex={0} aria-label={`Side-by-side diff for ${diff.path}`}><div className="scm-split-labels"><span>Before{diff.before === null ? " · unavailable or absent" : ""}</span><span>After{diff.after === null ? " · unavailable or absent" : ""}</span></div>
              {split.map((row, index) => row.heading !== undefined ? <div className="scm-split-heading" key={index}>{row.heading}</div> : <div className="scm-split-row" key={index}>
                {(["before", "after"] as const).map(side => <div key={side} className={`scm-split-cell ${row[side]?.kind ?? "empty"}`}><span className="scm-line-number" aria-hidden>{row[side]?.[side] ?? ""}</span><code>{row[side]?.text.slice(1) ?? " "}</code></div>)}
              </div>)}
            </div>}
    </>}
  </section>;
}
