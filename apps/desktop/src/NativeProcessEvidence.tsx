import { validEvidenceDates } from "./evidence-search-dates";
import { useEffect, useRef, useState } from "react";
import type { NativeProcessEvidenceApi, NativeProcessEvidenceReadResult, NativeProcessEvidenceRole, NativeProcessEvidenceSearchHit, NativeProcessEvidenceSearchResult } from "@codeswitchos/shared";
import { historyOwner } from "./project-history-owner";
import { nativeProcessEvidenceKey, validNativeProcessQuery, validateNativeProcessRead, validateNativeProcessSearch } from "./native-process-evidence-validation";

type Api = Partial<NativeProcessEvidenceApi> & { transport: string };
const unavailable = "Saved process evidence could not be verified. Search again to check access and the original record.";
const sourceLabels = { nativeLauncher: "Native launcher", nativeWaitid: "Native process wait", packagedTaskHost: "Packaged task host" };
const roleLabels = { intent: "Launch intent", observation: "Process observation" };

/** This view owns only bounded historical reads. Native records never become replay controls. */
export function NativeProcessEvidence({ api, snapshot, onSelect }: { api: Api; snapshot: { revision: number; project: { id: string } | null }; onSelect?: (value: NativeProcessEvidenceReadResult) => void }) {
  const projectId = snapshot.project?.id;
  if (!projectId || !api.searchNativeProcessEvidence || !api.readNativeProcessEvidenceBatch) return null;
  return <ProcessEvidenceContent key={`${historyOwner(api).id}:${api.transport}:${projectId}:${snapshot.revision}`} api={api} projectId={projectId} onSelect={onSelect} />;
}

function ProcessEvidenceContent({ api, projectId, onSelect }: { api: Api; projectId: string; onSelect?: (value: NativeProcessEvidenceReadResult) => void }) {
  const [query, setQuery] = useState("");
  const [role, setRole] = useState<NativeProcessEvidenceRole | "">("");
  const [fromDate, setFromDate] = useState(""), [throughDate, setThroughDate] = useState("");
  const recordedDates = fromDate || throughDate ? { from: fromDate || null, through: throughDate || null } : undefined;
  const datesValid = validEvidenceDates(recordedDates);
  const [search, setSearch] = useState<NativeProcessEvidenceSearchResult | null>(null);
  const [exact, setExact] = useState<NativeProcessEvidenceReadResult | null>(null);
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
    if (!datesValid || !validNativeProcessQuery(query) || !api.searchNativeProcessEvidence) return;
    const request = { projectId, query, processRunId: null, role: role || null, limit: 20, ...(recordedDates ? { recordedDates } : {}) };
    await run(async ticket => {
      setSearch(null);
      const raw = await api.searchNativeProcessEvidence!(request);
      if (!current(ticket)) return;
      const result = validateNativeProcessSearch(raw, request);
      if (current(ticket)) setSearch(result);
    });
  }
  async function read(hit: NativeProcessEvidenceSearchHit) {
    if (!search || !api.readNativeProcessEvidenceBatch || !search.matches.includes(hit)) return;
    const lifecycle = search.lifecycleGeneration;
    await run(async ticket => {
      const raw = await api.readNativeProcessEvidenceBatch!({ reference: { ...hit.reference } });
      if (!current(ticket)) return;
      const result = validateNativeProcessRead(raw, hit, lifecycle);
      if (current(ticket)) setExact(result);
    });
  }
  return <section className="panel history-context" aria-label="Saved process evidence">
    <header className="panel-heading"><div><span className="mini-label">SAVED PROCESSES</span><h2>Find terminal and task evidence</h2></div></header>
    <p>Search this project’s retained native launch intents and process observations. These are historical records, not current process status.</p>
    <p>Terminal output is omitted. Descendant process settlement is unverified. A shell exit alone does not establish which command ran or whether a check passed.</p>
    {!native && <p>Saved process evidence requires the native desktop app.</p>}
    <form onSubmit={event => { event.preventDefault(); void find(); }}>
      <label>Search saved processes<input aria-label="Search saved processes" value={query} maxLength={1024} disabled={!native} onChange={event => { changed(); setQuery(event.target.value); }} /></label>
      <label>Record type<select aria-label="Saved process record type" value={role} disabled={!native} onChange={event => { changed(); setRole(event.target.value as NativeProcessEvidenceRole | ""); }}><option value="">All process records</option><option value="intent">Launch intents</option><option value="observation">Process observations</option></select></label>
      <fieldset><legend>Saved process recording dates (UTC)</legend>
        <label>From<input type="date" aria-label="Saved process from date" value={fromDate} disabled={!native} onChange={event => { changed(); setFromDate(event.target.value); }} /></label>
        <label>Through<input type="date" aria-label="Saved process through date" value={throughDate} disabled={!native} onChange={event => { changed(); setThroughDate(event.target.value); }} /></label>
      </fieldset>
      {!datesValid && <p role="alert">Choose valid UTC dates with the start no later than the end.</p>}
      <button className="button secondary" type="submit" disabled={!native || busy || !datesValid || !validNativeProcessQuery(query)}>Search process evidence</button>
    </form>
    {busy && <p role="status">Reading saved process evidence…</p>}{error && <p role="alert">{unavailable}</p>}
    {search && <><p>{search.matches.length} matching records.{search.hasMore && " More matches exist; refine the search to see other records."}</p><ul>{search.matches.map(hit => <li key={nativeProcessEvidenceKey(hit.reference)}>
      <p>{roleLabels[hit.role]} · Saved {hit.recordedAt}{hit.retainedRedacted && " · Redacted"}</p><pre>{hit.preview}</pre>
      {hit.previewTruncated && <p>Preview shortened. Open the saved record for its retained details.</p>}
      <button className="button secondary" type="button" disabled={busy} onClick={() => void read(hit)}>Open saved process record</button>
    </li>)}</ul></>}
    {exact && <><ExactRecord value={exact} />{onSelect && <button type="button" className="button secondary" disabled={busy} onClick={() => onSelect(exact)}>Use this process evidence</button>}</>}
  </section>;
}

function ExactRecord({ value }: { value: NativeProcessEvidenceReadResult }) {
  const { intent, observation } = value.batch, data = observation?.data;
  return <section aria-label="Exact saved process evidence">
    <h3>{roleLabels[value.role]}</h3>
    {intent && <><p>{intent.descriptor.kind === "ptyShell" ? "Interactive terminal launch intent" : "Named task launch intent"}. This record does not prove a process started.</p>
      <p>Program: <code>{intent.descriptor.program}</code></p><p>Working directory: <code>{intent.descriptor.canonicalCwd}</code></p>
      {intent.descriptor.args.length > 0 && <details><summary>Retained launch arguments</summary><ol>{intent.descriptor.args.map((arg, index) => <li key={index}><pre>{arg}</pre></li>)}</ol></details>}
      {intent.descriptor.definition && <p>Task: <code>{intent.descriptor.definition.taskId}</code> · Definition version: <code>{intent.descriptor.definition.version}</code></p>}
      {intent.descriptorRedacted && <p>Launch details contain redactions.</p>}</>}
    {observation && <><p>Observation source: {sourceLabels[observation.source]}</p>
      {data?.kind === "leaderExited" ? <><p>Recorded leader exit: {data.exitCode !== null ? `exit code ${data.exitCode}` : `signal ${data.signal}`}.</p><p>Observed duration: {data.durationMs} ms.</p></>
        : data?.kind === "spawnObserved" ? <p>A process start was observed.</p>
        : data?.kind === "launchIssued" ? <p>Launch was issued. This record does not prove a process started.</p>
        : data && <><p>{data.kind === "launchNotStarted" ? "Launch did not start." : data.kind === "spawnFailed" ? "Process creation failed." : "Process outcome is unknown."}</p><pre>{data.detail}</pre></>}
      {observation.detailRedacted && <p>Observation details contain redactions.</p>}</>}
    <p>Output omitted. Descendant settlement unverified. This saved record cannot resume or rerun a process.</p>
    <details><summary>Original native receipt</summary><dl>
      <dt>Process run</dt><dd><code>{value.reference.processRunId}</code></dd><dt>Original command</dt><dd><code>{value.reference.commandId}</code></dd>
      <dt>Original event</dt><dd><code>{value.reference.eventId ?? "Launch intent (no observation event)"}</code></dd>
      <dt>Project sequence</dt><dd>{value.reference.projectSequence}</dd><dt>Run revision</dt><dd>{value.reference.revision}</dd>
      <dt>Request digest</dt><dd><code>{value.reference.requestDigest}</code></dd>
    </dl></details>
  </section>;
}
