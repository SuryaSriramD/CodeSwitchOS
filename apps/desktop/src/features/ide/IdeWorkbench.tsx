import { ProcessHistoryPanel } from "./ProcessHistoryPanel";
import { TerminalSessionDetails } from "./TerminalSessionDetails";
import { lazy, Suspense, useEffect, useState } from "react";
import { AlertCircle, Circle, FileCode2, GitBranch, Network, Play, RefreshCw, Save, Square, Terminal, X } from "lucide-react";
import type { EditorProblem } from "./MonacoEditor";
import type { IdeWorkspace } from "./workspace";
import { DevelopmentPanel } from "./DevelopmentPanel";
import { CommitGraph, CommitSummary } from "../git/CommitGraph";
import "./ide.css";

const MonacoEditor = lazy(() => import("./MonacoEditor"));
const TerminalPane = lazy(() => import("./TerminalPane"));
const basename = (path: string) => path.split("/").at(-1) ?? path;

export function IdeWorkbench({ workspace, visible = true }: { workspace: IdeWorkspace; visible?: boolean }) {
  const document = workspace.activeDocument;
  const [selectedCommitId, setSelectedCommitId] = useState<string | null>(null);
  const selectedCommit = workspace.history?.commits.find(commit => commit.id === selectedCommitId);
  useEffect(() => setSelectedCommitId(null), [workspace.scopeKey]);
  const [panel, setPanel] = useState<"editor" | "history" | "worktrees">("editor");
  const [problems, setProblems] = useState<EditorProblem[]>([]), [showProblems, setShowProblems] = useState(false);
  const [developmentVisible, setDevelopmentVisible] = useState(false);
  const repositoryLoading = panel === "history" ? workspace.historyLoading : workspace.workingCopiesLoading;
  const repositoryError = panel === "history" ? workspace.historyError : workspace.workingCopiesError;
  const refreshRepository = () => panel === "history" ? workspace.refreshHistory() : workspace.refreshWorkingCopies();
  useEffect(() => { setProblems([]); setPanel("editor"); }, [document?.path, workspace.scopeKey]);
  useEffect(() => {
    if (panel === "history" && visible) void workspace.refreshHistory();
    if (panel === "worktrees" && visible) void workspace.refreshWorkingCopies();
  }, [workspace, workspace.scopeKey, workspace.projectRevision, panel, visible]);
  useEffect(() => {
    if (!visible) return;
    const refresh = () => { void workspace.refreshActiveFile(); };
    window.addEventListener("focus", refresh);
    const timer = window.setInterval(() => { if (window.document.visibilityState !== "hidden") refresh(); }, 5000);
    return () => { window.removeEventListener("focus", refresh); window.clearInterval(timer); };
  }, [workspace, visible, workspace.projectId]);
  const save = () => { if (document) void workspace.saveFile(document.path); };

  return <section className="ide-workbench" aria-label="Code workspace">
    {workspace.recovery.error && <div className="ide-file-alert" role="alert"><span>{workspace.recovery.error}</span><button type="button" disabled={workspace.recovery.busy} onClick={() => void workspace.recovery.flush()}>Retry checkpoint</button></div>}
    {!!workspace.recoverableDrafts.length && <details className="ide-recovery-list"><summary>{workspace.recoverableDrafts.length} saved drafts from other working copies</summary>
      <p>Open their original working copy to restore these drafts. You can also view their text here.</p>
      {workspace.recoverableDrafts.map((draft, index) => <div key={index}><button type="button" onClick={() => workspace.showRecovery(draft)}>{draft.path}</button><button type="button" onClick={() => workspace.discardRecovery(draft)}>Discard saved draft</button></div>)}
    </details>}
    {workspace.recoveryPreview && <section className="ide-recovery-preview" aria-label="Recovered draft"><header><strong>{workspace.recoveryPreview.path}</strong><button type="button" onClick={() => workspace.showRecovery(null)}>Close preview</button></header><textarea readOnly aria-label="Recovered draft text" value={workspace.recoveryPreview.content} /><p>This preview does not write to your current project.</p></section>}
    <header className="ide-workbench-toolbar">
      <div className="ide-workbench-views" role="group" aria-label="Code tools">
        <button type="button" aria-pressed={panel === "editor"} onClick={() => setPanel("editor")}><FileCode2 size={14} />Editor</button>
        <button type="button" aria-pressed={panel === "history"} onClick={() => setPanel("history")}><GitBranch size={14} />Graph</button>
        <button type="button" aria-pressed={panel === "worktrees"} onClick={() => setPanel("worktrees")}><Network size={14} />Worktrees</button>
      </div>
      <button type="button" aria-pressed={developmentVisible} onClick={() => setDevelopmentVisible(value => !value)}>Problems · Tasks · Debug</button>
      <button type="button" className="ide-icon-button" aria-label={workspace.terminalVisible ? "Hide terminal" : "Show terminal"} title={workspace.terminalVisible ? "Hide terminal" : "Show terminal"} aria-pressed={workspace.terminalVisible} onClick={() => workspace.setTerminalVisible(!workspace.terminalVisible)}><Terminal size={16} /></button>
    </header>
    {workspace.workingCopy&&<div className="ide-file-breadcrumb"><span title={workspace.workingCopyRoot??workspace.workingCopy.workingCopyId}>{workspace.workingCopy.workingCopyId==="original"?"Original checkout":workspace.workingCopy.workingCopyId.startsWith("agent:")?"Independent agent copy":"Linked worktree"}</span><button type="button" className="ide-save-button" onClick={()=>setPanel("worktrees")}>Working copies</button></div>}
    <div className="ide-editing-area" hidden={panel !== "editor"}>
      {workspace.documents.length > 0 && <div className="ide-file-tabs" role="tablist" aria-label="Open files">{workspace.documents.map(file => <div key={file.path} className={`ide-file-tab${file.path === document?.path ? " is-active" : ""}`}>
        <button type="button" role="tab" aria-selected={file.path === document?.path} title={file.path} onClick={() => workspace.selectFile(file.path)}><FileCode2 size={13} /><span>{basename(file.path)}</span>{file.content !== file.savedContent && <Circle size={7} fill="currentColor" aria-label="Unsaved changes" />}</button>
        <button type="button" className="ide-tab-close" aria-label={`Close ${file.path}`} title={`Close ${basename(file.path)}`} disabled={file.saving} onClick={() => workspace.requestClose(file.path)}><X size={12} /></button>
      </div>)}</div>}
      {document ? <>
        <div className="ide-file-breadcrumb"><span title={document.path}>{document.path}</span><button type="button" className="ide-save-button" disabled={document.saving || document.content === document.savedContent} onClick={save} title="Save file (⌘S)"><Save size={13} />{document.saving ? "Saving…" : "Save"}</button></div>
        {(document.error || document.diskChanged) && <div className="ide-file-alert" role="alert"><AlertCircle size={15} /><span>{document.error ?? "This file changed on disk. Your edits are kept. Reload to use the disk version."}</span><button type="button" disabled={document.saving} onClick={() => workspace.requestReload(document.path)}>Reload from disk</button></div>}
        {workspace.closePending && <div className="ide-file-prompt" role="alert"><span>Save changes to {basename(workspace.closePending)}?</span><button type="button" disabled={document.saving} onClick={() => void workspace.saveAndClose(workspace.closePending!)}>Save and close</button><button type="button" onClick={() => workspace.closeFile(workspace.closePending!)}>Discard changes</button><button type="button" onClick={() => workspace.cancelClose()}>Cancel</button></div>}
        {workspace.reloadPending && <div className="ide-file-prompt" role="alert"><span>Replace your unsaved edits with the disk version?</span><button type="button" onClick={() => void workspace.reloadFile(workspace.reloadPending!)}>Discard and reload</button><button type="button" onClick={() => workspace.cancelReload()}>Keep editing</button></div>}
        <div className="ide-editor-canvas"><Suspense fallback={<p className="ide-empty">Loading editor…</p>}><MonacoEditor workspace={workspace} projectId={document.projectId} path={document.path} content={document.content} line={document.selectionLine} visible={visible && panel === "editor"} readOnly={false} onChange={content => workspace.editFile(document.path, content)} onSave={save} onProblems={setProblems} onSelectionLine={line => { document.selectionLine = line; }} /></Suspense></div>
        <div className="ide-editor-status"><button type="button" aria-expanded={showProblems} onClick={() => setShowProblems(value => !value)}><AlertCircle size={12} />{problems.length} problems</button><span>{document.recovered ? "Recovered draft · " : ""}{document.content !== document.savedContent ? "Unsaved" : "Saved"} · UTF-8{document.content !== document.savedContent && workspace.recovery.available ? workspace.recovery.error ? " · Recovery unavailable" : !workspace.recoveryReady ? " · Preparing recovery…" : workspace.recovery.busy || workspace.recovery.unsaved ? " · Saving recovery copy…" : " · Recovery copy saved" : ""}</span></div>
        {showProblems && <section className="ide-problems" aria-label="Editor problems">{problems.length ? problems.map((problem, index) => <button type="button" key={`${problem.line}:${problem.column}:${index}`} onClick={() => void workspace.openFile(document.path, problem.line)}><span className={`ide-problem-${problem.severity}`}>{problem.severity}</span><span>{problem.message}</span><code>{problem.line}:{problem.column}</code></button>) : <p className="ide-note">No diagnostics in this file. Full project builds and tests run in the terminal.</p>}</section>}
      </> : <div className="ide-editor-welcome"><FileCode2 size={28} /><h2>Your code, alongside your agents</h2><p>{!workspace.api.available ? "Open the desktop app to edit local files." : !workspace.projectId ? "Choose a local project to start." : "Open a file from Explorer or Search to start editing."}</p><span>⌘S to save · Changes stay in your project folder</span></div>}
    </div>
    {panel !== "editor" && <section className={`ide-repository-panel${panel === "history" ? " ide-repository-history" : ""}`} aria-label={panel === "history" ? "Commit graph" : "Git worktrees"}>
      <header><div className="ide-repository-heading"><GitBranch size={16} /><h3>{panel === "history" ? "Commit graph" : "Working copies"}</h3>{panel === "history" && workspace.history && <span>{workspace.history.commits.length}{workspace.history.nextCursor ? "+" : ""} commits</span>}</div><button type="button" className="ide-icon-button" aria-label={panel === "history" ? "Refresh repository history" : "Refresh working copies"} title={panel === "history" ? "Refresh repository history" : "Refresh working copies"} disabled={repositoryLoading || !workspace.api.available || !workspace.projectId} onClick={() => void refreshRepository()}><RefreshCw size={15} /></button></header>
      {!workspace.api.available ? <p className="ide-empty">Open the desktop app to inspect Git history and worktrees.</p> : !workspace.projectId ? <p className="ide-empty">Choose a local Git project.</p> : <>
        {repositoryError && <p className="ide-error" role="alert">{repositoryError}</p>}
        {repositoryLoading && <p role="status" className="ide-note">{panel === "history" ? "Reading commit history…" : "Reading working copies…"}</p>}
        {panel === "history" ? workspace.history?.commits.length ? <div className="ide-history-view"><div className="ide-history-scroll">
          <CommitGraph commits={workspace.history.commits} selectedId={selectedCommitId} onSelect={commit => setSelectedCommitId(commit.id)} />
          {workspace.history.nextCursor && <div className="ide-history-pagination"><button type="button" className="ide-history-more" disabled={workspace.historyLoadingMore || workspace.historyLoading} onClick={() => void workspace.loadOlderHistory()}>{workspace.historyLoadingMore ? "Loading older commits…" : "Load older commits"}</button></div>}
          </div>{selectedCommit && <CommitSummary commit={selectedCommit} onClose={() => setSelectedCommitId(null)} />}
        </div> : !workspace.historyLoading && !workspace.historyError && <p className="ide-empty">No commits to display.</p>
          : <div className="ide-working-copies">{workspace.workingCopies.map(copy => <article key={copy.id}><div><Network size={16} /><h4>{copy.name}</h4><span>{copy.kind === "agent" ? "Agent" : copy.kind === "original" ? "Project" : "Worktree"}</span></div><code>{copy.path}</code>{copy.blockedReason && <p>{copy.blockedReason}</p>}<button type="button" disabled={!workspace.api.resolveWorkingCopy||(workspace.workingCopy?.workingCopyId??"original")===(copy.workingCopyId??(copy.kind==="original"?"original":copy.id))} onClick={()=>void workspace.selectWorkingCopy(copy.workingCopyId??(copy.kind==="original"?"original":copy.id))}>{(workspace.workingCopy?.workingCopyId??"original")===(copy.workingCopyId??(copy.kind==="original"?"original":copy.id))?"Selected":"Open working copy"}</button></article>)}<p className="ide-note">Choose a working copy to edit its files and use its terminal. Agent work stays attached to its assigned folder.</p></div>}
      </>}
    </section>}
    {developmentVisible && <DevelopmentPanel workspace={workspace} onClose={() => setDevelopmentVisible(false)} />}
    <section className="ide-terminal-panel" aria-label="Project terminal" hidden={!workspace.terminalVisible}>
      <header><span><Terminal size={14} />Terminal {workspace.terminal && <small>{workspace.terminal.phase}</small>}</span><div>
        {workspace.terminalOwnsProject ? <button type="button" onClick={() => void workspace.stopTerminal()}><Square size={12} />Stop terminal</button> : <button type="button" disabled={!workspace.api.available || !workspace.projectId || workspace.terminalStarting || workspace.terminalRecoveryRequired} onClick={() => void workspace.startTerminal()}><Play size={13} />{workspace.terminalStarting ? "Starting…" : "Start terminal"}</button>}
        <button type="button" className="ide-icon-button" aria-label="Close terminal panel" title="Close terminal panel" onClick={() => workspace.setTerminalVisible(false)}><X size={14} /></button>
      </div></header>
      <div className="ide-terminal-view">
        {workspace.terminal ? <Suspense fallback={<p className="ide-note">Opening terminal…</p>}><TerminalPane workspace={workspace} session={workspace.terminal} visible={visible && workspace.terminalVisible} /></Suspense>
          : <div className="ide-terminal-welcome"><p>A local shell in your project folder.</p><span>Commands run with your account’s permissions.</span></div>}
      </div>
      <div className="ide-terminal-context" role="region" aria-label="Terminal status and history" tabIndex={0}>
      {workspace.terminalOwnsProject && <p className="ide-terminal-note">You can edit and save while this shell is open. Stop it before starting agent or Git writes.</p>}
      {workspace.terminalError && <p className="ide-error" role="alert">{workspace.terminalError}</p>}
      {workspace.terminalRecoveryRequired && <div className="ide-terminal-note"><p>The original terminal request is unresolved. Recovery keeps its original request ID and settings.</p>
        {workspace.api.inspectTerminalRequest && <button type="button" onClick={() => void workspace.inspectTerminalRequest()}>Inspect original terminal request</button>}
        {workspace.api.stopTerminalRequest && <button type="button" onClick={() => void workspace.stopOriginalTerminalRequest()}>Stop original terminal request</button>}
        {workspace.terminalRequest?.inspecting && <p role="status">{workspace.terminalRequest.recovering ? "Recovering original request…" : "Inspecting original request…"}</p>}
        {workspace.terminalRequest?.inspectionStatus && <p role="status">{workspace.terminalRequest.inspectionStatus}</p>}
        {workspace.terminalRequest?.stopStatus && <p role="status">{workspace.terminalRequest.stopStatus}</p>}
        {workspace.terminalRequest?.failedStart && <button type="button" onClick={() => workspace.acknowledgeTerminalStartFailure()}>Acknowledge failed terminal start</button>}
        {workspace.api.recoverTerminalRequest && <button type="button" onClick={() => void workspace.recoverTerminalStart()}>Recover original terminal request</button>}<small>Request {workspace.terminalRequest?.input.requestId}</small></div>}
      <ProcessHistoryPanel history={workspace.processHistory} />
      {workspace.terminal && <TerminalSessionDetails session={workspace.terminal} />}
      {workspace.terminal?.message && <p className="ide-terminal-note" role="status">{workspace.terminal.message}</p>}
      </div>
    </section>
  </section>;
}
