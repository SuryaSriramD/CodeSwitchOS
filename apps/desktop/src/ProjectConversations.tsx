import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { ConversationCatalogView, CoordinatorApi, Provider } from "@codeswitchos/shared";
import { conversationOwner } from "./project-conversations-owner";
import { conversationObjective, conversationTitle } from "./project-conversations-validation";

export function ProjectConversations({ api, projectId, projectRevision, disabled = false,
  onCatalog, onPendingChange, refreshSignal = 0, minimumSelectionRevision = 0,
  initialDraft,
}: {
  api: CoordinatorApi;
  projectId: string | null;
  projectRevision: number;
  disabled?: boolean;
  refreshSignal?: number;
  minimumSelectionRevision?: number;
  onCatalog?: (view: ConversationCatalogView) => void;
  onPendingChange?: (pending: boolean) => void;
  initialDraft?: { id: string; objective: string; supervisor: Provider };
}) {
  const owner = conversationOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const heading = useRef<HTMLHeadingElement>(null);
  const [form, setForm] = useState<"create" | string | null>(null);
  const [title, setTitle] = useState("");
  const [objective, setObjective] = useState("");
  const [provider, setProvider] = useState<Provider>("claude");
  const [formError, setFormError] = useState<string | null>(null);
  const appliedDraft = useRef<string | null>(null);
  const callback = useRef(onCatalog);
  callback.current = onCatalog;
  const pendingCallback = useRef(onPendingChange);
  pendingCallback.current = onPendingChange;
  useEffect(() => {
    owner.setScope(projectId ? { expectedProjectId: projectId, expectedProjectRevision: projectRevision } : null);
    setForm(null);
    setTitle("");
    setObjective("");
    setFormError(null);
    void owner.refresh();
  }, [owner, projectId, projectRevision]);
  useEffect(() => {
    if (owner.observePlanSelection(minimumSelectionRevision)) void owner.refresh(true);
  }, [owner, projectId, projectRevision, minimumSelectionRevision]);
  useEffect(() => {
    if (owner.evidence || refreshSignal) void owner.refresh();
  }, [owner, owner.evidence, refreshSignal]);
  useEffect(() => {
    if (owner.catalog && owner.catalog.projectId === projectId && owner.catalog.projectRevision === projectRevision)
      callback.current?.(owner.catalog);
  }, [owner.catalog, projectId, projectRevision]);
  useEffect(() => {
    pendingCallback.current?.(!!owner.pending && !owner.pending.receipt);
  }, [owner.pending, owner.pending?.receipt]);
  useEffect(() => {
    if (!initialDraft || appliedDraft.current === initialDraft.id || !projectId || !owner.catalog
      || owner.catalog.projectId !== projectId || owner.catalog.projectRevision !== projectRevision || owner.pending) return;
    appliedDraft.current = initialDraft.id;
    setForm("create");
    setTitle(Array.from(initialDraft.objective.trim().replace(/\s+/g, " ")).slice(0, 60).join(""));
    setObjective(initialDraft.objective);
    setProvider(initialDraft.supervisor);
  }, [initialDraft, projectId, projectRevision, owner.catalog, owner.pending]);
  if (api.transport !== "native") return <section className="card" aria-label="Project conversations">
    <h2>Project conversations</h2>
    <p>Saved conversations require the desktop app. Browser preview cannot create, switch or rename production conversations.</p>
  </section>;
  const view = owner.catalog?.projectId === projectId && owner.catalog.projectRevision === projectRevision ? owner.catalog : null;
  const pending = owner.pending;
  const canChange = !!view && !pending && !disabled && !owner.catalogBusy && !owner.catalogError;
  const createAtLimit = !!view && view.conversations.length >= view.limit;
  const selected = view?.conversations.find(row => row.conversationId === view.selectedConversationId);
  const invoke = (action: () => Promise<void>) => {
    setFormError(null);
    void action().catch(error => setFormError(error instanceof Error ? error.message : "Conversation request is unavailable."));
  };
  return <section className="card" aria-label="Project conversations">
    <h2 ref={heading} tabIndex={-1}>Project conversations</h2>
    <p>Each conversation keeps its own team and saved plan. Switching keeps the other conversations and their history.</p>
    {!projectId && <p>Select a project to view its conversations.</p>}
    <button className="button secondary" disabled={!projectId || owner.catalogBusy}
      onClick={() => void owner.refresh()}>Refresh conversations</button>
    {owner.catalogBusy && <button className="button secondary" disabled={owner.catalogLane.primary && owner.catalogLane.retry}
      onClick={() => void owner.refresh(true)}>Retry conversation list</button>}
    {owner.catalogError && <p role="alert">{owner.catalogError}</p>}
    {view && <>
      <p role="status">{selected ? <>Active conversation: <strong>{selected.title}</strong></> : "No saved conversations yet."}</p>
      <ul>
        {view.conversations.map(row => <li key={row.conversationId}>
          <strong>{row.title}</strong>{row.titleRedacted && " (sensitive text removed)"}
          <p>Conversation {row.conversationId} · {row.planState === "registered" ? "Team registered" : "Team registration unfinished"}
            {row.conversationId === view.selectedConversationId && " · Active"}</p>
          <button className="button secondary" disabled={!canChange || row.conversationId === view.selectedConversationId}
            aria-label={`Switch to ${row.title}, conversation ${row.conversationId}`}
            onClick={event => {
              if (document.activeElement === event.currentTarget) heading.current?.focus();
              setForm(null);
              invoke(() => owner.change({ kind: "select", conversationId: row.conversationId }));
            }}>Switch</button>
          <button className="button secondary" disabled={!canChange}
            aria-label={`Rename ${row.title}, conversation ${row.conversationId}`}
            onClick={() => { setTitle(row.title); setForm(row.conversationId); }}>Rename</button>
        </li>)}
      </ul>
      {selected?.planState === "reserved" && <p>Use “Finish team registration” in the selected plan below to complete this conversation's team.</p>}
      <button className="button secondary" disabled={!canChange || view.conversations.length >= view.limit}
        onClick={() => { setForm("create"); setTitle(""); setObjective(""); }}>New conversation</button>
      {createAtLimit && <p>This project has reached its limit of {view.limit} conversations.</p>}
    </>}
    {form && <form onSubmit={event => {
      event.preventDefault();
      if (!canChange || !conversationTitle(title.trim()) || (form === "create" && (createAtLimit || !conversationObjective(objective)))) return;
      const focused = event.currentTarget.contains(document.activeElement);
      invoke(() => owner.change(form === "create"
        ? { kind: "create", title: title.trim(), objective, supervisorProvider: provider }
        : { kind: "rename", conversationId: form, title: title.trim() }));
      setForm(null);
      if (focused) heading.current?.focus();
    }}>
      <h3>{form === "create" ? "Create a separate conversation" : "Rename conversation"}</h3>
      <label>Conversation title<input value={title} onChange={event => setTitle(event.target.value)} /></label>
      <p>Use up to 256 bytes of text. Duplicate titles are allowed; each conversation has its own identity.</p>
      {form === "create" && <>
        <label>Conversation objective<textarea value={objective} onChange={event => setObjective(event.target.value)} /></label>
        <label>Conversation supervisor<select value={provider} onChange={event => setProvider(event.target.value as Provider)}>
          <option value="claude">Claude Code</option><option value="codex">Codex</option>
        </select></label>
        <p>Creating selects the new conversation and saves a separate team. It does not call a model or approve a plan.</p>
        {createAtLimit && <p role="status">Your draft is still here, but this project cannot save another conversation.</p>}
      </>}
      <button className="button primary" type="submit" disabled={!canChange || !conversationTitle(title.trim())
        || (form === "create" && (createAtLimit || !conversationObjective(objective)))}>{form === "create" ? "Create conversation" : "Save conversation title"}</button>
      <button className="button secondary" type="button" onClick={() => { setForm(null); heading.current?.focus(); }}>Cancel conversation edit</button>
    </form>}
    {formError && <p role="alert">{formError}</p>}
    {pending && <section aria-label="Conversation request recovery">
      <h3>{pending.receipt ? "Conversation change saved" : "Recover this conversation request"}</h3>
      <p>Original project: {pending.request.expectedProjectId}</p>
      {pending.receipt ? <p>The saved receipt confirms this request. Refresh shows the current selection; recovery does not switch conversations.</p>
        : <p>{pending.awaiting ? "The original reply is still pending." : "The save result is not yet confirmed."} Recover this same request before starting another change.</p>}
      {pending.absent && !pending.receipt && <p>No saved receipt was found. {pending.awaiting
        ? "The original request may still finish; this read does not cancel it." : "You can retry the same request or finish recovery."}</p>}
      {pending.error && <p role="alert">{pending.error}</p>}
      {owner.receiptError && <p role="alert">{owner.receiptError}</p>}
      {!pending.receipt && <>
        <button className="button secondary" disabled={owner.receiptBusy} onClick={() => void owner.recover()}>Recover conversation request</button>
        {owner.receiptBusy && <button className="button secondary" disabled={owner.receiptLane.primary && owner.receiptLane.retry}
          onClick={() => void owner.recover(true)}>Retry receipt read</button>}
        <button className="button secondary" disabled={!owner.canRetrySave || disabled} onClick={() => void owner.retrySave()}>Retry same conversation request</button>
      </>}
      <button className="button secondary" disabled={!owner.canFinish} onClick={event => {
        const focused = document.activeElement === event.currentTarget;
        if (owner.finish() && focused) heading.current?.focus();
      }}>Finish conversation recovery</button>
      <details><summary>Request and receipt details</summary><pre>{JSON.stringify({ request: pending.request, receipt: pending.receipt }, null, 2)}</pre></details>
    </section>}
  </section>;
}
