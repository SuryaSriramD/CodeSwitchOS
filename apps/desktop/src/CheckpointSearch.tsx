import { useEffect, useRef, useState } from "react";
import type { ChatExportApi, ChatExportCheckpointSelector, CheckpointSearchReference, CheckpointSearchApi, CheckpointSearchHit, CheckpointSearchObservation, CheckpointSearchRequest, Provider } from "@codeswitchos/shared";
import { CheckpointArchiveExport } from "./ChatArchiveExport";
import type { CheckpointEvidenceObservation } from "./continuation-checkpoint-evidence";
import { validCheckpointTitle, validateCheckpointSearch, validateSearchedCheckpoint } from "./checkpoint-search-validation";
type Api = Partial<CheckpointSearchApi & ChatExportApi> & { transport: string };
type Shown = { epoch: number; serial: number; busy?: boolean; result?: CheckpointSearchObservation; request?: CheckpointSearchRequest; exact?: CheckpointEvidenceObservation; error?: boolean };
/** One bounded page and exact reread; exports use the existing API/project owner. */
export function CheckpointSearch({ api, snapshot, onSelect }: { api: Api; snapshot: { revision: number; project: { id: string } | null }; onSelect?: (reference: CheckpointSearchReference) => void }) {
  const [query, setQuery] = useState(""), [provider, setProvider] = useState<Provider | "">("");
  const key = JSON.stringify([snapshot.project?.id, snapshot.revision, api.transport, query, provider]);
  const current = useRef({ key, api, search: api.searchCheckpointEvidence, read: api.readSearchedCheckpointEvidence, epoch: 0, serial: 0, pending: false });
  if (current.current.key !== key || current.current.api !== api || current.current.search !== api.searchCheckpointEvidence || current.current.read !== api.readSearchedCheckpointEvidence) {
    current.current = { key, api, search: api.searchCheckpointEvidence, read: api.readSearchedCheckpointEvidence, epoch: current.current.epoch + 1, serial: current.current.serial + 1, pending: false };
  }
  const epoch = current.current.epoch, active = useRef(true);
  useEffect(() => { active.current = true; return () => { active.current = false; current.current.serial++; }; }, []);
  const [state, setState] = useState<Shown>();
  const shown = state?.epoch === epoch ? state : undefined;
  const native = api.transport === "native", projectId = snapshot.project?.id;
  const live = (serial: number) => active.current && current.current.epoch === epoch && current.current.serial === serial;
  function begin() {
    if (!active.current || !native || current.current.pending) return null;
    const serial = ++current.current.serial; current.current.pending = true; setState({ epoch, serial, busy: true }); return serial;
  }
  function finish(serial: number, value: Shown) { if (live(serial)) { current.current.pending = false; setState(value); } }
  async function search(next = false) {
    if (!projectId || !validCheckpointTitle(query) || !api.searchCheckpointEvidence) return;
    const cursor = next && shown?.result?.state === "available" ? shown.result.page.nextCursor : null;
    if (next && !cursor) return;
    const serial = begin(); if (serial === null) return;
    const request: CheckpointSearchRequest = { projectId, query, provider: provider || null, conversationId: null, cursor, limit: 8 };
    try {
      const result = validateCheckpointSearch(await api.searchCheckpointEvidence(request), request);
      finish(serial, { epoch, serial, result, request });
    } catch { finish(serial, { epoch, serial, error: true }); }
  }
  async function read(hit: CheckpointSearchHit) {
    if (!api.readSearchedCheckpointEvidence || shown?.result?.state !== "available" || !shown.result.page.matches.includes(hit)) return;
    const retained = shown; const serial = begin(); if (serial === null) return;
    try {
      const exact = validateSearchedCheckpoint(await api.readSearchedCheckpointEvidence({ reference: hit.reference }), hit);
      finish(serial, { ...retained, epoch, serial, exact, busy: false });
    } catch { finish(serial, { epoch, serial, error: true }); }
  }
  const evidence = shown?.exact?.state === "available" ? shown.exact.evidence : null;
  const selected: ChatExportCheckpointSelector | null = evidence ? {
    conversationId: evidence.conversationId, checkpointCommandId: evidence.checkpointCommandId, expectedDigest: evidence.contentSha256,
    expectedSources: { header: evidence.headerSource, handoff: evidence.handoffSource },
  } : null;
  if (!projectId || !api.searchCheckpointEvidence || !api.readSearchedCheckpointEvidence) return null;
  return <section className="panel history-context" aria-label="Saved checkpoint search">
    <header className="panel-heading"><div><span className="mini-label">SAVED CONTEXT</span><h2>Find saved checkpoints</h2></div></header>
    <p>Search conversation titles in this project, then read the exact saved checkpoint. Checkpoint body text is not searched.</p>
    <p>Discovery may be incomplete when catalog entries are missing. A page with no matches does not prove that no checkpoints exist.</p>
    {!native && <p>Checkpoint search requires the native desktop app.</p>}
    <form onSubmit={event => { event.preventDefault(); void search(); }}>
      <label>Checkpoint conversation title<input aria-label="Checkpoint conversation title" value={query} maxLength={256} disabled={!native} onChange={event => setQuery(event.target.value)} /></label>
      <label>Checkpoint provider<select aria-label="Checkpoint provider" value={provider} disabled={!native} onChange={event => setProvider(event.target.value as Provider | "")}><option value="">Both providers</option><option value="codex">Codex</option><option value="claude">Claude</option></select></label>
      <button type="submit" className="button secondary" disabled={!native || shown?.busy || !validCheckpointTitle(query)}>Search checkpoint titles</button>
    </form>
    {shown?.busy && <p role="status">Reading checkpoint sources…</p>}
    {shown?.error && <p role="alert">Saved checkpoint sources could not be verified. Search again to check current access and original records.</p>}
    {shown?.result?.state === "unavailable" && <p role="status">{shown.result.reason}</p>}
    {shown?.result?.state === "available" && <>
      <p>{shown.result.page.inspectedConversations} conversation candidates inspected; {shown.result.page.matches.length} checkpoints found; {shown.result.page.unavailableConversations} exact sources unavailable. This page inspects at most eight candidates.</p>
      <ul>{shown.result.page.matches.map(hit => <li key={hit.reference.conversationId}><p>{hit.title} · {hit.provider}</p><button type="button" className="button secondary" disabled={shown.busy} onClick={() => { void read(hit); }}>Read exact checkpoint</button></li>)}</ul>
      {shown.result.page.nextCursor && <button type="button" className="button secondary" disabled={shown.busy} onClick={() => { void search(true); }}>Next checkpoint candidates</button>}
    </>}
    {shown?.exact?.state === "unavailable" && <p role="status">{shown.exact.reason}</p>}
    {shown?.exact?.state === "available" && <section aria-label="Exact searched checkpoint"><h3>Saved checkpoint · read only</h3><pre>{shown.exact.evidence.content}</pre><ul>{[...shown.exact.evidence.recordedOmissions, ...shown.exact.evidence.omissions].map((note, i) => <li key={i}>{note}</li>)}</ul><p>Original create command <code>{shown.exact.evidence.checkpointCommandId}</code></p></section>}
    {onSelect && evidence && <button type="button" className="button secondary" disabled={!native || shown?.busy} onClick={() => onSelect({ projectId: evidence.projectId, conversationId: evidence.conversationId, checkpointCommandId: evidence.checkpointCommandId, expectedDigest: evidence.contentSha256, headerSource: structuredClone(evidence.headerSource), handoffSource: structuredClone(evidence.handoffSource) })}>Use this checkpoint evidence</button>}
    {api.getChatExportContext && api.previewCheckpointExport && <CheckpointArchiveExport api={api} projectId={projectId}
      snapshotRevision={snapshot.revision} checkpoint={selected} enabled={native && !!selected && !shown?.busy}
      observationGeneration={current.current.serial} />}
  </section>;
}
