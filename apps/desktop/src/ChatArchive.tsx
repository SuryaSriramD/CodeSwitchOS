import { useEffect, useRef, useState } from "react";
import type { ChatArchiveApi, ChatArchiveBackfillProgress, ChatArchivePage, ChatArchivePageRequest, ChatEvidenceEvent, ChatEvidenceKind, ChatEvidenceReadResult, ChatEvidenceSearchRequest, ChatEvidenceSearchResult, Provider } from "@codeswitchos/shared";
import { historyOwner } from "./project-history-owner";
import { chatEvidenceKinds, chatEvidenceText, validateChatArchivePage, validateChatBackfill, validateChatEvidenceRead, validateChatEvidenceSearch } from "./chat-archive-validation";

type Api = Partial<ChatArchiveApi> & { transport: string };
const labels: Record<ChatEvidenceKind, string> = { userMessage: "User message", assistantMessage: "Assistant message", providerObservation: "Provider observation", providerCommandResult: "Provider command result", fileObservation: "File observation", turnStatus: "Turn status", checkpointReference: "Checkpoint reference", historicalSnapshot: "Recovered snapshot", nativeTransportBatch: "Native transport observation" };
export function ChatArchive({ api, snapshot, onSelect }: { api: Api; snapshot: { revision: number; project: { id: string } | null }; onSelect?: (value: ChatEvidenceReadResult) => void }) {
  const projectId = snapshot.project?.id;
  if (!projectId || !api.searchChatEvidence || !api.readChatEvidenceEvent) return null;
  return <ArchiveContent key={`${historyOwner(api).id}:${projectId}:${snapshot.revision}`} api={api} projectId={projectId} onSelect={onSelect} />;
}

function ArchiveContent({ api, projectId, onSelect }: { api: Api; projectId: string; onSelect?: (value: ChatEvidenceReadResult) => void }) {
  const [query, setQuery] = useState("");
  const [provider, setProvider] = useState<Provider | "">("");
  const [kind, setKind] = useState<ChatEvidenceKind | "">("");
  const [search, setSearch] = useState<{ request: ChatEvidenceSearchRequest; result: ChatEvidenceSearchResult } | null>(null);
  const [exact, setExact] = useState<ChatEvidenceReadResult | null>(null);
  const [page, setPage] = useState<{ request: ChatArchivePageRequest; result: ChatArchivePage } | null>(null);
  const [raw, setRaw] = useState<{ eventId: string; value: unknown } | null>(null);
  const [progress, setProgress] = useState<ChatArchiveBackfillProgress | null | undefined>(undefined);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const generation = useRef(0); const active = useRef(true); const pending = useRef(false);
  useEffect(() => { active.current = true; return () => { active.current = false; generation.current++; }; }, []);
  const native = api.transport === "native";
  const current = (ticket: number) => active.current && ticket === generation.current;
  async function run(action: (ticket: number) => Promise<void>) {
    if (!native || pending.current) return;
    pending.current = true; setBusy(true); setError(null); const ticket = ++generation.current;
    try { await action(ticket); }
    catch (cause) { if (current(ticket)) { setSearch(null); setExact(null); setPage(null); setRaw(null); setError(cause instanceof Error ? cause.message : "Saved evidence could not be read."); } }
    finally { if (current(ticket)) { pending.current = false; setBusy(false); } }
  }
  function changed() { setSearch(null); setExact(null); setPage(null); setRaw(null); }
  async function find() {
    if (!query.trim() || !api.searchChatEvidence) return;
    const request: ChatEvidenceSearchRequest = { projectId, query, provider: provider || null, kind: kind || null, conversationId: null, limit: 20 };
    await run(async ticket => {
      const result = validateChatEvidenceSearch(await api.searchChatEvidence!(request), request);
      if (current(ticket)) { setSearch({ request, result }); setExact(null); setPage(null); setRaw(null); }
    });
  }
  async function read(conversationId: string, commandId: string, eventId: string) {
    if (!api.readChatEvidenceEvent) return;
    const request = { projectId, conversationId, commandId, eventId };
    await run(async ticket => {
      const result = validateChatEvidenceRead(await api.readChatEvidenceEvent!(request), request);
      if (current(ticket)) {
        if (search && result.lifecycleGeneration !== search.result.lifecycleGeneration) { setSearch(null); setExact(null); setPage(null); setRaw(null); throw new Error("Project access changed. Search again before opening saved evidence."); }
        setExact(result); setPage(null); setRaw(null);
      }
    });
  }
  async function conversation(next = false) {
    if (!exact || !api.readDirectChatArchivePage) return;
    const request: ChatArchivePageRequest = { projectId, conversationId: exact.event.identity.conversationId, afterRevision: next ? page!.result.nextRevision : null, throughRevision: next ? page!.result.throughRevision : null, limit: 4 };
    await run(async ticket => {
      const result = validateChatArchivePage(await api.readDirectChatArchivePage!(request), request);
      if (current(ticket)) { setPage({ request, result }); setRaw(null); }
    });
  }
  async function readRaw(event: ChatEvidenceEvent) {
    if (!api.readDirectChatArchiveRaw) return;
    await run(async ticket => {
      const value = await api.readDirectChatArchiveRaw!({ projectId, conversationId: event.identity.conversationId, commandId: event.commandId, eventId: event.eventId });
      if (current(ticket)) setRaw({ eventId: event.eventId, value });
    });
  }
  async function recovery(advance: boolean) {
    if (!api.getDirectChatArchiveBackfill || !api.advanceDirectChatArchiveBackfill) return;
    await run(async ticket => {
      const result = validateChatBackfill(advance ? await api.advanceDirectChatArchiveBackfill!({ limit: 32 }) : await api.getDirectChatArchiveBackfill!());
      if (current(ticket)) {
        if (result && progress && result.revision < progress.revision) throw new Error("History recovery returned an older status. Read its current status again.");
        setProgress(result);
      }
    });
  }
  function evidence(event: ChatEvidenceEvent) {
    return <article key={event.eventId} aria-label={`Saved ${event.data.kind}`}>
      <p><strong>{labels[event.data.kind]}</strong> · {event.identity.provider} · observation {event.conversationSequence}</p>
      <p>Saved {event.recordedAt}{event.normalizedRedacted ? " · redacted" : ""}</p>
      {event.data.kind === "nativeTransportBatch" && <p>Native byte capture and process observations. Raw content is omitted; these facts do not settle parsed results or writer ownership.</p>}
      {event.data.kind === "providerCommandResult" && <p>Result reported through the provider protocol; independent native checks are recorded separately.</p>}
      {event.data.kind === "historicalSnapshot" && <><p>Recovered from a bounded historical snapshot.</p><ul>{event.data.source.omissions.map((item, index) => <li key={index}>{item}</li>)}</ul></>}
      <pre>{chatEvidenceText(event.data)}</pre>
      <details><summary>Provenance</summary><pre>{JSON.stringify(event.identity, null, 2)}</pre><p>Original event <code>{event.eventId}</code> · command <code>{event.commandId}</code></p></details>
      {event.raw.status === "captured" ? <button className="button secondary" disabled={busy || !api.readDirectChatArchiveRaw} onClick={() => void readRaw(event)}>Read retained provider JSON</button> : <p>Raw evidence {event.raw.status}: {event.raw.reason}</p>}
      {raw?.eventId === event.eventId && <details open><summary>Retained provider JSON</summary><pre>{JSON.stringify(raw.value, null, 2)}</pre></details>}
    </article>;
  }
  return <section className="panel history-context" aria-label="Saved chat evidence">
    <header className="panel-heading"><div><span className="mini-label">SAVED CHATS</span><h2>Find conversation evidence</h2></div></header>
    <p>Search this project’s retained conversation observations. Provider claims, recovered snapshots and missing raw evidence keep their original labels.</p>
    {!native && <p>Saved chat evidence requires the native desktop app.</p>}
    <form onSubmit={event => { event.preventDefault(); void find(); }}>
      <label>Search saved chats<input aria-label="Search saved chats" value={query} maxLength={1024} disabled={busy || !native} onChange={event => { setQuery(event.target.value); changed(); }} /></label>
      <label>Provider<select aria-label="Saved chat provider" value={provider} disabled={busy || !native} onChange={event => { setProvider(event.target.value as Provider | ""); changed(); }}><option value="">Both providers</option><option value="codex">Codex</option><option value="claude">Claude</option></select></label>
      <label>Evidence type<select aria-label="Saved chat evidence type" value={kind} disabled={busy || !native} onChange={event => { setKind(event.target.value as ChatEvidenceKind | ""); changed(); }}><option value="">All retained observations</option>{chatEvidenceKinds.map(item => <option key={item} value={item}>{labels[item]}</option>)}</select></label>
      <button className="button secondary" disabled={busy || !native || !query.trim()} type="submit">Search saved evidence</button>
    </form>
    {busy && <p role="status">Reading saved evidence…</p>}{error && <p role="alert">{error}</p>}
    {search && <><p>{search.result.matches.length} matching observations{search.result.hasMore ? "; more matches exist. Refine the search or open a conversation’s pages." : "."}</p>
      <ul>{search.result.matches.map(hit => <li key={hit.eventId}><p>{hit.identity.provider} · {labels[hit.kind]} · {hit.recordedAt}</p><pre>{hit.preview}</pre>{hit.previewTruncated && <p>Preview shortened. Open the exact observation for retained text.</p>}<button className="button secondary" disabled={busy} onClick={() => void read(hit.identity.conversationId, hit.commandId, hit.eventId)}>Open saved observation</button></li>)}</ul>
    </>}
    {exact && <section aria-label="Exact saved chat evidence">{evidence(exact.event)}{onSelect && <button type="button" className="button secondary" disabled={busy} onClick={() => onSelect(exact)}>Use this conversation evidence</button>}<button className="button secondary" disabled={busy || !api.readDirectChatArchivePage} onClick={() => void conversation()}>Read this conversation from the beginning</button></section>}
    {page && <section aria-label="Saved conversation page"><h3>Conversation archive</h3><p>Through saved revision {page.result.throughRevision ?? 0}. New observations are excluded until you read from the beginning again.</p>{page.result.batches.flatMap(batch => batch.events).map(evidence)}{page.result.hasMore && <button className="button secondary" disabled={busy} onClick={() => void conversation(true)}>Next saved page</button>}</section>}
    <details><summary>Recover earlier chat history</summary><p>Convert retained snapshots from earlier app versions into searchable evidence across saved projects. Missing or truncated original content stays marked as unavailable. Recovery does not resume a provider.</p>
      <button className="button secondary" disabled={busy || !native || !api.getDirectChatArchiveBackfill} onClick={() => void recovery(false)}>Read history recovery status</button>
      {progress === null && <p>History recovery has not been initialized by the native chat connection.</p>}
      {progress && <><p>{progress.complete ? "Recovery complete" : "Recovery in progress"}: {progress.recoveredObservations} retained observations, {progress.repeatedSnapshots} repeated snapshots, {progress.deletedProjectSnapshotEntries} deleted-project entries omitted.</p><p>{progress.emptyConversationSnapshots} empty snapshots; {progress.unrepresentedJournalRevisions} unavailable journal revisions.</p>{!progress.complete && <button className="button secondary" disabled={busy || !native} onClick={() => void recovery(true)}>Recover next history batch</button>}</>}
    </details>
  </section>;
}
