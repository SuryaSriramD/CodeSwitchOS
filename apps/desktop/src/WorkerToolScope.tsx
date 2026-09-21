import { useEffect, useId, useRef, useState, useSyncExternalStore } from "react";
import type { WorkerToolScopeReceipt, WorkerToolScopeRules } from "@codeswitchos/shared";
import { validateToolScopeRules } from "./worker-tool-scope-validation";
import { workerToolScopeOwner, type ToolScopeApi, type WorkerToolScopeContextOwner } from "./worker-tool-scope-owner";

function Rules({ rules }: { rules: WorkerToolScopeRules }) {
  return <ul>
    <li>{rules.commands ? `Command requests: at most ${rules.commands.maxCommandBytes} UTF-8 bytes.` : "Command requests are outside this scope."}</li>
    <li>{rules.fileChanges ? `File requests: ${rules.fileChanges.allowed.join(", ")}; at most ${rules.fileChanges.maxFiles} regular files and ${rules.fileChanges.maxTotalDiffBytes} UTF-8 diff bytes.` : "File changes are outside this scope."}</li>
  </ul>;
}
function Receipt({ receipt }: { receipt: WorkerToolScopeReceipt }) {
  const r = receipt.record, identity = r.request.binding.identity;
  return <article aria-label={`Saved tool scope ${r.scopeId} revision ${r.revision}`}>
    <h4>Scope {r.state === "active" ? "saved" : "revoked"} · revision {r.revision}</h4>
    {r.request.operation.kind === "set" && <Rules rules={r.request.operation.rules} />}
    <p>Saved User policy for workspace <code>{r.scopeId}</code>. This receipt does not establish current eligibility.</p>
    <details><summary>Original scope and evidence</summary>
      <p>Project <code>{identity.projectId}</code> · conversation <code>{identity.conversationId}</code>.</p>
      <p>Job <code>{identity.jobId}</code> · assignment <code>{identity.assignmentId}</code>, generation {identity.assignmentGeneration}.</p>
      <p>Command <code>{r.request.commandId}</code> · source event <code>{receipt.source.eventId}</code>, sequence {receipt.source.eventSequence}.</p>
      <p>Receipt digest <code>{receipt.digest}</code>.</p>
    </details>
  </article>;
}

function ScopeForm({ context, onStarted }: { context: WorkerToolScopeContextOwner; onStarted: (button: HTMLElement) => void }) {
  const [commands, setCommands] = useState(false);
  const [files, setFiles] = useState(false);
  const [kinds, setKinds] = useState<string[]>([]);
  const [commandLimit, setCommandLimit] = useState("");
  const [fileLimit, setFileLimit] = useState("");
  const [diffLimit, setDiffLimit] = useState("");
  const [reviewing, setReviewing] = useState(false);
  const id = useId();
  let rules: WorkerToolScopeRules | null = null;
  try {
    rules = validateToolScopeRules({
      commands: commands ? { maxCommandBytes: Number(commandLimit) } : null,
      fileChanges: files ? { allowed: ["add", "update", "delete"].filter(k => kinds.includes(k)), maxFiles: Number(fileLimit), maxTotalDiffBytes: Number(diffLimit) } : null,
    });
  } catch { /* An incomplete form never becomes a mutation request. */ }
  const change = (action: () => void) => { action(); setReviewing(false); };
  return <form aria-label={`Choose tool scope for job ${context.request.jobId}`} onSubmit={event => event.preventDefault()}>
    <p>Choose which requests may be considered for individual approval in this workspace. These limits do not provide native containment or approve an effect.</p>
    <label><input type="checkbox" checked={commands} onChange={e => change(() => setCommands(e.target.checked))} /> Consider command requests for individual review</label>
    {commands && <label htmlFor={`${id}-commands`}>Maximum command bytes (1–32768)
      <input id={`${id}-commands`} type="number" min={1} max={32768} step={1} value={commandLimit} onChange={e => change(() => setCommandLimit(e.target.value))} />
    </label>}
    <label><input type="checkbox" checked={files} onChange={e => change(() => setFiles(e.target.checked))} /> Consider regular-file changes for individual review</label>
    {files && <fieldset><legend>File request limits</legend>
      {(["add", "update", "delete"] as const).map(kind => <label key={kind}><input type="checkbox" checked={kinds.includes(kind)}
        onChange={e => change(() => setKinds(old => e.target.checked ? [...old, kind] : old.filter(k => k !== kind)))} />{kind === "add" ? "Add regular files" : kind === "update" ? "Update regular files" : "Delete regular files"}</label>)}
      <label htmlFor={`${id}-files`}>Maximum files (1–32)<input id={`${id}-files`} type="number" min={1} max={32} step={1} value={fileLimit} onChange={e => change(() => setFileLimit(e.target.value))} /></label>
      <label htmlFor={`${id}-diff`}>Maximum total diff bytes (1–32768)<input id={`${id}-diff`} type="number" min={1} max={32768} step={1} value={diffLimit} onChange={e => change(() => setDiffLimit(e.target.value))} /></label>
    </fieldset>}
    <button type="button" className="secondary-button" disabled={!rules || !context.editingAvailable} onClick={() => setReviewing(true)}>Review scope choices</button>
    {reviewing && rules && <section aria-label="Review selected scope">
      <h4>Review selected scope</h4><Rules rules={rules} />
      <p>Saving replaces the current scope for this exact workspace. Every tool effect still needs its own decision; native qualification and turn consent remain separate.</p>
      <button type="button" className="primary-button" disabled={!context.editingAvailable} onClick={event => {
        const button = event.currentTarget;
        void context.save(rules!);
        if (context.owner.pending) onStarted(button);
      }}>{context.context.value?.current ? "Replace saved scope" : "Save review scope"}</button>
    </section>}
  </form>;
}

/** A single retained original request remains reachable even if its job row disappears. */
export function WorkerToolScopeRecovery({ api }: { api: ToolScopeApi }) {
  const owner = workerToolScopeOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot);
  const heading = useRef<HTMLHeadingElement>(null);
  const pending = owner.pending;
  const currentOperation = pending?.operation && pending.operation.revision >= pending.minimumRevision ? pending.operation : null;
  if (api.transport !== "native") return null;
  return <section aria-label="Tool scope request recovery">
    <h3 ref={heading} tabIndex={-1}>Tool scope request recovery</h3>
    {!pending ? <><p>No unresolved scope request is retained in this view.</p>{!owner.mutationAvailable && <p>Two original save replies are still pending. New scope changes remain unavailable until one reply settles; saved receipt recovery does not cancel those replies.</p>}</> : <>
      <p>Original project: {pending.projectName} · conversation: {pending.conversationTitle} · assignment: {pending.assignmentTitle}.</p>
      {pending.conflict ? <><p role="status">This request was rejected: its command ID already belongs to a different saved request. The original saved request is shown below.</p><Receipt receipt={pending.conflict} /></>
        : pending.receipt ? <><p role="status">The original scope request is saved. Native operation status is separate.</p><Receipt receipt={pending.receipt} /></>
        : <p role="status">{pending.mutationPending ? "Saving scope; the result is not confirmed yet." : "Scope save result unknown. Recover this same request before changing scope."}</p>}
      {currentOperation?.inFlight && <p>The original native operation is still running. Navigation does not cancel it.</p>}
      {currentOperation?.verifiedAbsent && <p>No receipt was found after the original native operation ended. The same request may be retried.</p>}
      {pending.operation && !currentOperation && <p>A previous attempt’s native status is retained. Refresh status for this retry.</p>}
      {pending.lookup.fresh && pending.lookup.value?.receipt === null && pending.lookup.value.conflict === null && <p>No saved receipt was found by this lookup. This does not cancel a pending operation.</p>}
      {[pending.error, pending.lookup.error, pending.status.error].filter(Boolean).map((message, index) => <p key={index} role="alert">{message}</p>)}
      <div className="tool-actions">
        <button className="secondary-button" disabled={!pending.lookup.available} onClick={() => void owner.lookup(pending)}>Look up original scope receipt</button>
        <button className="secondary-button" disabled={!pending.status.available} onClick={() => void owner.status(pending)}>Refresh scope operation status</button>
        <button className="secondary-button" disabled={!owner.canRetry(pending)} onClick={() => void owner.retry(pending)}>Retry same scope request</button>
        <button className="secondary-button" disabled={!owner.canFinish(pending)} onClick={event => {
          const focused = document.activeElement === event.currentTarget;
          if (owner.finish(pending) && focused) heading.current?.focus();
        }}>Finish scope recovery</button>
      </div>
      <details><summary>Original submitted scope request</summary>
        <p>Command <code>{pending.request.commandId}</code> · project <code>{pending.request.binding.identity.projectId}</code> · job <code>{pending.request.binding.identity.jobId}</code>.</p>
        <p>Expected scope revision {pending.request.expectedRevision}; operation {pending.request.operation.kind}.</p>
        {pending.request.operation.kind === "set" && <Rules rules={pending.request.operation.rules} />}
      </details>
    </>}
  </section>;
}

export function WorkerToolScope({ api, jobId, jobRevision, projectId }: {
  api: ToolScopeApi; jobId: string; jobRevision: number; projectId: string | null;
}) {
  const owner = workerToolScopeOwner(api), context = owner.forJob(jobId, jobRevision);
  useSyncExternalStore(owner.subscribe, owner.snapshot);
  const heading = useRef<HTMLHeadingElement>(null);
  const [confirmRevoke, setConfirmRevoke] = useState<string | null>(null);
  useEffect(() => { context.select(projectId, jobRevision); }, [context, projectId, jobRevision]);
  const current = context.context.value;
  const matchesSelection = context.selectedProjectId === projectId && context.request.expectedJobRevision === jobRevision;
  const editing = matchesSelection && context.editingAvailable;
  const revoking = matchesSelection && context.revocationAvailable;
  const started = (button: HTMLElement) => { if (document.activeElement === button) heading.current?.focus(); };
  if (api.transport !== "native") return <section><h3>Tool review scope</h3><p>Saved User tool scopes require the native desktop app. Browser preview cannot save or qualify them.</p></section>;
  return <section aria-label={`Tool review scope for job ${jobId}`}>
    <h3 ref={heading} tabIndex={-1}>Tool review scope</h3>
    <p>Saved User scope is separate from native qualification. Native capability enrollment remains unavailable.</p>
    <button className="secondary-button" disabled={!context.context.available} onClick={() => void context.refresh()}>
      {context.context.busy ? "Retry tool scope read" : current ? "Refresh tool scope" : "Inspect tool scope"}
    </button>
    {context.context.error && <p role="alert">{context.context.error}</p>}
    {current && <>
      <p>Original project: <strong>{current.projectName}</strong> · conversation: <strong>{current.conversationTitle}</strong> · assignment: <strong>{current.assignmentTitle}</strong> · {current.identity.provider}.</p>
      {current.identity.projectId !== projectId && <p>This scope belongs to another project. Its saved evidence and explicit revocation remain available; new scope choices require selecting that project.</p>}
      {(!context.context.fresh || !matchesSelection) && <p>These scope details are stale. Refresh before changing scope.</p>}
      {current.unavailableReason && <p>{current.unavailableReason}</p>}
      {current.binding && (current.binding.accountBindingId === null || current.binding.admissionPolicyRevision === null) && <p>Current account or project policy is unavailable. Saved choices remain conditional and cannot authorize positive tool decisions until replaced against those current bindings.</p>}
      {current.current ? <Receipt receipt={current.current} /> : <p>No saved tool scope was found for this original workspace.</p>}
      <details><summary>Exact workspace and plan</summary>
        <p>Job <code>{current.identity.jobId}</code> · workspace <code>{current.identity.workspaceId}</code> · assignment <code>{current.identity.assignmentId}</code>, generation {current.identity.assignmentGeneration}.</p>
        <p>Approved plan revision {current.identity.approvedPlanRevision}, hash <code>{current.identity.approvedPlanHash}</code>.</p>
        <p>Capture <code>{current.identity.captureId}</code> · snapshot <code>{current.identity.snapshotId}</code>.</p>
      </details>
      {!owner.mutationAvailable && <p>Two original save replies are still pending. Scope reads remain available; another save must wait for a reply to settle.</p>}
      {owner.pending && <p>Recover or finish the retained scope request above before starting another change.</p>}
      {editing && <ScopeForm key={context.formIdentity} context={context} onStarted={started} />}
      {revoking && <>
        <button className="secondary-button" onClick={() => setConfirmRevoke(current.current!.digest)}>Review revocation</button>
        {current.current && confirmRevoke === current.current.digest && <div>
          <p>Revoke revision {current.current.record.revision} for this original workspace? Pending positive replies bound to it will no longer be authorized. This does not stop a worker or reverse prior effects.</p>
          <button className="secondary-button" onClick={event => {
            const button = event.currentTarget;
            void context.revoke();
            if (owner.pending) { setConfirmRevoke(null); started(button); }
          }}>Revoke saved scope</button>
        </div>}
      </>}
      <button className="secondary-button" disabled={!context.history.available} onClick={() => void context.historyPage()}>Read scope history</button>
      {context.history.error && <p role="alert">{context.history.error}</p>}
      {context.history.value && <section aria-label={`Historical tool scopes for job ${jobId}`}>
        <h4>Historical User scope</h4>
        {!context.history.fresh && <p>This retained history page is stale; it does not describe current authority.</p>}
        {context.history.value.items.map(receipt => <Receipt key={receipt.record.revision} receipt={receipt} />)}
        {!context.history.value.items.length && <p>No scope revisions were found in this history page.</p>}
        {context.history.value.nextCursor && <button className="secondary-button" disabled={!context.history.available || !context.history.fresh} onClick={() => void context.historyPage(true)}>Read next scope history page</button>}
        <p>Only this history page is retained. Refresh history to look for later revisions.</p>
      </section>}
    </>}
  </section>;
}
