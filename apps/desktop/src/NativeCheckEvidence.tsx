import { validEvidenceDates } from "./evidence-search-dates";
import { useEffect, useRef, useState } from "react";
import type { NativeCheckEvidenceApi, NativeCheckEvidenceReadResult, NativeCheckOutcome, NativeCheckEvidenceSearchHit, NativeCheckEvidenceSearchResult } from "@codeswitchos/shared";
import { historyOwner } from "./project-history-owner";
import { nativeCheckEvidenceKey, validNativeCheckQuery, validateNativeCheckRead, validateNativeCheckSearch } from "./native-check-evidence-validation";

type Api = Partial<NativeCheckEvidenceApi> & { transport: string };
const unavailable = "Saved check evidence could not be verified. Search again to check access and the original record.";
const outcomeLabels = { exitZero: "Exit code zero", exitNonzero: "Nonzero exit code", interrupted: "Interrupted", unknown: "Outcome unknown" };

/** This view owns only bounded historical reads. Native records never become replay controls. */
export function NativeCheckEvidence({ api, snapshot, onSelect }: { api: Api; snapshot: { revision: number; project: { id: string } | null }; onSelect?: (value: NativeCheckEvidenceReadResult) => void }) {
  const projectId = snapshot.project?.id;
  if (!projectId || !api.searchNativeCheckEvidence || !api.readNativeCheckEvidence) return null;
  return <CheckEvidenceContent key={`${historyOwner(api).id}:${api.transport}:${projectId}:${snapshot.revision}`} api={api} projectId={projectId} onSelect={onSelect} />;
}

function CheckEvidenceContent({ api, projectId, onSelect }: { api: Api; projectId: string; onSelect?: (value: NativeCheckEvidenceReadResult) => void }) {
  const [query, setQuery] = useState("");
  const [outcome, setOutcome] = useState<NativeCheckOutcome | "">("");
  const [fromDate, setFromDate] = useState(""), [throughDate, setThroughDate] = useState("");
  const recordedDates = fromDate || throughDate ? { from: fromDate || null, through: throughDate || null } : undefined;
  const datesValid = validEvidenceDates(recordedDates);
  const [search, setSearch] = useState<NativeCheckEvidenceSearchResult | null>(null);
  const [exact, setExact] = useState<NativeCheckEvidenceReadResult | null>(null);
  const [busy, setBusy] = useState(false), [error, setError] = useState(false);
  const epoch = useRef(0), active = useRef(true), pending = useRef(false);
  const native = api.transport === "native";
  useEffect(() => { active.current = true; return () => { active.current = false; epoch.current++; }; }, []);
  const current = (ticket: number) => active.current && epoch.current === ticket;
  function changed() {
    epoch.current++; pending.current = false; setBusy(false); setSearch(null); setExact(null); setError(false);
  }
  async function run(action: (ticket: number) => Promise<void>) {
    if (!native || !active.current || pending.current) return;
    const ticket = ++epoch.current; pending.current = true; setBusy(true); setError(false); setExact(null);
    try { await action(ticket); }
    catch { if (current(ticket)) { setSearch(null); setExact(null); setError(true); } }
    finally { if (current(ticket)) { pending.current = false; setBusy(false); } }
  }
  async function find() {
    if (!datesValid || !validNativeCheckQuery(query) || !api.searchNativeCheckEvidence) return;
    const request = { projectId, query, batchId: null, outcome: outcome || null, limit: 20, ...(recordedDates ? { recordedDates } : {}) };
    await run(async ticket => {
      setSearch(null);
      const raw = await api.searchNativeCheckEvidence!(request);
      if (!current(ticket)) return;
      const result = validateNativeCheckSearch(raw, request);
      if (current(ticket)) setSearch(result);
    });
  }
  async function read(hit: NativeCheckEvidenceSearchHit) {
    if (!search || !api.readNativeCheckEvidence || !search.matches.includes(hit)) return;
    const lifecycle = search.lifecycleGeneration;
    await run(async ticket => {
      const raw = await api.readNativeCheckEvidence!({ reference: { ...hit.reference } });
      if (!current(ticket)) return;
      const result = validateNativeCheckRead(raw, hit, lifecycle);
      if (current(ticket)) setExact(result);
    });
  }
  return <section className="panel history-context" aria-label="Saved check evidence">
    <header className="panel-heading"><div><span className="mini-label">SAVED CHECKS</span><h2>Find native check evidence</h2></div></header>
    <p>Search this project’s saved native integration check observations. Provider-reported results are kept separate.</p>
    <p>A recorded exit code does not establish that a candidate is approved or that every descendant process has settled. Output bodies are omitted from this view.</p>
    {!native && <p>Saved check evidence requires the native desktop app.</p>}
    <form onSubmit={event => { event.preventDefault(); void find(); }}>
      <label>Search saved checks<input aria-label="Search saved checks" value={query} maxLength={1024} disabled={!native} onChange={event => { changed(); setQuery(event.target.value); }} /></label>
      <label>Outcome<select aria-label="Saved check outcome" value={outcome} disabled={!native} onChange={event => { changed(); setOutcome(event.target.value as NativeCheckOutcome | ""); }}><option value="">All outcomes</option>{Object.entries(outcomeLabels).map(([value, label]) => <option key={value} value={value}>{label}</option>)}</select></label>
      <fieldset><legend>Saved check recording dates (UTC)</legend>
        <label>From<input type="date" aria-label="Saved check from date" value={fromDate} disabled={!native} onChange={event => { changed(); setFromDate(event.target.value); }} /></label>
        <label>Through<input type="date" aria-label="Saved check through date" value={throughDate} disabled={!native} onChange={event => { changed(); setThroughDate(event.target.value); }} /></label>
      </fieldset>
      {!datesValid && <p role="alert">Choose valid UTC dates with the start no later than the end.</p>}
      <button className="button secondary" type="submit" disabled={!native || busy || !datesValid || !validNativeCheckQuery(query)}>Search check evidence</button>
    </form>
    {busy && <p role="status">Reading saved check evidence…</p>}{error && <p role="alert">{unavailable}</p>}
    {search && <>{search.omissions.map((note, i) => <p key={i}>{note}</p>)}<p>{search.matches.length} matching records.{search.hasMore && " More matches exist; refine the search to see other records."}</p><ul>{search.matches.map(hit => <li key={nativeCheckEvidenceKey(hit.reference)}>
      <p>{hit.title} · {outcomeLabels[hit.outcome]} · Saved {hit.recordedAt}{hit.syntheticRuntime && " · Synthetic test runtime"}</p><pre>{hit.preview}</pre>
      {hit.previewTruncated && <p>Preview shortened. Open the saved record for its retained details.</p>}
      <button className="button secondary" type="button" disabled={busy} onClick={() => void read(hit)}>Open saved check record</button>
    </li>)}</ul></>}
    {exact && <><ExactRecord value={exact} />{onSelect && <button type="button" className="button secondary" disabled={busy} onClick={() => onSelect(exact)}>Use this check evidence</button>}</>}
  </section>;
}

function ExactRecord({ value }: { value: NativeCheckEvidenceReadResult }) {
  const observed = value.result;
  return <section aria-label="Exact saved check evidence">
    <h3>{value.title}</h3><p>{value.purpose}</p>
    <p>Native observation: {outcomeLabels[observed.outcome]}. {observed.exitCode !== null && `Exit code: ${observed.exitCode}.`} {observed.signal !== null && `Signal: ${observed.signal}.`}</p>
    {value.syntheticRuntime && <p>This check used a synthetic test runtime. It does not qualify an installed application.</p>}
    <p>Program: <code>{value.program}</code></p><p>Relative working directory: <code>{value.relativeCwd}</code></p>
    {value.arguments.length > 0 && <details><summary>Saved command arguments</summary><ol>{value.arguments.map((arg, i) => <li key={i}><pre>{arg}</pre></li>)}</ol></details>}
    <p>Candidate validation: {observed.candidateValidated ? "recorded" : "unverified"}. Workspace reconciliation: {observed.workspaceReconciled ? "recorded" : "unverified"}. Descendant settlement: {observed.descendantQuiescenceVerified ? "recorded" : "unverified"}.</p>
    {value.omissions.map((note, i) => <p key={i}>{note}</p>)}
    <p>This saved record cannot rerun a check or authorize a writer.</p>
    <details><summary>Original native receipt</summary><dl>
      <dt>Check batch</dt><dd><code>{value.reference.batchId}</code></dd>
      <dt>Original command</dt><dd><code>{value.reference.commandId}</code></dd>
      <dt>Original event</dt><dd><code>{value.reference.eventId}</code></dd>
      <dt>Source digest</dt><dd><code>{value.reference.sourceDigest}</code></dd>
      <dt>Definition</dt><dd><code>{value.checkId}</code>, version {value.definitionRevision}</dd>
      <dt>Runtime digest</dt><dd><code>{value.runtimeDigest}</code></dd>
    </dl></details>
  </section>;
}
