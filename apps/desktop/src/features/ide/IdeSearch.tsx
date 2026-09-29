import { useState } from "react";
import { Search } from "lucide-react";
import type { IdeWorkspace } from "./workspace";
import "./ide.css";

export function IdeSearch({ workspace }: { workspace: IdeWorkspace }) {
  const [caseSensitive, setCaseSensitive] = useState(false);
  return <section className="ide-sidebar" aria-label="Repository search">
    <form className="ide-search-form" onSubmit={event => { event.preventDefault(); void workspace.search(caseSensitive); }}>
      <label htmlFor="ide-search-query">Find in project</label>
      <div className="ide-search-input"><input id="ide-search-query" value={workspace.searchQuery} onChange={event => workspace.setSearchQuery(event.target.value)} placeholder="Search text…" disabled={!workspace.api.available || !workspace.projectId} /><button className="ide-icon-button" type="submit" aria-label="Search project" title="Search project" disabled={!workspace.searchQuery.trim() || workspace.searchLoading || !workspace.api.available || !workspace.projectId}><Search size={16} /></button></div>
      <label className="ide-checkbox"><input type="checkbox" checked={caseSensitive} onChange={event => setCaseSensitive(event.target.checked)} />Match case</label>
    </form>
    {!workspace.api.available ? <p className="ide-empty">Open the desktop app to search local files.</p> : !workspace.projectId ? <p className="ide-empty">Open a local project to search its files.</p> : null}
    {workspace.searchError && <p role="alert" className="ide-error">{workspace.searchError}</p>}
    {workspace.searchLoading && <p role="status" className="ide-empty">Searching…</p>}
    {workspace.searchResult && <>
      <p className="ide-note" role="status">{workspace.searchResult.matches.length} matches{workspace.searchResult.truncated ? " · more results omitted" : ""}</p>
      <div className="ide-search-results">{workspace.searchResult.matches.map((match, index) => <button key={`${match.path}:${match.line}:${index}`} type="button" onClick={() => void workspace.openFile(match.path, match.line)} title={`${match.path}:${match.line}`}>
        <span className="ide-search-location">{match.path}<b>{match.line}</b></span><code>{match.text}</code>
      </button>)}</div>
    </>}
    {workspace.error && <p role="alert" className="ide-error">{workspace.error}</p>}
  </section>;
}
