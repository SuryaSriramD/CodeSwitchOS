import { useEffect, useMemo, useRef, useState } from "react";
import type { ProjectCheckMutationRequest, CheckCatalogItem, CheckDefinition, CoordinatorApi, ProjectCheckCatalogView, ProjectCheckHistoryPage, ProjectCheckOperation, ProjectCheckReceipt } from "@codeswitchos/shared";
import { validateCheckCatalog, validateCheckDefinition, validateCheckHistory, validateCheckReceipt } from "./project-check-validation";
import "./ProjectChecks.css";

type Api = Pick<CoordinatorApi, "transport" | "getProjectCheckCatalog" | "changeProjectCheckCatalog" | "getProjectCheckReceipt" | "getProjectCheckHistory">;
type Pending = { request: ProjectCheckMutationRequest; projectName: string; previousGeneration: number };
type Owner = { pending: Pending | null; running: boolean; absent: boolean; epoch: number; error: boolean;
  last: { receipt: ProjectCheckReceipt; projectName: string } | null;
  retired: { commandId: string; projectId: string; projectName: string; operation: ProjectCheckOperation["kind"] } | null;
  listeners: Set<() => void> };
const owners = new WeakMap<Api, Owner>();
function ownerFor(api: Api): Owner {
  let value = owners.get(api);
  if (!value) { value = { pending: null, running: false, absent: false, epoch: 0, error: false, last: null, retired: null, listeners: new Set() }; owners.set(api, value); }
  return value;
}
const notify = (owner: Owner) => { for (const listener of owner.listeners) listener(); };
const emptyDefinition = (): CheckDefinition => ({ title: "", purpose: "", kind: "test", program: "", args: [], relativeCwd: ".",
  timeoutMs: 60_000, target: "worker", requiredEnvironmentNames: [], network: "denied" });

/** Definition metadata and User approval only. No execution API is available. */
export function ProjectChecks({ api, projectId, projectRevision, projectName }: {
  api: Api; projectId: string | null; projectRevision: number; projectName: string;
}) {
  const owner = ownerFor(api);
  const scope = useMemo(() => ({ api, projectId, projectRevision, active: true }), [api, projectId, projectRevision]);
  const current = useRef(scope); current.current = scope;
  const readSerial = useRef(0); const historySerial = useRef(0); const reading = useRef(false);
  // Irreversible history facts for this project scope: at most 32 checks, each
  // with at most 64 revoked versions and one latest-version lower bound.
  const historyFacts = useRef(new Map<string, { revoked: Set<number>; minimumHead: number }>());
  const [catalog, setCatalog] = useState<{ scope: typeof scope; view: ProjectCheckCatalogView; epoch: number } | null>(null);
  const [loading, setLoading] = useState(false); const [failed, setFailed] = useState(false);
  const [selected, setSelected] = useState(""); const [reviewed, setReviewed] = useState(false);
  const [editing, setEditing] = useState<{ checkId: string; expectedDefinitionRevision: number; definition: CheckDefinition } | null>(null);
  const [history, setHistory] = useState<{ scope: typeof scope; checkId: string; pinned: CheckCatalogItem; page: ProjectCheckHistoryPage } | null>(null);
  const [historyLoading, setHistoryLoading] = useState(false); const [historyFailed, setHistoryFailed] = useState(false);
  const [, rerender] = useState(0);
  const live = (candidate: typeof scope) => candidate.active && current.current === candidate;
  const view = catalog?.scope === scope ? catalog.view : null;
  const fresh = Boolean(view && catalog?.epoch === owner.epoch && !failed && !loading);
  const selectedItem = view?.checks.find(c => c.checkId === selected) ?? null;
  const native = api.transport === "native";
  const canChange = native && Boolean(projectId) && fresh && !owner.pending && !owner.running;
  const shownHistory = history?.scope === scope && history.checkId === selected ? history : null;
  useEffect(() => {
    scope.active = true; setCatalog(null); setLoading(false); setFailed(false); reading.current = false; historyFacts.current = new Map();
    setSelected(""); setReviewed(false); setEditing(null); setHistory(null); setHistoryLoading(false); setHistoryFailed(false);
    const changed = () => {
      if (!live(scope)) return;
      ++readSerial.current; ++historySerial.current; reading.current = false;
      setLoading(false); setHistoryLoading(false); setReviewed(false); rerender(n => n + 1);
    };
    owner.listeners.add(changed);
    return () => { scope.active = false; ++readSerial.current; ++historySerial.current; owner.listeners.delete(changed); };
  }, [scope, owner]);

  async function refresh() {
    if (!native || !projectId || reading.current || owner.running) return;
    const captured = scope; const ticket = ++readSerial.current; const epoch = owner.epoch;
    reading.current = true; setLoading(true); setFailed(false); setReviewed(false);
    try {
      const raw = await api.getProjectCheckCatalog({ expectedProjectId: projectId, expectedProjectRevision: projectRevision });
      if (!live(captured) || ticket !== readSerial.current || epoch !== owner.epoch) return;
      const next = validateCheckCatalog(raw, projectId, projectRevision, view);
      for (const [checkId, known] of historyFacts.current) {
        const head = next.checks.find(c => c.checkId === checkId);
        if (!head || head.version.revision < known.minimumHead || (known.revoked.has(head.version.revision) && head.status !== "revoked")) throw new Error("Stale check history");
      }
      setCatalog({ scope: captured, view: next, epoch });
      setSelected(old => next.checks.some(c => c.checkId === old) ? old
        : owner.last?.receipt.projectId === projectId && next.checks.some(c => c.checkId === owner.last!.receipt.checkId) ? owner.last!.receipt.checkId : next.checks[0]?.checkId ?? "");
    } catch { if (live(captured) && ticket === readSerial.current) setFailed(true); }
    finally { if (live(captured) && ticket === readSerial.current) { reading.current = false; setLoading(false); } }
  }
  function accept(raw: ProjectCheckReceipt, pending: Pending) {
    const receipt = validateCheckReceipt(raw, pending.request, pending.previousGeneration);
    if (owner.pending !== pending) return;
    owner.last = { receipt, projectName: pending.projectName }; owner.pending = null; owner.absent = false; owner.error = false; owner.epoch += 1;
  }
  async function submit(pending: Pending) {
    if (!native || owner.running || (owner.pending && owner.pending !== pending)) return;
    owner.pending = pending; owner.running = true; owner.absent = false; owner.error = false; owner.epoch += 1;
    setEditing(null); notify(owner);
    try { accept(await api.changeProjectCheckCatalog(pending.request), pending); }
    catch { if (owner.pending === pending) owner.error = true; }
    finally { owner.running = false; notify(owner); }
  }
  function begin(operation: ProjectCheckOperation) {
    if (!live(scope) || !canChange || catalog?.epoch !== owner.epoch || !view || !projectId) return;
    const previousGeneration = view.checks.find(c => c.checkId === operation.checkId)?.authorizationGeneration ?? 0;
    void submit({ request: { commandId: crypto.randomUUID(), expectedProjectId: projectId, expectedProjectRevision: projectRevision,
      expectedCatalogRevision: view.catalogRevision, operation }, projectName: projectName.slice(0, 256), previousGeneration });
  }
  async function reconcile() {
    const pending = owner.pending;
    if (!native || !pending || owner.running) return;
    owner.running = true; owner.absent = false; owner.error = false; notify(owner);
    try {
      const receipt = await api.getProjectCheckReceipt({ projectId: pending.request.expectedProjectId, commandId: pending.request.commandId });
      if (owner.pending !== pending) return;
      if (receipt === null) owner.absent = true; else accept(receipt, pending);
    } catch { if (owner.pending === pending) owner.error = true; }
    finally { owner.running = false; notify(owner); }
  }
  function retire() {
    const p = owner.pending;
    if (!native || !p || owner.running || !owner.absent) return;
    owner.retired = { commandId: p.request.commandId, projectId: p.request.expectedProjectId, projectName: p.projectName, operation: p.request.operation.kind };
    owner.pending = null; owner.absent = false; owner.error = false; owner.epoch += 1; notify(owner);
  }
  async function readHistory(next = false) {
    if (!native || !projectId || !selectedItem || historyLoading || owner.running) return;
    const pinned = next ? shownHistory?.pinned : selectedItem;
    if (!pinned) return;
    const before = next ? shownHistory?.page.nextBeforeRevision : pinned.version.revision + 1;
    if (before == null) return;
    const captured = scope; const ticket = ++historySerial.current;
    setHistoryLoading(true); setHistoryFailed(false);
    const request = { projectId, checkId: pinned.checkId, beforeRevision: before, limit: 16 };
    try {
      const raw = await api.getProjectCheckHistory(request);
      if (!live(captured) || ticket !== historySerial.current) return;
      const page = validateCheckHistory(raw, request, pinned);
      const oldFacts = historyFacts.current.get(pinned.checkId);
      const known = { revoked: new Set(oldFacts?.revoked ?? []), minimumHead: oldFacts?.minimumHead ?? pinned.version.revision };
      for (const entry of page.items) {
        if (known.revoked.has(entry.version.revision) && !entry.revoked) throw new Error("Revocation cannot regress");
        if (entry.revoked) known.revoked.add(entry.version.revision);
        if (entry.version.revision === pinned.version.revision && !entry.current) known.minimumHead = Math.max(known.minimumHead, pinned.version.revision + 1);
      }
      if (known.revoked.size > 64 || known.minimumHead > 64 || (!oldFacts && historyFacts.current.size >= 32)) throw new Error("History bounds exceeded");
      historyFacts.current.set(pinned.checkId, known);
      setHistory({ scope: captured, checkId: pinned.checkId, pinned, page });
      const head = page.items.find(i => i.version.revision === pinned.version.revision);
      if (head && (!head.current || (head.revoked && pinned.status !== "revoked"))) {
        // A catalog response begun before this newer fact cannot restore old
        // controls. Notify the shared owner to invalidate all active read tickets.
        owner.epoch += 1; notify(owner);
      }
    } catch { if (live(captured) && ticket === historySerial.current) setHistoryFailed(true); }
    finally { if (live(captured) && ticket === historySerial.current) setHistoryLoading(false); }
  }
  function choose(checkId: string) {
    ++historySerial.current; setHistoryLoading(false); setHistoryFailed(false); setSelected(checkId); setReviewed(false); setEditing(null); setHistory(null);
  }
  const pending = owner.pending;
  const retryCurrent = Boolean(pending && fresh && view && pending.request.expectedProjectId === projectId
    && pending.request.expectedProjectRevision === projectRevision && pending.request.expectedCatalogRevision === view.catalogRevision);
  function retry() {
    if (!live(scope) || !pending || owner.pending !== pending || !owner.absent || !retryCurrent) return;
    void submit(pending);
  }
  let draft: CheckDefinition | null = null;
  try { if (editing) draft = validateCheckDefinition(editing.definition); } catch { /* Form remains editable until all bounds hold. */ }

  return <section className="project-checks panel" aria-label="Project-approved checks">
    <header className="panel-heading"><div><span className="mini-label">PROJECT DEFINITIONS · NO EXECUTION</span><h2>Project checks</h2></div>
      <button className="button secondary" disabled={!native || !projectId || loading || owner.running} onClick={() => void refresh()}>{loading ? "Reading checks…" : "Refresh check catalog"}</button></header>
    <p>Save command definitions and approve exact versions for {projectId ? projectName : "a selected project"}. Approval does not run a check or validate any output.</p>
    {!native ? <p>Project check approval is unavailable in browser preview.</p> : <>
      {!projectId && <p>Open a local project to manage its check definitions.</p>}
      {failed && <p role="alert">The current check catalog could not be verified. Previously saved facts are retained. Refresh before changing approval.</p>}
      {owner.error && <p role="alert">The check request outcome could not be verified. Its original request is retained; check the saved outcome before retrying.</p>}
      {pending && <section className="check-pending" aria-label="Pending check request">
        <h3>Unconfirmed {pending.request.operation.kind} request · {pending.projectName}</h3>
        <p>Original project <code>{pending.request.expectedProjectId}</code> · command <code>{pending.request.commandId}</code>.</p>
        <p>Checking the original receipt does not switch projects or restore approval.</p>
        <button className="button secondary" disabled={owner.running} onClick={() => void reconcile()}>Check saved check outcome</button>
        {owner.absent && <><p>No receipt was found for this exact request. This does not undo or cancel the request.</p>
          <button className="button secondary" disabled={owner.running || !retryCurrent} onClick={retry}>Retry exact check request</button>
          <button className="button secondary" disabled={owner.running} onClick={retire}>Retire local check retry</button>
          {!retryCurrent && <p>Retry requires the original project selection and catalog revision. Refresh that project or retire this local retry.</p>}
        </>}
      </section>}
      {owner.running && <p role="status">Reading or saving the original check request…</p>}
      {owner.last && <section aria-label="Saved check receipt"><h3>Saved request outcome · {owner.last.projectName}</h3>
        <p>{owner.last.receipt.operation} recorded at catalog revision {owner.last.receipt.catalogRevision}; definition revision {owner.last.receipt.definitionRevision}.</p>
        <p>Command <code>{owner.last.receipt.commandId}</code> · project <code>{owner.last.receipt.projectId}</code>.</p>
        <p>This historical receipt does not establish current approval. Refresh the current catalog.</p>
      </section>}
      {owner.retired && <details><summary>Last unresolved local retry retired · {owner.retired.projectName}</summary>
        <p>{owner.retired.operation} · project <code>{owner.retired.projectId}</code> · command <code>{owner.retired.commandId}</code>. Its final outcome remains unconfirmed here.</p>
      </details>}
      {projectId && !view && !loading && <p>Refresh the catalog to review saved definitions.</p>}
      {view && <>
        <p>Catalog revision {view.catalogRevision} · {view.checks.length} of 32 definitions. {!fresh && "Showing previously verified facts; refresh before editing or approving."}</p>
        <button className="button secondary" disabled={!canChange || view.checks.length >= 32 || Boolean(editing)} onClick={() => { setReviewed(false); setEditing({ checkId: crypto.randomUUID(), expectedDefinitionRevision: 0, definition: emptyDefinition() }); }}>New check definition</button>
        {view.checks.length === 0 ? <p>No check definitions saved.</p> : <label>Saved check<select aria-label="Saved check" value={selected} onChange={event => choose(event.target.value)} disabled={Boolean(editing)}>
          {view.checks.map(c => <option key={c.checkId} value={c.checkId}>{c.version.definition.title} · {c.status} · v{c.version.revision}</option>)}
        </select></label>}
        {selectedItem && !editing && <section className="check-review" aria-label="Exact check definition review">
          <h3>{selectedItem.version.definition.title} · {selectedItem.status}</h3>
          <p>Definition revision {selectedItem.version.revision} · authorization generation {selectedItem.authorizationGeneration}.</p>
          <p>Definition hash <code>{selectedItem.version.hash}</code></p>
          <DefinitionReview definition={selectedItem.version.definition} />
          <details><summary>Definition provenance</summary><p>Check <code>{selectedItem.checkId}</code></p>
            <p>Proposed by User · core <code>{selectedItem.version.proposedBy.coreInstance}</code> · generation {selectedItem.version.proposedBy.coreGeneration}.</p>
            <p>Command <code>{selectedItem.version.source.commandId}</code> · event <code>{selectedItem.version.source.eventId}</code> · sequence {selectedItem.version.source.eventSequence}.</p>
            {selectedItem.approval && <p>Approved revision {selectedItem.approval.definitionRevision} by User; event <code>{selectedItem.approval.source.eventId}</code> · sequence {selectedItem.approval.source.eventSequence}.</p>}
          </details>
          {selectedItem.status === "revoked" ? <p>This version is permanently revoked. Save a new draft version before seeking approval.</p>
            : selectedItem.status === "approved" ? <p>This exact definition is approved. No check has been run by this catalog.</p>
            : <><label className="check-ack"><input type="checkbox" checked={reviewed} disabled={!canChange} onChange={event => setReviewed(event.target.checked)} />I reviewed this saved revision, its complete definition and hash.</label>
              <button className="button primary" disabled={!canChange || !reviewed} onClick={() => begin({ kind: "approve", checkId: selectedItem.checkId, definitionRevision: selectedItem.version.revision, definitionHash: selectedItem.version.hash })}>Approve exact check version</button></>}
          <div className="check-actions">
            <button className="button secondary" disabled={!canChange || selectedItem.version.revision >= 64} onClick={() => { setReviewed(false); setEditing({ checkId: selectedItem.checkId, expectedDefinitionRevision: selectedItem.version.revision, definition: structuredClone(selectedItem.version.definition) }); }}>Edit as new draft</button>
            {selectedItem.status === "approved" && <button className="button secondary" disabled={!canChange} onClick={() => begin({ kind: "disable", checkId: selectedItem.checkId, definitionRevision: selectedItem.version.revision, definitionHash: selectedItem.version.hash })}>Disable check approval</button>}
            {selectedItem.status !== "revoked" && <button className="button secondary" disabled={!canChange} onClick={() => begin({ kind: "revoke", checkId: selectedItem.checkId, definitionRevision: selectedItem.version.revision, definitionHash: selectedItem.version.hash })}>Revoke this version permanently</button>}
          </div>
          <p>Disable removes current approval and permits later reapproval. Revoke permanently blocks approval of this version.</p>
          <button className="button secondary" disabled={historyLoading || owner.running} onClick={() => void readHistory()}>Read definition history</button>
        </section>}
        {editing && <form className="check-editor" onSubmit={event => { event.preventDefault(); if (draft) begin({ kind: "propose", checkId: editing.checkId, expectedDefinitionRevision: editing.expectedDefinitionRevision, definition: draft }); }}>
          <h3>{editing.expectedDefinitionRevision ? "Edit check as a new draft" : "New check definition"}</h3>
          <p>Saving a new draft withdraws existing approval. Review and explicitly approve the new saved revision afterward.</p>
          <DefinitionEditor definition={editing.definition} disabled={!canChange} onChange={definition => setEditing({ ...editing, definition })} />
          {!draft && <p>Complete the required fields within the displayed limits. Control characters and environment values are not accepted.</p>}
          <button className="button primary" disabled={!canChange || !draft}>Save check draft</button>
          <button type="button" className="button secondary" onClick={() => { setEditing(null); setReviewed(false); }}>Cancel draft editing</button>
        </form>}
      </>}
      {historyFailed && <p role="alert">Definition history could not be verified. The previous history page is retained.</p>}
      {shownHistory && <section aria-label="Saved check definition history"><h3>Definition history · through revision {shownHistory.pinned.version.revision}</h3>
        <p>Historical definitions and revocation facts confer no current approval. One page is retained.</p>
        {shownHistory.page.items.map(entry => <article key={entry.version.revision}>
          <h4>Version {entry.version.revision}{entry.revoked ? " · permanently revoked" : ""}</h4><p><code>{entry.version.hash}</code></p>
          <details><summary>Saved definition and source</summary><DefinitionReview definition={entry.version.definition} />
            <p>Event <code>{entry.version.source.eventId}</code> · sequence {entry.version.source.eventSequence} · catalog revision {entry.version.source.revision}.</p>
          </details></article>)}
        {!shownHistory.page.items.length && <p>No versions on this page.</p>}
        {shownHistory.page.nextBeforeRevision !== null && <button className="button secondary" disabled={historyLoading || owner.running} onClick={() => void readHistory(true)}>Older definition versions</button>}
      </section>}
    </>}
  </section>;
}

function DefinitionReview({ definition: d }: { definition: CheckDefinition }) {
  return <dl className="check-definition account-facts">
    <div><dt>Purpose</dt><dd>{d.purpose || "None specified"}</dd></div><div><dt>Kind / target</dt><dd>{d.kind} / {d.target}</dd></div>
    <div><dt>Program</dt><dd><code>{d.program}</code></dd></div>
    <div><dt>Exact arguments</dt><dd>{d.args.length ? <ol>{d.args.map((arg, index) => <li key={index}><code>{JSON.stringify(arg)}</code></li>)}</ol> : "No arguments"}</dd></div>
    <div><dt>Relative working directory</dt><dd><code>{d.relativeCwd}</code></dd></div>
    <div><dt>Timeout</dt><dd>{d.timeoutMs} ms</dd></div><div><dt>Network</dt><dd>Denied</dd></div>
    <div><dt>Required environment names</dt><dd>{d.requiredEnvironmentNames.length ? d.requiredEnvironmentNames.map(n => <code key={n}>{n} </code>) : "None"}</dd></div>
  </dl>;
}
function DefinitionEditor({ definition: d, disabled, onChange }: { definition: CheckDefinition; disabled: boolean; onChange: (d: CheckDefinition) => void }) {
  const update = <K extends keyof CheckDefinition>(field: K, value: CheckDefinition[K]) => onChange({ ...d, [field]: value });
  return <fieldset disabled={disabled}>
    <label>Title (120 UTF-8 bytes)<input aria-label="Check title" maxLength={120} value={d.title} onChange={e => update("title", e.target.value)} /></label>
    <label>Purpose (2000 UTF-8 bytes)<input aria-label="Check purpose" maxLength={2000} value={d.purpose} onChange={e => update("purpose", e.target.value)} /></label>
    <label>Kind<select aria-label="Check kind" value={d.kind} onChange={e => update("kind", e.target.value as CheckDefinition["kind"])}>{["build", "test", "lint", "custom"].map(k => <option key={k}>{k}</option>)}</select></label>
    <label>Literal program (512 UTF-8 bytes)<input aria-label="Check program" maxLength={512} value={d.program} onChange={e => update("program", e.target.value)} /></label>
    <p>Arguments are separate values; they are never split as shell text. Empty arguments and spaces are preserved.</p>
    {d.args.map((arg, index) => <div className="check-list-input" key={index}><label>Argument {index + 1}<input aria-label={`Check argument ${index + 1}`} maxLength={1024} value={arg} onChange={e => update("args", d.args.map((a, i) => i === index ? e.target.value : a))} /></label>
      <button type="button" className="button secondary" aria-label={`Remove argument ${index + 1}`} onClick={() => update("args", d.args.filter((_, i) => i !== index))}>Remove</button></div>)}
    <button type="button" className="button secondary" disabled={d.args.length >= 64} onClick={() => update("args", [...d.args, ""])}>Add argument</button>
    <label>Relative working directory<input aria-label="Check working directory" maxLength={512} value={d.relativeCwd} onChange={e => update("relativeCwd", e.target.value)} /></label>
    <label>Timeout in milliseconds (1000–3600000)<input type="number" aria-label="Check timeout" min={1000} max={3_600_000} step={1} value={d.timeoutMs} onChange={e => update("timeoutMs", Number(e.target.value))} /></label>
    <label>Target<select aria-label="Check target" value={d.target} onChange={e => update("target", e.target.value as CheckDefinition["target"])}><option value="worker">Worker</option><option value="integration">Integration</option></select></label>
    <p>Network: denied. Required environment names only; do not enter values or secrets.</p>
    {d.requiredEnvironmentNames.map((name, index) => <div className="check-list-input" key={index}><label>Environment name {index + 1}<input aria-label={`Check environment name ${index + 1}`} maxLength={64} value={name} onChange={e => update("requiredEnvironmentNames", d.requiredEnvironmentNames.map((n, i) => i === index ? e.target.value : n))} /></label>
      <button type="button" className="button secondary" aria-label={`Remove environment name ${index + 1}`} onClick={() => update("requiredEnvironmentNames", d.requiredEnvironmentNames.filter((_, i) => i !== index))}>Remove</button></div>)}
    <button type="button" className="button secondary" disabled={d.requiredEnvironmentNames.length >= 32} onClick={() => update("requiredEnvironmentNames", [...d.requiredEnvironmentNames, ""])}>Add environment name</button>
    <p>At most 64 arguments (1024 bytes each), 32 unique uppercase environment names, and 8192 bytes for the saved definition.</p>
  </fieldset>;
}
