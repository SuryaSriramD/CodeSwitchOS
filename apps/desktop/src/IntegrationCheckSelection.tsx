import { useEffect, useRef, useState } from "react";
import type { IntegrationCheckSelectionApi, IntegrationCandidateReceipt, IntegrationCheckSelectionContext,
  IntegrationCheckSelectionReceipt, IntegrationCheckSelectionOperation, IntegrationCheckSelectionReadView,
  IntegrationCheckSelectionReadRequest, SelectIntegrationChecks, RequiredIntegrationCheckDefinition } from "@codeswitchos/shared";
import { checkSelectionRequest, newerSelectionStatus, sameCheckSelection, validateCheckSelectionLookup,
  validateCheckSelectionOperation, validateCheckSelectionRead } from "./integration-check-selection-validation";

type Api = IntegrationCheckSelectionApi & { transport: "native" | "browser-preview" };
type Lane = { primary: boolean; retry: boolean; epoch: number };
const lane = (): Lane => ({ primary: false, retry: false, epoch: 0 });
const retireLane = (l: Lane) => { l.primary = false; l.retry = false; l.epoch += 1; };
type Pending = { request: SelectIntegrationChecks; definitions: RequiredIntegrationCheckDefinition[]; view: IntegrationCheckSelectionOperation | null;
  receipt: IntegrationCheckSelectionReceipt | null; absent: boolean; awaiting: boolean; action: number; minimumRevision: number; recovery: Lane; error: boolean };
type Read = { unseen: boolean; request: IntegrationCheckSelectionReadRequest; view: IntegrationCheckSelectionReadView | null; awaiting: boolean; action: number; recovery: Lane; error: boolean };
type Owner = { pending: Pending | null; read: Read | null; context: { readId: string; value: IntegrationCheckSelectionContext } | null;
  last: IntegrationCheckSelectionReceipt | null; eligibility: IntegrationCheckSelectionReceipt | null; listeners: Set<() => void> };
const owners = new WeakMap<Api, Owner>();
function ownerFor(api: Api): Owner {
  let o = owners.get(api); if (!o) { o = { pending: null, read: null, context: null, last: null, eligibility: null, listeners: new Set() }; owners.set(api, o); } return o;
}
const notify = (o: Owner) => { for (const f of o.listeners) f(); };
const unavailable = "The reply could not be verified. Recover this same request to find its saved result.";
const readProject = (r: Read): string => r.request.kind === "context" ? r.request.request.candidateRequest.selection.expectedProjectId : r.request.request.binding.projectId;
const mutationLive = (p: Pending | null) => Boolean(p && (p.awaiting || !p.view || p.view.inFlight || p.view.revision < p.minimumRevision));
const readLive = (r: Read | null) => Boolean(r && (r.awaiting || !r.view || r.view.inFlight));

export function IntegrationCheckSelection({ api, projectId, projectRevision, candidates, creationRetained }: {
  api: Api; projectId: string | null; projectRevision: number; candidates: IntegrationCandidateReceipt[]; creationRetained: boolean;
}) {
  const owner = ownerFor(api), [, render] = useState(0), heading = useRef<HTMLHeadingElement>(null);
  const [chosenCandidate, setChosenCandidate] = useState(""), [chosenChecks, setChosenChecks] = useState<string[]>([]), [draftRead, setDraftRead] = useState<string | null>(null);
  const scope = `${projectId}:${projectRevision}`;
  useEffect(() => { const update = () => render(v => v + 1); owner.listeners.add(update); return () => { owner.listeners.delete(update); }; }, [owner]);
  useEffect(() => { setChosenCandidate(""); setChosenChecks([]); setDraftRead(null); }, [api, scope]);
  const native = api.transport === "native", pending = owner.pending, read = owner.read;
  const candidate = candidates.find(c => c.record.candidateId === chosenCandidate && c.record.request.selection.expectedProjectId === projectId && c.record.outcome === "clean") ?? null;
  const context = owner.context?.value ?? null;
  const freshDraft = Boolean(context && owner.context?.readId === draftRead && context.candidate.record.candidateId === chosenCandidate
    && context.catalog.projectId === projectId && context.catalog.projectRevision === projectRevision && context.scope);
  const available = context?.catalog.checks.filter(c => c.status === "approved" && c.approval && c.version.definition.target === "integration") ?? [];
  const blocked = creationRetained || mutationLive(pending) || readLive(read);

  function acceptReceipt(p: Pending, receipt: IntegrationCheckSelectionReceipt) {
    if (!sameCheckSelection(receipt.record.definitions, p.definitions)
      || (p.receipt && (!sameCheckSelection(p.receipt.record, receipt.record) || !sameCheckSelection(p.receipt.binding, receipt.binding)))) throw new Error(unavailable);
  }
  function acceptOperation(p: Pending, raw: unknown): boolean {
    const next = validateCheckSelectionOperation(raw, p.request);
    if (owner.pending !== p || next.revision < p.minimumRevision || (p.view && next.revision < p.view.revision)) return false;
    if (p.view?.phase === "saved" && next.phase !== "saved") throw new Error(unavailable);
    if (next.receipt) acceptReceipt(p, next.receipt);
    const newer = newerSelectionStatus(p.view, next);
    if (!newer) { p.error = false; return true; }
    p.view = next; p.receipt = next.receipt ?? p.receipt; p.error = false; p.absent = false;
    if (p.receipt) owner.last = p.receipt;
    if (!next.inFlight) { p.awaiting = false; p.action += 1; retireLane(p.recovery); }
    return true;
  }
  async function submit(p: Pending) {
    if (!native || owner.pending !== p || p.awaiting || p.view?.inFlight || creationRetained || readLive(owner.read)) return;
    const action = ++p.action; p.minimumRevision = p.view ? p.view.revision + 1 : 0; p.awaiting = true; p.absent = false; p.error = false; owner.eligibility = null; retireLane(p.recovery); notify(owner);
    try { const result = await api.selectRequiredIntegrationChecks(p.request); if (owner.pending === p && action === p.action) acceptOperation(p, result); }
    catch { if (owner.pending === p && action === p.action) p.error = true; }
    finally { if (owner.pending === p && action === p.action) p.awaiting = false; notify(owner); }
  }
  function save() {
    if (!native || !freshDraft || !context?.scope || owner.pending || blocked || chosenChecks.length < 1 || chosenChecks.length > 32) return;
    const selected = chosenChecks.map(id => available.find(c => c.checkId === id)); if (selected.some(c => !c?.approval)) return;
    const request = checkSelectionRequest({ commandId: crypto.randomUUID(), selection: context.scope.selection,
      expectedProjectRevision: context.scope.expectedProjectRevision, expectedTeamRevision: context.scope.expectedTeamRevision,
      candidateId: context.candidate.record.candidateId, expectedCandidateRevision: 1, expectedMergeDigest: context.candidate.record.mergeDigest,
      expectedSelectionRevision: context.current?.record.revision ?? 0,
      checks: selected.map(c => ({ checkId: c!.checkId, catalogRevision: context.catalog.catalogRevision, definitionRevision: c!.version.revision, definitionHash: c!.version.hash, authorizationGeneration: c!.authorizationGeneration })) });
    const p: Pending = { request, definitions: selected.map(c => ({ definition: c!.version.definition, proposedBy: c!.version.proposedBy, proposalSource: c!.version.source, approvedBy: c!.approval!.approvedBy, approvalSource: c!.approval!.source })), view: null, receipt: null, absent: false, awaiting: false, action: 0, minimumRevision: 0, recovery: lane(), error: false };
    owner.pending = p; setDraftRead(null); void submit(p);
  }
  async function recoverSave() {
    const p = owner.pending; if (!native || !p) return;
    const l = p.recovery, slot = !l.primary ? "primary" : !l.retry ? "retry" : null; if (!slot) return;
    l[slot] = true; const epoch = l.epoch; notify(owner);
    try {
      const raw = await api.getIntegrationCheckSelectionLookup(p.request);
      if (owner.pending !== p || epoch !== l.epoch) return;
      const result = validateCheckSelectionLookup(raw, p.request);
      if (result.operation) {
        const view = { request: p.request, ...result.operation, receipt: result.receipt, executionAvailable: false as const };
        // In-flight lookup contains no receipt; an authenticated current ACK
        // never proves that the actual original callback has ended.
        const accepted = acceptOperation(p, view);
        if (accepted && result.attempt === "terminal" && result.receipt === null) p.absent = true;
      } else if (result.receipt) {
        if (p.view?.inFlight || p.awaiting) throw new Error(unavailable);
        acceptReceipt(p, result.receipt); p.receipt = result.receipt; owner.last = result.receipt; p.error = false;
      } else { p.error = false; if (!p.awaiting && !p.view) p.absent = true; }
    } catch { if (owner.pending === p && epoch === l.epoch) p.error = true; }
    finally { if (owner.pending === p && epoch === l.epoch) l[slot] = false; notify(owner); }
  }
  function finishPending() {
    const p = owner.pending;
    if (!p || mutationLive(p) || p.recovery.primary || p.recovery.retry || (!p.receipt && !p.absent)) return;
    heading.current?.focus(); owner.pending = null; notify(owner);
  }
  async function acceptRead(r: Read, raw: unknown, valid: () => boolean) {
    const next = await validateCheckSelectionRead(raw, r.request);
    if (!valid() || owner.read !== r || !newerSelectionStatus(r.view, next)) return;
    r.view = next; r.error = false;
    if (!next.inFlight) { r.awaiting = false; r.action += 1; retireLane(r.recovery); }
    if (next.result?.kind === "context") {
      owner.context = { readId: r.request.request.readId, value: next.result.context };
      owner.eligibility = null;
    } else if (next.result?.kind === "eligibility") owner.eligibility = next.result.receipt;
  }
  async function dispatchRead(r: Read) {
    if (!native || owner.read !== r || r.awaiting || r.view?.inFlight) return;
    r.awaiting = true; r.unseen = false; r.error = false;
    const action = ++r.action, request = r.request; retireLane(r.recovery); notify(owner);
    try {
      const raw = request.kind === "context" ? await api.readIntegrationCheckSelectionContext(request.request) : await api.inspectIntegrationCheckSelection(request.request);
      await acceptRead(r, raw, () => owner.read === r && r.action === action);
    } catch { if (owner.read === r && r.action === action) r.error = true; }
    finally { if (owner.read === r && r.action === action) r.awaiting = false; notify(owner); }
  }
  async function beginRead(request: IntegrationCheckSelectionReadRequest) {
    if (!native || blocked) return;
    const r: Read = { request, view: null, awaiting: false, action: 0, recovery: lane(), error: false, unseen: false };
    owner.read = r; owner.eligibility = null; await dispatchRead(r);
  }
  function loadContext() {
    if (!candidate || blocked || !native || owner.pending) return;
    const readId = crypto.randomUUID(); setChosenChecks([]); setDraftRead(readId);
    void beginRead({ kind: "context", request: { readId, candidateRequest: candidate.record.request, candidateId: candidate.record.candidateId, expectedCandidateRevision: 1, expectedMergeDigest: candidate.record.mergeDigest, expectedProjectRevision: projectRevision } });
  }
  async function recoverRead() {
    const r = owner.read; if (!native || !r) return; const l = r.recovery, slot = !l.primary ? "primary" : !l.retry ? "retry" : null; if (!slot) return;
    const epoch = l.epoch; l[slot] = true; notify(owner);
    try {
      const raw = await api.getIntegrationCheckSelectionReadStatus(r.request);
      if (raw !== null) await acceptRead(r, raw, () => owner.read === r && l.epoch === epoch);
      else if (owner.read === r && l.epoch === epoch) r.unseen = true;
      // A missing status is not proof a queued original call ended.
    } catch { if (owner.read === r && l.epoch === epoch) r.error = true; }
    finally { if (owner.read === r && l.epoch === epoch) l[slot] = false; notify(owner); }
  }
  function move(index: number, offset: number) { if (!freshDraft || owner.pending || blocked || index + offset < 0 || index + offset >= chosenChecks.length) return; setChosenChecks(old => { const next = [...old]; [next[index], next[index + offset]] = [next[index + offset], next[index]]; return next; }); }
  const shownSaved = pending?.receipt ?? owner.last ?? context?.current ?? null;
  const inspect = (receipt: IntegrationCheckSelectionReceipt) => {
    if (!native || blocked || receipt.binding.projectId !== projectId) return;
    void beginRead({ kind: "eligibility", request: { readId: crypto.randomUUID(), binding: receipt.binding } });
  };
  const terminalPending = Boolean(pending && !mutationLive(pending) && (pending.receipt || pending.absent));
  const eligibilityCurrent = shownSaved && owner.eligibility && sameCheckSelection(shownSaved.binding, owner.eligibility.binding);
  return <section aria-label="Required integration checks" className="candidate-inspection">
    <h3 ref={heading} tabIndex={-1}>Required integration checks</h3>
    <p>Choose the full ordered list for one saved candidate. Saving a choice does not run checks or approve Apply. Local check execution is unavailable here.</p>
    {!native ? <p>Required-check selection is unavailable in browser preview.</p> : <>
      <label>Candidate for required checks<select aria-label="Candidate for required checks" value={chosenCandidate} disabled={blocked || !!pending} onChange={e => { setChosenCandidate(e.target.value); setChosenChecks([]); setDraftRead(null); owner.eligibility = null; notify(owner); }}>
        <option value="">Choose an exact clean candidate</option>
        {candidates.filter(c => c.record.outcome === "clean" && c.record.request.selection.expectedProjectId === projectId).map(c => <option key={c.record.candidateId} value={c.record.candidateId}>{c.record.candidateId} · {c.record.mergeDigest.slice(0, 12)}</option>)}
      </select></label>
      <button disabled={!candidate || blocked || !!pending} onClick={loadContext}>Load current check choices</button>
      {context && <section aria-label="Loaded required-check context"><details><summary>Loaded choice details</summary><p>Original project <code>{context.catalog.projectId}</code> · candidate <code>{context.candidate.record.candidateId}</code>.</p></details>
        <p>Choices can change after loading. Saving rechecks the selected choices.</p><details><summary>Loaded revisions</summary><p>Catalog revision {context.catalog.catalogRevision}; saved required-list revision {context.current?.record.revision ?? 0}.</p></details>
        {context.current && <details><summary>Latest saved required order in this sample</summary><Saved receipt={context.current} /></details>}
        {!freshDraft && <p>Load choices explicitly for the currently selected candidate before editing a new order.</p>}
        {freshDraft && <><details><summary>Project and team revisions</summary><p>Team selection revision {context.scope?.selection.expectedSelectionRevision}; team revision {context.scope?.expectedTeamRevision}; project revision {context.scope?.expectedProjectRevision}.</p></details>
          {available.length === 0 && <p>No approved Integration definitions are available. Use Project checks to create and approve exact definitions, then load choices again.</p>}
          <ul>{available.map(c => <li key={c.checkId}><button disabled={blocked || !!pending || chosenChecks.includes(c.checkId) || chosenChecks.length >= 32} onClick={() => setChosenChecks(old => [...old, c.checkId])}>Add {c.version.definition.title}</button>
            <details><summary>Approved definition {c.version.definition.title}</summary><p>Definition {c.version.revision} · authorization {c.authorizationGeneration} · <code>{c.version.hash}</code></p><pre>{JSON.stringify(c, null, 2)}</pre></details></li>)}</ul>
          <h4>Required order ({chosenChecks.length}/32)</h4>
          <ol>{chosenChecks.map((id, index) => <li key={id}>{available.find(c => c.checkId === id)?.version.definition.title ?? id}
            <button aria-label={`Move check ${index + 1} up`} disabled={blocked || !!pending || index === 0} onClick={() => move(index, -1)}>Move up</button>
            <button aria-label={`Move check ${index + 1} down`} disabled={blocked || !!pending || index === chosenChecks.length - 1} onClick={() => move(index, 1)}>Move down</button>
            <button aria-label={`Remove check ${index + 1}`} disabled={blocked || !!pending} onClick={() => setChosenChecks(old => old.filter(x => x !== id))}>Remove</button></li>)}</ol>
          <button disabled={blocked || !!pending || chosenChecks.length === 0} onClick={save}>Save required check order</button>
        </>}
      </section>}
      {pending && <article aria-label="Original required-check request"><h4>Original required-check request</h4>
        {pending.request.selection.expectedProjectId !== projectId && <p>This request belongs to another project.</p>}
        <p>{pending.receipt ? "Required order saved. Saving this choice does not run checks." : pending.view?.phase === "unconfirmed" ? "The save result is unknown. Recover this same request to check whether it was saved." : "The save result is pending. Recovering it does not repeat the save."}</p>
        {pending.error && <p role="alert">{unavailable}</p>}
        <details><summary>Original exact order and request</summary><pre>{JSON.stringify({ request: pending.request, definitions: pending.definitions }, null, 2)}</pre></details>
        <button disabled={pending.recovery.primary && pending.recovery.retry} onClick={() => void recoverSave()}>{pending.recovery.primary ? "Retry original receipt lookup" : "Recover original required-check receipt"}</button>
        <button disabled={pending.awaiting || pending.view?.inFlight || readLive(read) || !(pending.view?.retryAvailable || (!pending.view && (pending.absent || !!pending.receipt))) || creationRetained} onClick={() => void submit(pending)}>Retry exact required-check request</button>
        {pending.absent && <p>This lookup did not find a saved result. The original request may still be pending. Retry only this same request.</p>}
        <button disabled={!terminalPending || pending.recovery.primary || pending.recovery.retry} onClick={finishPending}>Finish original required-check request</button>
      </article>}
      {read && <article aria-label="Original required-check read">{readProject(read) !== projectId && <p>This read belongs to another project.</p>}<details><summary>Original read details</summary><p>Original {read.request.kind} read <code>{read.request.request.readId}</code> · project <code>{readProject(read)}</code>.</p></details>
        <p>{read.view?.phase === "complete" ? "The previous read is complete. Choices may have changed since it was read." : read.view?.phase === "retired" ? "The previous read finished, but its cached details expired. Previously received history is retained. Load again explicitly for a fresh view." : read.view?.phase === "unavailable" ? "Current data or eligibility could not be confirmed. Saved history remains separate." : "Original read outcome is pending."}</p>
        {read.error && <p role="alert">{unavailable}</p>}
        <button disabled={read.recovery.primary && read.recovery.retry} onClick={() => void recoverRead()}>{read.recovery.primary ? "Retry original selection status" : "Recover original selection read"}</button>
        {read.unseen && !read.view && <button disabled={read.awaiting || read.recovery.primary || read.recovery.retry} onClick={() => void dispatchRead(read)}>Retry exact original selection read</button>}
      </article>}
      {shownSaved && <article aria-label="Saved required check order"><Saved receipt={shownSaved} />
        {context?.current && !sameCheckSelection(context.current.binding, shownSaved.binding) && <p>This original receipt differs from the latest saved choice in the loaded context. Its historical order is unchanged.</p>}
        <button disabled={blocked || shownSaved.binding.projectId !== projectId} onClick={() => inspect(shownSaved)}>Check current eligibility</button>
        {eligibilityCurrent && <p>The selected choices matched the current inputs when checked. Check execution remains unavailable here; this does not approve Apply.</p>}
      </article>}
      <p role="status" aria-live="polite">{pending?.receipt ? "Required order saved." : pending ? "Original required-check request retained." : read?.view?.phase === "complete" ? "Original check-selection read complete." : "Choose checks explicitly."}</p>
    </>}
  </section>;
}
function Saved({ receipt }: { receipt: IntegrationCheckSelectionReceipt }) {
  return <><h4>Saved required order</h4><details><summary>Saved choice details</summary><p>Revision {receipt.record.revision} · project <code>{receipt.binding.projectId}</code> · candidate <code>{receipt.binding.candidateId}</code> · command <code>{receipt.binding.commandId}</code>.</p><p>Source digest <code>{receipt.binding.digest}</code>. Saved User choice only.</p></details>
    <ol>{receipt.record.definitions.map((d, i) => <li key={receipt.record.request.checks[i].checkId}>{d.definition.title}<details><summary>Required check {i + 1} exact definition</summary><pre>{JSON.stringify({ pin: receipt.record.request.checks[i], ...d }, null, 2)}</pre></details></li>)}</ol>
    </>;
}
