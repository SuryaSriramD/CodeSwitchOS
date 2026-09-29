import { useEffect, useMemo, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { FolderGit2, GitCommitHorizontal, RefreshCw } from "lucide-react";
import type { ScmStatus } from "@codeswitchos/shared";
import type { SourceControlOwner } from "./source-control-owner";
import { SourceControlDiff } from "./SourceControl";
import { CommitGraph } from "./features/git/CommitGraph";
import type { GitHistoryPage as Page } from "./features/git/types";
import "./GitWorkspacePanel.css";

type Files = { commit: string; parent: string | null; parents: string[]; files: { path: string; oldPath: string | null; status: string }[] };
type Diff = { commit: string; parent: string | null; path: string; patch: string; before: string | null; after: string | null; binary: boolean; truncated: boolean };
type Managed = { path: string; branch: string; base: string; phase: string };
export type GitRead = <T>(command: string, args: Record<string, unknown>) => Promise<T>;
const describe = (error: unknown) => error instanceof Error ? error.message : String(error);
const oid = (value: unknown): value is string => typeof value === "string" && /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/i.test(value);

export function GitWorkspacePanel({ status, owner, call = invoke, onSelectWorkingCopy }: { status: ScmStatus; owner: SourceControlOwner; call?: GitRead; onSelectWorkingCopy?:(repositoryId:string)=>void }) {
  const scope = useMemo(() => ({ expectedProjectId: status.projectId, expectedProjectRevision: status.projectRevision, repositoryId: status.repositoryId }), [status.projectId, status.projectRevision, status.repositoryId]);
  const epoch = useRef(0);
  const [tab, setTab] = useState<"history" | "worktrees">("history");
  const [page, setPage] = useState<Page | null>(null);
  const [files, setFiles] = useState<Files | null>(null);
  const [diff, setDiff] = useState<Diff | null>(null);
  const [records, setRecords] = useState<Managed[]>([]);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [branch, setBranch] = useState("");
  const [parentFolder, setParentFolder] = useState("");
  const [remove, setRemove] = useState<Managed | null>(null);
  const destination = `${parentFolder || status.rootPath.slice(0, status.rootPath.lastIndexOf("/"))}/${branch.replaceAll("/", "-")}`;
  async function read<T>(command: string, request: object): Promise<T> {
    const value = await call<T & { projectId: string; repositoryId: string }>(command, { request: { ...scope, ...request } });
    if (value.projectId !== scope.expectedProjectId || value.repositoryId !== scope.repositoryId) throw new Error("History belongs to a different working copy. Refresh to continue.");
    return value;
  }
  async function refresh(more = false) {
    const ticket = ++epoch.current; setBusy(true); setError("");
    try {
      if (tab === "history") {
        const next = await read<Page>("get_git_history", { cursor: more ? page?.nextCursor : null, limit: 50 });
        if (!Array.isArray(next.commits) || next.commits.length > 100 || next.commits.some(c => !oid(c.id) || !Array.isArray(c.parents) || c.parents.some(p => !oid(p)))) throw new Error("Git returned an invalid history page.");
        if (ticket !== epoch.current) return;
        setPage(more && page ? { ...next, commits: [...page.commits, ...next.commits] } : next);
      } else {
        const next = await read<{ records: Managed[] }>("get_git_worktree_records", {});
        if (!Array.isArray(next.records) || next.records.length > 128) throw new Error("Git returned invalid worktree records.");
        if (ticket === epoch.current) setRecords(next.records);
      }
    } catch (failure) { if (ticket === epoch.current) setError(describe(failure)); }
    finally { if (ticket === epoch.current) setBusy(false); }
  }
  useEffect(() => {
    setPage(null); setFiles(null); setDiff(null); setRecords([]); setRemove(null); setBranch(""); setParentFolder("");
    void refresh();
    return () => { epoch.current++; };
  }, [scope, tab]);
  async function inspect(commit: string, parent: string | null = null) {
    const ticket = ++epoch.current; setBusy(true); setError(""); setDiff(null);
    try {
      const next = await read<Files>("get_git_commit_files", { commit, parent });
      if (next.commit !== commit || (parent && next.parent !== parent) || !Array.isArray(next.files) || next.files.length > 20000) throw new Error("Commit details changed while loading.");
      if (ticket === epoch.current) setFiles(next);
    } catch (failure) { if (ticket === epoch.current) setError(describe(failure)); }
    finally { if (ticket === epoch.current) setBusy(false); }
  }
  async function openDiff(path: string) {
    if (!files) return;
    const selected = files, ticket = ++epoch.current; setBusy(true); setError("");
    try {
      const next = await read<Diff>("get_git_commit_diff", { commit: selected.commit, parent: selected.parent, path });
      if (next.commit !== selected.commit || next.parent !== selected.parent || next.path !== path) throw new Error("Historical diff does not match this selection.");
      if (ticket === epoch.current) setDiff(next);
    } catch (failure) { if (ticket === epoch.current) setError(describe(failure)); }
    finally { if (ticket === epoch.current) setBusy(false); }
  }
  return <section className="git-workspaces" aria-label="Git history and worktrees">
    <header><div role="tablist" aria-label="Git views"><button role="tab" aria-selected={tab === "history"} onClick={() => setTab("history")}>History</button><button role="tab" aria-selected={tab === "worktrees"} onClick={() => setTab("worktrees")}>Worktrees</button></div>
      <button type="button" aria-label="Refresh Git history and worktrees" disabled={busy} onClick={() => void refresh()}><RefreshCw size={14} /></button></header>
    {error && <p role="alert" className="scm-error">{error}</p>}
    {busy && <p role="status" className="scm-note">Reading Git…</p>}
    {tab === "history" ? <>
      {page && !page.commits.length && <p className="scm-empty">No commits yet.</p>}
      <div className="git-commits"><CommitGraph commits={page?.commits ?? []} selectedId={files?.commit} disabled={busy} compact onSelect={commit => void inspect(commit.id)} /></div>
      {page?.nextCursor && <button type="button" className="scm-small-button" disabled={busy} onClick={() => void refresh(true)}>Load older commits</button>}
      {files && <section className="git-commit-detail" aria-label="Commit details"><h3><GitCommitHorizontal size={15} />{files.commit.slice(0, 8)}</h3>
        {files.parents.length > 1 && <label>Compare with parent<select value={files.parent ?? ""} disabled={busy} onChange={event => void inspect(files.commit, event.target.value)}>{files.parents.map(parent => <option key={parent} value={parent}>{parent.slice(0, 8)}</option>)}</select></label>}
        <ul>{files.files.map(file => <li key={file.path}><button type="button" disabled={busy} onClick={() => void openDiff(file.path)} title={file.oldPath ? `${file.oldPath} → ${file.path}` : file.path}><span>{file.status}</span>{file.path}</button></li>)}</ul>
      </section>}
      {diff && <SourceControlDiff comparison={`${diff.parent?.slice(0, 8) ?? "Empty tree"} → ${diff.commit.slice(0, 8)}`} diff={{ ...diff, projectId: status.projectId, projectRevision: status.projectRevision, repositoryId: status.repositoryId, stateToken: page?.refsToken ?? "", layer: "working" }} onClose={() => setDiff(null)} />}
    </> : <>
      <ul className="git-worktree-list">{status.workingCopies.map(copy => <li key={copy.id}><FolderGit2 size={17} /><div><strong>{copy.name}</strong><small title={copy.path}>{copy.path}</small><span>{copy.id === status.repositoryId ? "Current working copy" : copy.kind}</span>
        {copy.id !== status.repositoryId && <button type="button" className="scm-small-button" onClick={() => onSelectWorkingCopy ? onSelectWorkingCopy(copy.id) : owner.selectRepository(copy.id)}>Inspect changes</button>}
        {records.find(record => record.path === copy.path && record.phase === "ready") && copy.id !== status.repositoryId && <button type="button" className="scm-small-button" disabled={!owner.canWrite} onClick={() => setRemove(records.find(record => record.path === copy.path)!)}>Remove worktree…</button>}
      </div></li>)}</ul>
      {records.filter(record => record.phase !== "ready").map(record => <p className="scm-readonly" key={record.path}>Worktree {record.path}: {record.phase}. A previous operation needs inspection. No command will be repeated automatically.</p>)}
      {remove && <div className="git-remove-confirm" role="group" aria-label="Remove worktree confirmation"><p>Remove the clean folder <strong>{remove.path}</strong>? Its branch will be kept.</p><button type="button" onClick={() => setRemove(null)}>Cancel</button><button type="button" disabled={!owner.canWrite} onClick={() => { void owner.run({ kind: "removeWorktree", path: remove.path }); setRemove(null); }}>Remove clean worktree</button></div>}
      <form className="git-create-worktree" onSubmit={event => { event.preventDefault(); if (status.head && branch.trim() && owner.canWrite) { void owner.run({ kind: "createWorktree", name: branch.trim(), base: status.head, path: destination }); setBranch(""); } }}>
        <h3>Create worktree</h3><label>New branch<input value={branch} maxLength={256} placeholder="feature/my-change" onChange={event => setBranch(event.target.value)} /></label>
        <p className="scm-note">{branch ? destination : "Choose a branch name for the new working copy."}</p>
        <button type="button" className="scm-small-button" disabled={busy} onClick={async () => { try { const folder = await call<{rootPath:string}|null>("choose_local_project_folder", { request: { expectedProjectId: scope.expectedProjectId, expectedProjectRevision: scope.expectedProjectRevision } }); if (folder) setParentFolder(folder.rootPath); } catch (failure) { setError(describe(failure)); } }}>Choose parent folder…</button>
        <button type="submit" className="scm-small-button" disabled={!owner.canWrite || !status.head || !branch.trim()}>Create from current commit</button>
      </form>
    </>}
  </section>;
}
