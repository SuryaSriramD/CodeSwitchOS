import { useEffect, useState } from "react";
import { ChevronDown, ChevronRight, FileCode2, FilePlus2, Folder, FolderOpen, FolderPlus, Pencil, RefreshCw, Trash2 } from "lucide-react";
import type { IdeEntry } from "./api";
import type { IdeWorkspace } from "./workspace";
import "./ide.css";

export function IdeExplorer({ workspace, active = true }: { workspace: IdeWorkspace; active?: boolean }) {
  const [action, setAction] = useState<{ kind: "createFile" | "createDirectory" | "rename" | "trash"; entry?: IdeEntry } | null>(null);
  const [path, setPath] = useState("");
  useEffect(() => { setAction(null); setPath(""); }, [workspace.scopeKey]);
  const begin = (kind: NonNullable<typeof action>["kind"], entry?: IdeEntry) => { setAction({ kind, entry }); setPath(entry?.path ?? ""); };
  const submit = async () => {
    if (!action) return;
    const operation = action.kind === "rename" && action.entry?.version ? { kind: "rename" as const, path: action.entry.path, destination: path.trim(), expectedVersion: action.entry.version }
      : action.kind === "trash" && action.entry?.version ? { kind: "trash" as const, path: action.entry.path, expectedVersion: action.entry.version }
        : action.kind === "createFile" || action.kind === "createDirectory" ? { kind: action.kind, path: path.trim() } : null;
    if (operation && await workspace.changeEntry(operation)) { setAction(null); setPath(""); }
  };
  useEffect(() => {
    if (!active || !workspace.projectId || !workspace.api.available) return;
    if (!workspace.directory) void workspace.loadDirectory();
    void workspace.discoverFileOperation();
    const refresh = () => { void workspace.refreshFiles(); };
    const timer = window.setInterval(() => { if (document.visibilityState !== "hidden") refresh(); }, 5000);
    window.addEventListener("focus", refresh);
    return () => { window.clearInterval(timer); window.removeEventListener("focus", refresh); };
  }, [workspace, workspace.scopeKey, workspace.projectRevision, active]);

  return <section className="ide-sidebar" aria-label="File explorer">
    <header className="ide-panel-heading"><span>Project files</span><div className="ide-explorer-actions">
      <button type="button" className="ide-icon-button" aria-label="New file" title="New file" disabled={!workspace.projectId || !workspace.api.changeEntry || workspace.fileOperationBusy} onClick={() => begin("createFile")}><FilePlus2 size={15} /></button>
      <button type="button" className="ide-icon-button" aria-label="New folder" title="New folder" disabled={!workspace.projectId || !workspace.api.changeEntry || workspace.fileOperationBusy} onClick={() => begin("createDirectory")}><FolderPlus size={15} /></button>
      <button type="button" className="ide-icon-button" aria-label="Refresh files" title="Refresh files" disabled={!workspace.projectId || !workspace.api.available || workspace.directoryLoading} onClick={() => void workspace.refreshFiles()}><RefreshCw size={15} /></button></div></header>
    {!workspace.api.available ? <p className="ide-empty">Open the desktop app to browse local files.</p>
      : !workspace.projectId ? <p className="ide-empty">Open a local project to browse its files.</p>
        : <>
          {workspace.error && <p className="ide-error" role="alert">{workspace.error}</p>}
          {workspace.fileRequest && (workspace.fileRequest.unconfirmed || workspace.fileRequest.view) && <div className="ide-note" role="status" aria-label="Original file request">
            <strong>{workspace.fileRequest.view?.phase === "completed" ? "Saved file result" : "File request recovery"}</strong>
            <p>{workspace.fileRequest.input.operation.path} · {workspace.fileRequest.view?.phase ?? "Awaiting acknowledgment"}</p>
            <p>{workspace.fileRequest.unconfirmed ? "The original request is retained. Inspection does not repeat the file change." : "The original result is retained across app restarts."}</p>
            {workspace.fileRequest.view?.writeFenceRetained && <p>Further writes are paused until recovery can confirm what happened.</p>}
            {workspace.api.inspectEntryChange && <button type="button" disabled={workspace.fileRequest.inspecting} onClick={() => void workspace.inspectFileOperation()}>{workspace.fileRequest.inspecting ? "Inspecting…" : "Inspect original request"}</button>}
            {!workspace.fileRequest.pending && !workspace.fileRequest.unconfirmed && <button type="button" onClick={() => workspace.dismissFileOperation()}>Dismiss result</button>}
          </div>}
          {workspace.watchError && <p className="ide-note" role="status">Live refresh is unavailable. Files still refresh on focus. {workspace.watchError}</p>}
          {action && <form className="ide-entry-form" onSubmit={event => { event.preventDefault(); void submit(); }}>
            <strong>{action.kind === "trash" ? "Move to Trash" : action.kind === "rename" ? "Rename or move" : action.kind === "createDirectory" ? "New folder" : "New file"}</strong>
            {action.kind === "trash" ? <p>{action.entry?.path} will be moved to the system Trash.</p> : <label>Project-relative path<input autoFocus aria-label="File operation path" value={path} onChange={event => setPath(event.target.value)} placeholder="src/example.ts" /></label>}
            <div><button type="submit" disabled={workspace.fileOperationBusy || !path.trim()}>{workspace.fileOperationBusy ? "Working…" : action.kind === "trash" ? "Move to Trash" : "Apply"}</button><button type="button" disabled={workspace.fileOperationBusy} onClick={() => setAction(null)}>Cancel</button></div>
          </form>}
          {!workspace.directory && workspace.directoryLoading && <p className="ide-empty" role="status">Reading files…</p>}
          <div role="tree" aria-label="Project files"><Directory workspace={workspace} path="" depth={0} onAction={begin} /></div>
          {workspace.directory && !workspace.directory.entries.length && <p className="ide-empty">This folder is empty.</p>}
        </>}
  </section>;
}

function Directory({ workspace, path, depth, onAction }: { workspace: IdeWorkspace; path: string; depth: number; onAction: (kind: "rename" | "trash", entry: IdeEntry) => void }) {
  const directory = workspace.directories.get(path);
  if (!directory) return <p className="ide-tree-loading" style={{ paddingLeft: 16 + depth * 14 }}>Loading…</p>;
  return <>{directory.entries.map(entry => {
    const folder = entry.kind === "directory", expanded = workspace.expandedDirectories.has(entry.path);
    const selected = workspace.activeDocument?.path === entry.path;
    const disabled = entry.kind !== "file" && !folder;
    return <div key={entry.path} role="none"><div className="ide-entry-row">
      <button type="button" role="treeitem" aria-level={depth + 1} aria-expanded={folder ? expanded : undefined} aria-selected={selected}
        className={`ide-tree-row${selected ? " is-selected" : ""}`} style={{ paddingLeft: 10 + depth * 14 }}
        title={disabled ? `${entry.path} · ${entry.kind} entries cannot be opened` : entry.path} disabled={disabled}
        onClick={() => folder ? void workspace.toggleDirectory(entry.path) : void workspace.openFile(entry.path)}
        onKeyDown={event => {
          if (folder && ((event.key === "ArrowRight" && !expanded) || (event.key === "ArrowLeft" && expanded))) { event.preventDefault(); void workspace.toggleDirectory(entry.path); }
          if (event.key === "ArrowDown" || event.key === "ArrowUp") {
            event.preventDefault(); const rows = [...event.currentTarget.closest('[role="tree"]')!.querySelectorAll<HTMLButtonElement>('[role="treeitem"]:not(:disabled)')];
            rows[rows.indexOf(event.currentTarget) + (event.key === "ArrowDown" ? 1 : -1)]?.focus();
          }
        }}>
        {folder ? expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} /> : <span className="ide-tree-spacer" />}
        {folder ? expanded ? <FolderOpen size={15} /> : <Folder size={15} /> : <FileCode2 size={15} />}
        <span>{entry.name}</span>
        {workspace.documents.some(file => file.path === entry.path && file.content !== file.savedContent) && <span className="ide-dirty-dot" aria-label="Unsaved changes">●</span>}
      </button>
      {!disabled && entry.version && workspace.api.changeEntry && <div className="ide-entry-actions">
        <button type="button" className="ide-icon-button" title="Rename or move" aria-label={`Rename ${entry.path}`} disabled={workspace.fileOperationBusy} onClick={() => onAction("rename", entry)}><Pencil size={12} /></button>
        <button type="button" className="ide-icon-button" title="Move to Trash" aria-label={`Trash ${entry.path}`} disabled={workspace.fileOperationBusy} onClick={() => onAction("trash", entry)}><Trash2 size={12} /></button>
      </div>}</div>
      {folder && expanded && <div role="group"><Directory workspace={workspace} path={entry.path} depth={depth + 1} onAction={onAction} /></div>}
    </div>;
  })}{directory.truncated && <p className="ide-note">Only the first entries are shown. Use repository search to find files.</p>}</>;
}
