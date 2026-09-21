import { useEffect, useRef, useState } from "react";
import type { HistoryPreview, HistoryScope, ProviderHistoryPage } from "@codeswitchos/shared";
import { historyMessage, historyOwner, notifyHistory, type HistoryApi } from "./project-history-owner";
import { validateProviderHistoryPage, validateProviderHistoryPreview } from "./provider-history-validation";
type Props = {
    api: HistoryApi;
    scope: HistoryScope;
    disabled: boolean;
    onInvalidatePreview(): void;
    onPreview(preview: HistoryPreview): void;
};
export function ProviderHistoryDiscovery(props: Props) {
    return <DiscoveryContent key={`${historyOwner(props.api).id}:${props.scope.expectedProjectId}:${props.scope.expectedProjectRevision}`} {...props}/>;
}
function DiscoveryContent({ api, scope, disabled, onInvalidatePreview, onPreview }: Props) {
    const owner = historyOwner(api), active = useRef(true), heading = useRef<HTMLHeadingElement>(null);
    const [archived, setArchived] = useState(false), [page, setPage] = useState<ProviderHistoryPage | null>(null);
    const [selected, setSelected] = useState<string | null>(null), [error, setError] = useState<string | null>(null);
    const [busy, setBusy] = useState(false), [, redraw] = useState(0);
    const available = api.transport === "native" && Boolean(api.discoverProviderHistory && api.previewProviderHistory);
    const locked = disabled || owner.discoveryRunning;
    useEffect(() => {
        active.current = true;
        const changed = () => { if (active.current)
            redraw(n => n + 1); };
        owner.listeners.add(changed);
        return () => { active.current = false; owner.listeners.delete(changed); };
    }, [owner]);
    async function find(cursor: string | null = null) {
        if (!available || locked || !api.discoverProviderHistory)
            return;
        const request = { ...scope, archived, cursor };
        owner.discoveryRunning = true;
        setBusy(true);
        setError(null);
        setSelected(null);
        onInvalidatePreview();
        notifyHistory(owner);
        try {
            const next = validateProviderHistoryPage(await api.discoverProviderHistory(request), request);
            if (!active.current)
                return;
            setPage(next);
        }
        catch (cause) {
            if (active.current) {
                setPage(null);
                setError(historyMessage(cause));
            }
        }
        finally {
            owner.discoveryRunning = false;
            notifyHistory(owner);
            if (active.current)
                setBusy(false);
        }
    }
    async function previewChosen() {
        if (!available || locked || !page || !selected || !api.previewProviderHistory)
            return;
        const source = page.items.find(item => item.sourceId === selected);
        if (!source)
            return;
        const request = { ...scope, discoveryId: page.discoveryId, sourceId: source.sourceId };
        owner.discoveryRunning = true;
        setBusy(true);
        setError(null);
        onInvalidatePreview();
        notifyHistory(owner);
        try {
            const result = validateProviderHistoryPreview(await api.previewProviderHistory(request), request, source);
            if (active.current)
                onPreview(result.preview);
        }
        catch (cause) {
            if (active.current)
                setError(historyMessage(cause));
        }
        finally {
            owner.discoveryRunning = false;
            notifyHistory(owner);
            if (active.current)
                setBusy(false);
        }
    }
    return <section aria-label="Discover provider history">
    <h3 ref={heading} tabIndex={-1}>Find Codex conversations</h3>
    <p>Search this project's folder in Codex's state database. This does not find every history file or resume a conversation. Claude history can be imported from an explicit text export below.</p>
    {!available ? <p>Provider discovery requires the native desktop discovery service.</p> : <>
      <label><input type="checkbox" checked={archived} disabled={locked} onChange={event => {
                setArchived(event.target.checked);
                setPage(null);
                setSelected(null);
                setError(null);
                onInvalidatePreview();
            }}/>Find archived conversations</label>
      <button className="button secondary" disabled={locked} onClick={() => void find()}>Find Codex sources</button>
      {busy && <p role="status">Reading selected Codex history…</p>}
      {!busy && owner.discoveryRunning && <p role="status">An earlier discovery read is still pending. Its response cannot select a source here.</p>}
      {error && <p role="alert">{error}</p>}
      {page && <>
        <p>{page.archived ? "Archived" : "Unarchived"} database results. Source labels and timestamps are provider-reported observations; the list and preview are separate reads.</p>
        {page.items.length === 0 && <p>No sources were returned on this page.</p>}
        <ul>{page.items.map(source => <li key={source.sourceId}>
          <h4>{source.title ?? "Untitled Codex conversation"}</h4>
          <p>Conversation <code>{source.nativeId}</code></p>
          <pre>{source.preview}</pre>
          <details><summary>Source details for {source.nativeId}</summary>
            <p>Folder: {source.cwd}</p><p>Created: {source.createdAt} · updated: {source.updatedAt} (Unix seconds)</p>
            <p>Creator version: {source.runtimeVersion} · history format: {source.historyMode}</p>
          </details>
          <button className="button secondary" aria-pressed={selected === source.sourceId} disabled={locked} onClick={() => {
                        setSelected(source.sourceId);
                        setError(null);
                        onInvalidatePreview();
                    }}>Choose conversation {source.nativeId}</button>
        </li>)}</ul>
        <button className="button secondary" disabled={locked || !selected} onClick={() => void previewChosen()}>Preview chosen conversation</button>
        {page.nextCursor !== null && <button className="button secondary" disabled={locked} onClick={event => {
                        if (document.activeElement === event.currentTarget)
                            heading.current?.focus();
                        void find(page.nextCursor);
                    }}>Next Codex sources</button>}
      </>}
    </>}
  </section>;
}
