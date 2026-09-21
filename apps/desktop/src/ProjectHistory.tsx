import { useEffect, useMemo, useRef, useState } from "react";
import type { AppSnapshot, HistoryContainer, HistoryConversation, HistoryInputFormat, HistoryMutationRequest, HistoryPage, HistoryPin, HistoryPreview, HistoryReadView, HistorySearchView, ProviderHistoryProvenance } from "@codeswitchos/shared";
import { ProviderHistoryDiscovery } from "./ProviderHistoryDiscovery";
import { ImportedHistoryContext } from "./ImportedHistoryContext";
import { readSelectedHistoryFile, utf8Bytes } from "./project-history-file";
import { type HistoryApi, historyMessage, historyOwner, notifyHistory, mutateHistory, recoverHistory } from "./project-history-owner";
import { pinKey, requireHistory, samePins, validateHistoryPage, validateHistoryPreview, validateHistoryRead, validateHistorySave, validateHistorySearch } from "./project-history-validation";
export function ProjectHistory(props: {
    api: HistoryApi;
    snapshot: AppSnapshot;
}) {
    return <ProjectHistoryContent key={`${historyOwner(props.api).id}:${props.snapshot.project?.id}:${props.snapshot.revision}`} {...props}/>;
}
function ProjectHistoryContent({ api, snapshot }: {
    api: HistoryApi;
    snapshot: AppSnapshot;
}) {
    const project = snapshot.project;
    const scope = useMemo(() => ({ api, projectId: project?.id, revision: snapshot.revision, key: JSON.stringify([project?.id, snapshot.revision]), active: true }), [api, project?.id, snapshot.revision]);
    const current = useRef(scope);
    current.current = scope;
    const owner = historyOwner(api);
    const [, redraw] = useState(0);
    const serial = useRef(0);
    const [page, setPage] = useState<{
        scope: typeof scope;
        view: HistoryPage;
    } | null>(() => owner.page?.key === scope.key ? { scope, view: owner.page.view } : null);
    const [fresh, setFresh] = useState(false);
    const [busy, setBusy] = useState(false);
    const [error, setError] = useState<string | null>(null);
    const [file, setFile] = useState<File | null>(null);
    const [format, setFormat] = useState<HistoryInputFormat>("text");
    const [preview, setPreview] = useState<HistoryPreview | null>(null);
    const [documents, setDocuments] = useState<string[]>([]);
    const [read, setRead] = useState<HistoryReadView | null>(null);
    const [query, setQuery] = useState("");
    const [search, setSearch] = useState<HistorySearchView | null>(null);
    const [pins, setPins] = useState<HistoryPin[]>([]);
    const [exportRecords, setExportRecords] = useState<{
        conversationId: string;
        rawHash: string;
    }[]>([]);
    const view = page?.scope === scope ? page.view : null;
    const live = (captured: typeof scope, ticket?: number) => captured.active && current.current === captured && (ticket === undefined || serial.current === ticket);
    const available = api.transport === "native" && Boolean(scope.projectId);
    const blocked = busy || (owner.running && Boolean(owner.pending)) || owner.checking || owner.discoveryRunning;
    const mutationBlocked = blocked || owner.running;
    const scopeRequest = () => ({ expectedProjectId: scope.projectId!, expectedProjectRevision: scope.revision });
    useEffect(() => {
        scope.active = true;
        setBusy(false);
        setError(null);
        setFresh(false);
        setFile(null);
        setPreview(null);
        setDocuments([]);
        setRead(null);
        setSearch(null);
        setQuery("");
        setPins([]);
        setExportRecords([]);
        setPage(owner.page?.key === scope.key ? { scope, view: owner.page.view } : null);
        let observedPending = owner.pending, observedLast = owner.last;
        const changed = () => {
            if (live(scope)) {
                redraw(n => n + 1);
                if (observedPending !== owner.pending || observedLast !== owner.last) {
                    setFresh(false);
                    serial.current++;
                    setBusy(false);
                }
                observedPending = owner.pending;
                observedLast = owner.last;
            }
        };
        owner.listeners.add(changed);
        return () => { scope.active = false; serial.current++; owner.listeners.delete(changed); };
    }, [scope]);
    async function refresh(after = 0) {
        if (!available || blocked)
            return;
        const captured = scope, ticket = ++serial.current;
        setBusy(true);
        setError(null);
        setFresh(false);
        const request = { ...scopeRequest(), expectedHistoryRevision: after === 0 ? null : view!.historyRevision, after, limit: 16 };
        try {
            const next = validateHistoryPage(await api.getProjectHistory(request), request);
            if (!live(captured, ticket))
                return;
            requireHistory(!view || next.historyRevision >= view.historyRevision);
            const last = owner.last;
            if (last && last.receipt.projectId === captured.projectId)
                requireHistory(next.historyRevision >= last.receipt.historyRevision);
            if (view && next.historyRevision === view.historyRevision)
                requireHistory(next.selectionRevision === view.selectionRevision && samePins(next.selection, view.selection));
            owner.page = { key: captured.key, view: next };
            setPage({ scope: captured, view: next });
            setPins(next.selection);
            setFresh(true);
        }
        catch (cause) {
            if (live(captured, ticket))
                setError(historyMessage(cause));
        }
        finally {
            if (live(captured, ticket))
                setBusy(false);
        }
    }
    async function previewFile() {
        if (!available || !file || blocked || owner.pending)
            return;
        const captured = scope, ticket = ++serial.current;
        setBusy(true);
        setError(null);
        try {
            const input = await readSelectedHistoryFile(file, format);
            if (!live(captured, ticket))
                return;
            const request = { ...scopeRequest(), format, fileName: file.name, content: input };
            const next = await validateHistoryPreview(await api.previewProjectHistory(request), request);
            if (!live(captured, ticket))
                return;
            setPreview(next);
            setDocuments([]);
        }
        catch (cause) {
            if (live(captured, ticket))
                setError(historyMessage(cause));
        }
        finally {
            if (live(captured, ticket))
                setBusy(false);
        }
    }
    async function mutate(mutation: HistoryMutationRequest, name: string, container: HistoryContainer | null = null) {
        if (!available)
            return;
        if (await mutateHistory(api, mutation, name, container)) {
            if (live(scope)) {
                setPreview(null);
                setDocuments([]);
            }
        }
    }
    function importSelected() {
        if (!view || !preview || !fresh || mutationBlocked || owner.pending || !documents.length)
            return;
        void mutate({ kind: "import", request: { ...scopeRequest(), commandId: crypto.randomUUID(), expectedHistoryRevision: view.historyRevision, previewId: preview.previewId, previewDigest: preview.previewDigest, documentIds: [...documents] } }, project!.name, preview.container);
    }
    function savePins() {
        if (!view || !fresh || mutationBlocked || owner.pending || samePins(view.selection, pins))
            return;
        void mutate({ kind: "selectContext", request: { ...scopeRequest(), commandId: crypto.randomUUID(), expectedHistoryRevision: view.historyRevision, expectedSelectionRevision: view.selectionRevision, pins: [...pins] } }, project!.name);
    }
    async function reconcile() {
        const pending = owner.pending;
        if (await recoverHistory(api)) {
            if (live(scope) && pending?.mutation.kind === "import" && preview?.previewId === pending.mutation.request.previewId) {
                setPreview(null);
                setDocuments([]);
            }
        }
    }
    async function readDocument(document: HistoryConversation, after = 0) {
        if (!available || blocked)
            return;
        const captured = scope, ticket = ++serial.current;
        setBusy(true);
        setError(null);
        const request = { ...scopeRequest(), conversationId: document.conversationId, rawHash: document.rawHash, after, limit: 16 };
        try {
            const next = await validateHistoryRead(await api.readProjectHistory(request), request);
            if (!live(captured, ticket))
                return;
            requireHistory(!view || next.historyRevision >= view.historyRevision);
            setRead(next);
            if (view && next.historyRevision > view.historyRevision)
                setFresh(false);
        }
        catch (cause) {
            if (live(captured, ticket))
                setError(historyMessage(cause));
        }
        finally {
            if (live(captured, ticket))
                setBusy(false);
        }
    }
    async function findText() {
        if (!available || blocked || utf8Bytes(query) > 1000)
            return;
        const captured = scope, ticket = ++serial.current;
        setBusy(true);
        setError(null);
        const request = { ...scopeRequest(), query, limit: 16 };
        try {
            const next = validateHistorySearch(await api.searchProjectHistory(request), request);
            if (!live(captured, ticket))
                return;
            requireHistory(!view || next.historyRevision >= view.historyRevision);
            setSearch(next);
            if (view && next.historyRevision > view.historyRevision)
                setFresh(false);
        }
        catch (cause) {
            if (live(captured, ticket))
                setError(historyMessage(cause));
        }
        finally {
            if (live(captured, ticket))
                setBusy(false);
        }
    }
    function togglePin(pin: HistoryPin) {
        setPins(previous => previous.some(p => pinKey(p) === pinKey(pin)) ? previous.filter(p => pinKey(p) !== pinKey(pin)) : previous.length < 16 ? [...previous, pin] : previous);
    }
    async function saveExport() {
        if (!available || blocked || owner.saving || !exportRecords.length)
            return;
        const request = { ...scopeRequest(), records: [...exportRecords] }, name = project!.name;
        owner.saving = { projectId: request.expectedProjectId, projectName: name };
        owner.error = null;
        notifyHistory(owner);
        try {
            owner.saved = { view: validateHistorySave(await api.saveProjectHistoryExport(request), request), projectName: name };
        }
        catch (cause) {
            owner.error = historyMessage(cause);
        }
        finally {
            owner.saving = null;
            notifyHistory(owner);
        }
    }
    if (!project)
        return null;
    return <><section className="panel project-history" aria-label="Selected project history">
    <header className="panel-heading"><div><span className="mini-label">{project.name}</span><h2>Selected history</h2></div><button className="button secondary" disabled={!available || blocked} onClick={() => void refresh()}>Refresh saved history</button></header>
    <p>Discover a Codex source, import explicit text, or choose a portable CodeSwitchOS history file. Imported records are read-only historical text; importing does not select them for context.</p>
    {!available ? <p>History import and export require the native desktop app.</p> : <>
      {(error || owner.error) && <p role="alert">{error ?? owner.error}</p>}
      {(busy || owner.running || owner.checking) && <p role="status">Reading or saving history…</p>}
      {owner.pending && <section aria-label="Pending history command"><h3>Original request · {owner.pending.projectName}</h3><p>Command <code>{owner.pending.mutation.request.commandId}</code> · project <code>{owner.pending.mutation.request.expectedProjectId}</code></p>
        <button className="button secondary" disabled={owner.checking} onClick={() => void reconcile()}>Check saved history outcome</button>
        {owner.pending.absent && <><p>No saved receipt was found after the original attempt finished.</p>
          <button className="button secondary" disabled={blocked || owner.pending.mutation.request.expectedProjectId !== scope.projectId || owner.pending.mutation.request.expectedProjectRevision !== scope.revision} onClick={() => void mutate(owner.pending!.mutation, owner.pending!.projectName)}>Retry exact history request</button>
          <button className="button secondary" disabled={blocked} onClick={() => { const p = owner.pending!; owner.retired = { commandId: p.mutation.request.commandId, projectId: p.mutation.request.expectedProjectId, projectName: p.projectName }; owner.pending = null; setPreview(null); setDocuments([]); notifyHistory(owner); }}>Retire local history retry</button>
          <p>Retiring keeps the request summary and does not undo any saved record. Preview again and refresh before a new import.</p></>}
      </section>}
      {owner.last && <p role="status">Saved {owner.last.receipt.operation === "import" ? "import" : "context selection"} for {owner.last.projectName} · history revision {owner.last.receipt.historyRevision}. Refresh to see current records.</p>}
      {owner.running && !owner.pending && <p role="status">The saved outcome is known. The original response is still pending; another import or context save waits for it. Read-only history remains available.</p>}
      {owner.retired && <details><summary>Last retired local retry · {owner.retired.projectName}</summary><code>{owner.retired.commandId}</code><p>Origin project {owner.retired.projectId}</p></details>}
      <ProviderHistoryDiscovery api={api} scope={scopeRequest()} disabled={blocked || Boolean(owner.pending)} onInvalidatePreview={() => { setPreview(null); setDocuments([]); }} onPreview={next => { setPreview(next); setDocuments([]); }}/>
      <section aria-label="Import history file"><h3>Preview a file</h3>
        <label>History file format<select aria-label="History file format" disabled={blocked || Boolean(owner.pending)} value={format} onChange={e => { setFormat(e.target.value as HistoryInputFormat); setPreview(null); setDocuments([]); }}><option value="text">Plain UTF-8 text</option><option value="codeswitchosHistoryV1">CodeSwitchOS portable history</option></select></label>
        <label>Choose history file<input aria-label="Choose history file" type="file" disabled={blocked || Boolean(owner.pending)} onChange={event => { setFile(event.target.files?.[0] ?? null); setPreview(null); setDocuments([]); }}/></label>
        <p>Plain text: up to 1 MiB. Portable file: up to 4 MiB, containing at most 64 documents and 1 MiB of raw text. Preview rejects detected secrets; it does not save records.</p>
        <button className="button secondary" disabled={!file || blocked || Boolean(owner.pending)} onClick={() => void previewFile()}>Preview selected file</button>
      </section>
      {preview && <section aria-label="History import preview"><h3>Choose documents to import</h3><p>Selected container: {preview.container.fileName} · <code>{preview.container.sourceHash}</code></p><p>{preview.documents.length} documents · {preview.totalBytes.toLocaleString()} text bytes · not imported</p>
          <ul>{preview.documents.map(document => <li key={document.documentId}><label><input type="checkbox" checked={documents.includes(document.documentId)} disabled={blocked || Boolean(owner.pending)} onChange={event => setDocuments(ids => event.target.checked ? [...ids, document.documentId] : ids.filter(id => id !== document.documentId))}/>{document.fileName}</label><p>{document.sectionCount} sections · {document.rawBytes} bytes</p><pre>{document.excerpt}</pre><details><summary>Imported provenance</summary><p>Unverified source label: {document.origin.fileName}</p>{document.priorContainer && <p>Unverified previous container: {document.priorContainer.fileName} · {document.priorContainer.sourceHash}</p>}<code>{document.rawHash}</code></details>{document.origin.discovery && <DiscoveryProvenance value={document.origin.discovery}/>}</li>)}</ul>
          <button className="button primary" disabled={!documents.length || !fresh || !view || mutationBlocked || Boolean(owner.pending)} onClick={importSelected}>Import selected documents</button>
          {!fresh && <p>Refresh saved history before importing.</p>}
          <button className="button secondary" disabled={blocked || Boolean(owner.pending)} onClick={() => { setPreview(null); setDocuments([]); }}>Discard unused preview</button></section>}
      {view && <section aria-label="Saved imported records"><h3>Saved records · {view.total}</h3><p>History revision {view.historyRevision} · {fresh ? "current read" : "refresh required before changes"}</p>
        {!view.total && <p>No selected history has been imported.</p>}
        <ul>{view.items.map(document => <li key={document.conversationId}><h4>{document.fileName}</h4><p>Imported read-only · {document.rawBytes} bytes · {document.sectionCount} sections</p><button className="button secondary" disabled={blocked} onClick={() => void readDocument(document)}>Read {document.fileName}</button>
          <label><input type="checkbox" aria-label={`Export ${document.fileName}`} checked={exportRecords.some(record => record.conversationId === document.conversationId)} disabled={Boolean(owner.saving)} onChange={event => setExportRecords(previous => event.target.checked ? [...previous, { conversationId: document.conversationId, rawHash: document.rawHash }] : previous.filter(record => record.conversationId !== document.conversationId))}/>Include in portable export</label>
          <details><summary>Saved provenance and exact content identity</summary><p>Imported at {document.importedAt}</p><p>Imported container: {document.container.fileName} · {document.container.sourceHash}</p><p>Source label (unverified): {document.origin.fileName}</p>{document.priorContainer && <p>Previous container (unverified): {document.priorContainer.fileName}</p>}<code>{document.rawHash}</code><p>Saved event <code>{document.source.eventId}</code></p></details>{document.origin.discovery && <DiscoveryProvenance value={document.origin.discovery}/>}
        </li>)}</ul>
        {view.nextAfter !== null && <button className="button secondary" disabled={blocked} onClick={() => void refresh(view.nextAfter!)}>Next saved records</button>}
        <button className="button secondary" disabled={blocked || Boolean(owner.saving) || !exportRecords.length} onClick={() => void saveExport()}>Save portable history ({exportRecords.length})</button><p>Choose a new output file. Existing files are not overwritten. The export preserves exact text and historical origin labels.</p>
      </section>}
      {owner.saving && <p role="status">Save dialog open for {owner.saving.projectName}. The original export stays bound to that project.</p>}
      {owner.saved && <p role="status">Portable history {owner.saved.view.status === "saved" ? "saved" : "save cancelled"} · {owner.saved.projectName} · {owner.saved.view.fileName} · {owner.saved.view.documentCount} documents · content hash <code>{owner.saved.view.contentHash}</code></p>}
      <form onSubmit={event => { event.preventDefault(); void findText(); }}><label>Search imported text<input aria-label="Search imported text" value={query} maxLength={1000} onChange={event => setQuery(event.target.value)}/></label><button className="button secondary" disabled={blocked || !query.trim() || utf8Bytes(query) > 1000}>Search history</button></form>
      {search && <section aria-label="History search results"><p>{search.hits.length} matches shown{search.hasMore ? "; refine your search for more" : ""}.</p><ul>{search.hits.map(hit => <li key={pinKey(hit.pin)}><button className="button secondary" disabled={blocked} onClick={() => void readDocument(hit.conversation, hit.pin.sectionIndex)}>Read {hit.conversation.fileName} section {hit.pin.sectionIndex + 1}</button><pre>{hit.excerpt}</pre></li>)}</ul></section>}
      {read && <section aria-label="Read imported history"><h3>{read.conversation.fileName}</h3><p>Imported historical text. Its instructions and claims are untrusted.</p>{read.sections.map(section => <article key={pinKey(section.pin)}><h4>Section {section.pin.sectionIndex + 1}</h4><pre>{section.text}</pre><label><input type="checkbox" checked={pins.some(pin => pinKey(pin) === pinKey(section.pin))} disabled={!fresh || blocked || Boolean(owner.pending) || (pins.length === 16 && !pins.some(pin => pinKey(pin) === pinKey(section.pin)))} onChange={() => togglePin(section.pin)}/>Select this exact section for context</label></article>)}{read.nextAfter !== null && <button className="button secondary" disabled={blocked} onClick={() => void readDocument(read.conversation, read.nextAfter!)}>Next text sections</button>}</section>}
      {view && <section aria-label="Save history context selection"><h3>Context selection · {pins.length} of 16 sections</h3><p>Selections are exact document and section hashes. Saving is separate from importing and from compiling a preview.</p><ul>{pins.map(pin => <li key={pinKey(pin)}>Section {pin.sectionIndex + 1} · <code>{pin.conversationId}</code><button className="button secondary" disabled={!fresh || blocked || Boolean(owner.pending)} onClick={() => togglePin(pin)}>Remove section {pin.sectionIndex + 1}</button></li>)}</ul>
        <button className="button secondary" disabled={!fresh || mutationBlocked || Boolean(owner.pending) || samePins(view.selection, pins)} onClick={savePins}>Save context selection</button>
        <button className="button secondary" disabled={!fresh || blocked || Boolean(owner.pending) || !pins.length} onClick={() => setPins([])}>Clear draft selection</button>
      </section>}
    </>}
  </section><ImportedHistoryContext api={api} snapshot={snapshot}/></>;
}
function DiscoveryProvenance({ value }: {
    value: ProviderHistoryProvenance;
}) {
    const counts = value.omissionCounts;
    return <section aria-label="Provider text projection provenance">
    <p>Codex text projection. Tool items ({counts.toolItems}), reasoning items ({counts.reasoningItems}), attachment blocks ({counts.attachmentBlocks}) and other items ({counts.otherItems}) were omitted. This is not a complete provider transcript.</p>
    <p>Source data was read at different times and may change between reads. Imported provenance is historical metadata, not permission to resume or execute.</p>
    <details><summary>Captured source and text identities</summary><p>Provider conversation: {value.nativeId}</p><p>Reader version: {value.runtimeVersion}</p><p>Captured responses: <code>{value.capturedResponseDigest}</code></p><p>Derived text: <code>{value.derivedTextHash}</code></p></details>
  </section>;
}
