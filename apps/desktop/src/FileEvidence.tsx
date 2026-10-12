import { validEvidenceDates } from "./evidence-search-dates";
import { useEffect, useRef, useState } from "react";
import type { FileEvidenceApi, FileEvidenceObservation, FileEvidencePhase, FileEvidenceReadResult, FileEvidenceSearchResult } from "@codeswitchos/shared";
import { historyOwner } from "./project-history-owner";
import { fileEvidenceKey, validFileEvidenceQuery, validateFileEvidenceRead, validateFileEvidenceSearch } from "./file-evidence-validation";
type Api = Partial<FileEvidenceApi> & { transport: string };
const labels = { prepared: "Intent recorded", running: "Operation started", completed: "Completion recorded", rejected: "Rejected", unknown: "Outcome unknown" };
const actions = { createFile: "Create file", createDirectory: "Create folder", rename: "Rename", trash: "Move to Trash" };
export function FileEvidence({ api, snapshot, onSelect }: { api: Api; snapshot: { revision: number; project: { id: string } | null }; onSelect?: (value: FileEvidenceReadResult) => void }) {
  const projectId = snapshot.project?.id;
  if (!projectId || !api.searchFileEvidence || !api.readFileEvidence) return null;
  return <Content key={`${historyOwner(api).id}:${api.transport}:${projectId}:${snapshot.revision}`} api={api} projectId={projectId} onSelect={onSelect} />;
}
function Content({ api, projectId, onSelect }: { api: Api; projectId: string; onSelect?: (value: FileEvidenceReadResult) => void }) {
  const [query, setQuery] = useState(""), [phase, setPhase] = useState<FileEvidencePhase | "">("");
  const [fromDate, setFromDate] = useState(""), [throughDate, setThroughDate] = useState("");
  const recordedDates = fromDate || throughDate ? { from: fromDate || null, through: throughDate || null } : undefined;
  const datesValid = validEvidenceDates(recordedDates);
  const [search, setSearch] = useState<FileEvidenceSearchResult | null>(null), [exact, setExact] = useState<FileEvidenceReadResult | null>(null);
  const [busy, setBusy] = useState(false), [error, setError] = useState(false);
  const epoch = useRef(0), active = useRef(true), pending = useRef(false), native = api.transport === "native";
  useEffect(() => { active.current = true; return () => { active.current = false; epoch.current++; }; }, []);
  const current = (ticket: number) => active.current && epoch.current === ticket;
  function changed() { epoch.current++; pending.current = false; setBusy(false); setSearch(null); setExact(null); setError(false); }
  async function run(action: (ticket: number) => Promise<void>) {
    if (!native || !active.current || pending.current) return;
    const ticket = ++epoch.current; pending.current = true; setBusy(true); setError(false); setExact(null);
    try { await action(ticket); }
    catch { if (current(ticket)) { setSearch(null); setExact(null); setError(true); } }
    finally { if (current(ticket)) { pending.current = false; setBusy(false); } }
  }
  async function find() {
    if (!datesValid || !validFileEvidenceQuery(query) || !api.searchFileEvidence) return;
    const request = { projectId, query, requestId: null, phase: phase || null, limit: 20, ...(recordedDates ? { recordedDates } : {}) };
    await run(async ticket => {
      setSearch(null); const raw = await api.searchFileEvidence!(request);
      if (current(ticket)) setSearch(validateFileEvidenceSearch(raw, request));
    });
  }
  async function read(hit: FileEvidenceObservation) {
    if (!search || !api.readFileEvidence || !search.matches.includes(hit)) return;
    const lifecycle = search.lifecycleGeneration;
    await run(async ticket => {
      const raw = await api.readFileEvidence!({ reference: { ...hit.reference } });
      if (current(ticket)) setExact(validateFileEvidenceRead(raw, hit, lifecycle));
    });
  }
  return <section className="panel history-context" aria-label="Saved file evidence">
    <header className="panel-heading"><div><span className="mini-label">SAVED FILE OPERATIONS</span><h2>Find file operation evidence</h2></div></header>
    <p>Search recorded Explorer paths, actions and details. Provider-reported edits and editor saves are not included here.</p>
    {!native && <p>Saved file evidence requires the native desktop app.</p>}
    <form onSubmit={event => { event.preventDefault(); void find(); }}>
      <label>Search saved file operations<input aria-label="Search saved file operations" value={query} maxLength={1024} disabled={!native} onChange={event => { changed(); setQuery(event.target.value); }} /></label>
      <label>Recorded state<select aria-label="Saved file operation state" value={phase} disabled={!native} onChange={event => { changed(); setPhase(event.target.value as FileEvidencePhase | ""); }}><option value="">All states</option>{Object.entries(labels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
      <fieldset><legend>Saved file recording dates (UTC)</legend>
        <label>From<input type="date" aria-label="Saved file from date" value={fromDate} disabled={!native} onChange={event => { changed(); setFromDate(event.target.value); }} /></label>
        <label>Through<input type="date" aria-label="Saved file through date" value={throughDate} disabled={!native} onChange={event => { changed(); setThroughDate(event.target.value); }} /></label>
      </fieldset>
      {!datesValid && <p role="alert">Choose valid UTC dates with the start no later than the end.</p>}
      <button type="submit" className="button secondary" disabled={!native || busy || !datesValid || !validFileEvidenceQuery(query)}>Search file evidence</button>
    </form>
    {busy && <p role="status">Reading saved file evidence…</p>}
    {error && <p role="alert">Saved file evidence could not be verified. Search again to check access and the original record.</p>}
    {search && <>{search.omissions.map((note, i) => <p key={i}>{note}</p>)}<p>{search.matches.length} matching observations.{search.hasMore && " More matches exist; refine the search."}</p><ul>{search.matches.map(hit => <li key={fileEvidenceKey(hit.reference)}>
      <p>{actions[hit.action]} · {labels[hit.phase]} · Saved {hit.recordedAt}</p><pre>{hit.path}{hit.destination !== null && ` → ${hit.destination}`}</pre>
      <button type="button" className="button secondary" disabled={busy} onClick={() => void read(hit)}>Open saved file record</button>
    </li>)}</ul></>}
    {exact && <section aria-label="Exact saved file evidence">
      {onSelect && <button type="button" className="button secondary" disabled={busy} onClick={() => onSelect(exact)}>Use this file evidence</button>}
      <h3>{actions[exact.observation.action]}: {exact.observation.path}</h3><p>{labels[exact.observation.phase]}. Working copy: {exact.observation.workingCopyId}.</p>
      {exact.observation.destination !== null && <p>Destination: <code>{exact.observation.destination}</code></p>}
      {exact.observation.detail !== null && <pre>{exact.observation.detail}</pre>}
      <p>The original observation {exact.observation.originallyRetainedWriteFence ? "retained" : "did not retain"} a write fence. This does not establish current ownership or the current file contents.</p>
      {exact.omissions.map((note, i) => <p key={i}>{note}</p>)}
      <details><summary>Original observation</summary><dl><dt>Request</dt><dd><code>{exact.observation.reference.requestId}</code></dd><dt>Event</dt><dd><code>{exact.observation.reference.eventId}</code></dd><dt>Source digest</dt><dd><code>{exact.observation.reference.sourceDigest}</code></dd></dl></details>
    </section>}
  </section>;
}
