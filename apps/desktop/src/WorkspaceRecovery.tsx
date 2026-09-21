import { useEffect, useRef, useState } from "react";
import type {
  CoordinatorApi, WorkspaceRecoveryPage, WorkspaceRecoveryScope, WorkspaceRecoveryItem,
  WorkspaceRecoveryRequest, WorkspaceRecoveryCursor, CancelUnstartedWorkspaceRequest,
  WorkspaceRecoveryReceiptView, WorkspaceRecoveryCancellation, WorkspaceRecoveryState,
} from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getWorkspaceRecovery" | "getWorkspaceRecoveryReceipt" | "cancelUnstartedWorkspace">;
type Pending = { request: CancelUnstartedWorkspaceRequest; inFlight: boolean; receiptChecked: boolean; assessmentScope: WorkspaceRecoveryScope | null };
type Memory = { pending: Pending | null; retired: CancelUnstartedWorkspaceRequest | null; last: { projectId: string; receipt: WorkspaceRecoveryCancellation } | null; receipts: Map<string, WorkspaceRecoveryCancellation> };
const retained = new WeakMap<Api, Memory>();
// The core has at most 64 preparation jobs with 3 supported operations each.
// Fail closed instead of discarding an observed settlement and reviving its button.
const MAX_RECEIPTS = 192;
function remember(owner: Memory, key: string, receipt: WorkspaceRecoveryCancellation) {
  const previous = owner.receipts.get(key);
  if ((previous && !same(previous, receipt)) || (!previous && owner.receipts.size >= MAX_RECEIPTS)) throw new Error("receipt bound or identity changed");
  owner.receipts.set(key, receipt);
}
function memory(api: Api): Memory {
  let value = retained.get(api);
  if (!value) { value = { pending: null, retired: null, last: null, receipts: new Map() }; retained.set(api, value); }
  return value;
}
const states: Record<WorkspaceRecoveryState, string> = {
  originalUnstartedIntent: "Original intent — never started",
  ownerActive: "Owner is active — cancellation unavailable",
  alreadySettled: "Settled history",
  requiresQuiescence: "Started or uncertain — remains fenced",
  observationRecoveryRequired: "Recovered or read-only operation — separate reconciliation required",
  legacyQuarantined: "Original evidence unavailable — remains quarantined",
};
const id = (value: string) => typeof value === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const hash = (value: string) => typeof value === "string" && /^[0-9a-f]{64}$/i.test(value);
const number = (value: number, minimum = 0) => Number.isSafeInteger(value) && value >= minimum;
const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const identity = (job: string, operation: string) => `${job}:${operation}`;
function validScope(scope: WorkspaceRecoveryScope, project: string, revision: number): boolean {
  return scope.projectId === project && scope.projectRevision === revision && id(scope.projectId) && id(scope.teamId)
    && id(scope.coreInstance) && number(scope.coreGeneration, 1) && number(scope.selectionRevision, 1)
    && number(scope.teamRevision, 1) && number(scope.supervisorGeneration, 1)
    && number(scope.approvedPlanRevision, 1) && hash(scope.approvedPlanHash);
}
function validCancellation(receipt: WorkspaceRecoveryCancellation, operation: string): boolean {
  return receipt.operationId === operation && id(operation) && typeof receipt.commandId === "string"
    && receipt.commandId.length < 128 && number(receipt.originalRevision, 1)
    && receipt.settledRevision === receipt.originalRevision + 1 && number(receipt.lifecycleRevision, 1)
    && id(receipt.coreInstance) && number(receipt.coreGeneration, 1) && hash(receipt.originDigest)
    && receipt.executionAvailable === false;
}
function validItem(item: WorkspaceRecoveryItem): boolean {
  return id(item.jobId) && id(item.assignmentId) && id(item.operationId) && id(item.originatingCore)
    && number(item.jobRevision, 1) && number(item.assignmentGeneration, 1) && number(item.originatingGeneration, 1)
    && number(item.operationRevision, 1) && number(item.lifecycleRevision, 1)
    && typeof item.assignmentTitle === "string" && item.assignmentTitle.length <= 4096
    && ["provision", "mount", "prepare", "recoverStorage", "recoverMount", "recoverWorkspace"].includes(item.kind)
    && Object.hasOwn(states, item.state) && typeof item.cancelAvailable === "boolean"
    && (!item.cancelAvailable || (item.state === "originalUnstartedIntent" && item.operationRevision === 1 && item.cancellation === null))
    && (item.cancellation === null || (validCancellation(item.cancellation, item.operationId)
      && item.cancellation.commandId === `desktop-workspace-cancel:${item.jobId}:${item.operationId}`
      && item.cancellation.settledRevision === item.operationRevision && item.lifecycleRevision >= item.cancellation.lifecycleRevision && item.state === "alreadySettled"))
    && item.executionAvailable === false;
}
function validPage(page: WorkspaceRecoveryPage, request: WorkspaceRecoveryRequest, previous: WorkspaceRecoveryPage | null): boolean {
  if (page.executionAvailable !== false || !Array.isArray(page.items) || page.items.length > 48
    || !number(page.indexRevision) || !number(page.scannedJobs) || page.scannedJobs > 16
    || !number(page.totalJobs) || page.totalJobs > 64 || page.scannedJobs > page.totalJobs
    || !number(page.omittedJobs) || page.omittedJobs > page.scannedJobs
    || !number(page.missingOperations) || page.missingOperations > page.scannedJobs * 3
    || page.items.length + page.missingOperations > (page.scannedJobs - page.omittedJobs) * 3
    || !page.items.every(validItem) || new Set(page.items.map(i => i.operationId)).size !== page.items.length) return false;
  if (page.scope === null) return page.items.length === 0 && page.nextCursor === null && page.scannedJobs === 0 && ["noSelectedTeam", "noApprovedPlan"].includes(page.unavailableReason ?? "");
  if (!validScope(page.scope, request.expectedProjectId, request.expectedProjectRevision) || page.unavailableReason !== null) return false;
  if (request.cursor && (!previous?.scope || !same(page.scope, previous.scope) || page.indexRevision !== request.cursor.indexRevision)) return false;
  if (page.nextCursor) {
    const cursor = page.nextCursor;
    if (cursor.coreInstance !== page.scope.coreInstance || cursor.coreGeneration !== page.scope.coreGeneration
      || !hash(cursor.scopeDigest) || cursor.indexRevision !== page.indexRevision
      || cursor.position !== (request.cursor?.position ?? 0) + page.scannedJobs
      || cursor.position % 16 !== 0 || cursor.position >= page.totalJobs || page.scannedJobs !== 16) return false;
  }
  return true;
}
function validReceipt(view: WorkspaceRecoveryReceiptView, request: CancelUnstartedWorkspaceRequest): boolean {
  return view.executionAvailable === false && same(view.request, request)
    && (view.cancellation === null || (validCancellation(view.cancellation, request.operationId)
      && view.cancellation.commandId === `desktop-workspace-cancel:${request.jobId}:${request.operationId}`
      && view.cancellation.originalRevision === request.operationRevision
      && view.cancellation.lifecycleRevision === request.lifecycleRevision + 1));
}
function requestFor(scope: WorkspaceRecoveryScope, item: WorkspaceRecoveryItem): CancelUnstartedWorkspaceRequest {
  return { scope: { ...scope }, jobId: item.jobId, jobRevision: item.jobRevision,
    assignmentId: item.assignmentId, assignmentGeneration: item.assignmentGeneration,
    operationId: item.operationId, operationRevision: item.operationRevision, lifecycleRevision: item.lifecycleRevision };
}

export function WorkspaceRecovery({ api, projectId, projectRevision }: { api: Api; projectId: string | null; projectRevision: number }) {
  const [page, setPage] = useState<WorkspaceRecoveryPage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [, redraw] = useState(0);
  const generation = useRef(0);
  const current = useRef({ api, projectId, projectRevision });
  current.current = { api, projectId, projectRevision };
  const owner = memory(api);
  const active = (token: number) => token === generation.current && current.current.api === api
    && current.current.projectId === projectId && current.current.projectRevision === projectRevision;
  const update = () => redraw(value => value + 1);
  const saveReceipt = (request: CancelUnstartedWorkspaceRequest, receipt: WorkspaceRecoveryCancellation) => {
    remember(owner, identity(request.jobId, request.operationId), receipt);
    owner.last = { projectId: request.scope.projectId, receipt };
    if (owner.pending && same(owner.pending.request, request)) owner.pending = null;
  };
  const readReceipt = async (pending: Pending) => {
    const view = await api.getWorkspaceRecoveryReceipt(pending.request);
    if (!validReceipt(view, pending.request)) throw new Error("mismatch");
    if (view.cancellation) saveReceipt(pending.request, view.cancellation);
    else if (owner.pending === pending && !pending.inFlight) pending.receiptChecked = true;
  };
  const load = async (cursor: WorkspaceRecoveryCursor | null = null) => {
    if (!projectId || api.transport !== "native") return;
    const token = ++generation.current;
    setBusy(true); setError(null);
    try {
      // One native metadata lane: receipt reconciliation precedes the list read.
      if (!cursor && owner.pending?.request.scope.projectId === projectId && !owner.pending.inFlight) {
        try { await readReceipt(owner.pending); } catch { /* A current scoped page can still contain the immutable receipt. */ }
      }
      if (!active(token)) return;
      const request = { expectedProjectId: projectId, expectedProjectRevision: projectRevision, cursor };
      const next = await api.getWorkspaceRecovery(request);
      if (!active(token)) return;
      if (!validPage(next, request, page)) throw new Error("mismatch");
      for (const item of next.items) {
        if (item.cancellation) {
          remember(owner, identity(item.jobId, item.operationId), item.cancellation);
          const pending = owner.pending;
          if (pending?.request.jobId === item.jobId && pending.request.operationId === item.operationId
            && item.cancellation.originalRevision === pending.request.operationRevision
            && item.cancellation.lifecycleRevision === pending.request.lifecycleRevision + 1) owner.pending = null;
        }
      }
      if (owner.pending && !owner.pending.inFlight) owner.pending.assessmentScope = next.scope ? { ...next.scope } : null;
      setPage(next); update();
    } catch {
      if (active(token)) { setPage(null); setError("Recovery assessment could not be verified for this project and revision. Refresh to check again."); }
    } finally { if (active(token)) setBusy(false); }
  };
  useEffect(() => {
    setPage(null); setError(null); setBusy(false);
    void load();
    return () => { generation.current += 1; };
    // Scope/API replacement invalidates all replies. No automatic mutation or retry.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, projectId, projectRevision]);

  const checkPending = async () => {
    const pending = owner.pending;
    if (!pending || busy || pending.inFlight || pending.request.scope.projectId !== projectId) return;
    const token = ++generation.current; setBusy(true); setError(null);
    try { await readReceipt(pending); if (active(token)) update(); }
    catch { if (active(token)) setError("The exact receipt could not be checked in the current scope. Refresh the assessment; cancellation remains unconfirmed."); }
    finally { if (active(token)) { setBusy(false); update(); } }
  };
  const submit = async (request: CancelUnstartedWorkspaceRequest, retry = false) => {
    if (busy || api.transport !== "native" || request.scope.projectId !== projectId || request.scope.projectRevision !== projectRevision) return;
    if (owner.pending && (!retry || !same(owner.pending.request, request) || owner.pending.inFlight || !owner.pending.receiptChecked)) return;
    if (!retry && (!page?.scope || !same(page.scope, request.scope))) return;
    const pending: Pending = owner.pending ?? { request, inFlight: false, receiptChecked: false, assessmentScope: null };
    owner.pending = pending; pending.inFlight = true; pending.receiptChecked = false; pending.assessmentScope = null;
    const token = ++generation.current; setBusy(true); setError(null); update();
    try {
      const result = await api.cancelUnstartedWorkspace(pending.request);
      if (!validReceipt(result, pending.request) || !result.cancellation) throw new Error("mismatch");
      saveReceipt(pending.request, result.cancellation);
      if (active(token)) { setPage(null); update(); }
    } catch {
      if (active(token)) setError("Cancellation was not acknowledged. Check its saved receipt before an exact retry.");
    } finally {
      pending.inFlight = false;
      if (active(token)) { setBusy(false); update(); }
    }
  };
  const retire = () => {
    const pending = owner.pending;
    if (!pending || pending.inFlight || busy || !page?.scope || !same(pending.assessmentScope, page.scope)) return;
    owner.retired = pending.request;
    owner.pending = null;
    setError(null); update();
  };
  const pending = owner.pending;
  const canRetire = pending && !pending.inFlight && !busy && page?.scope && same(pending.assessmentScope, page.scope);
  const pendingHere = pending?.request.scope.projectId === projectId;
  const currentReceipt = owner.last?.projectId === projectId ? owner.last.receipt : null;
  return <section className="recovery-panel" aria-labelledby="workspace-recovery-heading">
    <div className="recovery-heading"><div><h2 id="workspace-recovery-heading">Workspace intent recovery</h2>
      <p>Inspect current approved assignments. Cancel only an authenticated original intent that never started.</p></div>
      <button className="button secondary" disabled={busy || !projectId || api.transport !== "native"} onClick={() => void load()}>Refresh workspace recovery</button></div>
    <p>No native work is resumed, no writer is released, and no workspace becomes executable. Active, started or uncertain work stays fenced.</p>
    {api.transport !== "native" ? <p role="status">Workspace recovery is unavailable in browser preview.</p>
      : !projectId ? <p role="status">Open a registered project to inspect workspace intents.</p>
        : <>
          {busy && <p role="status">Checking the saved workspace request…</p>}
          {error && <p className="error-banner" role="alert">{error}</p>}
          {pending && <div className="recovery-retry">
            <p role="status">{pending.inFlight ? "Cancellation is awaiting acknowledgment. Navigating away does not cancel that request."
              : !pendingHere ? "A cancellation for another project awaits receipt review. Reopen that project to reconcile it."
                : pending.receiptChecked ? "No committed cancellation receipt was found. You may retry only the retained exact request."
                  : "Cancellation is unconfirmed. Read its exact saved receipt before retrying."}</p>
            <small>Operation <code>{pending.request.operationId}</code></small>
            <button className="button secondary" disabled={busy || pending.inFlight || !pendingHere} onClick={() => void checkPending()}>Check cancellation receipt</button>
            {pending.receiptChecked && pendingHere && <button className="button secondary" disabled={busy || pending.inFlight || pending.request.scope.projectRevision !== projectRevision} onClick={() => void submit(pending.request, true)}>Retry exact cancellation</button>}
            {canRetire && <div><p>A fresh assessment is available. Retiring discards only this saved retry. It does not determine whether cancellation committed, stop native work, or release a writer.</p>
              <button className="button secondary" onClick={retire}>Retire this retry</button></div>}
          </div>}
          {owner.retired && <p>Unresolved history: retry retired for operation <code>{owner.retired.operationId}</code> at project revision {owner.retired.scope.projectRevision}. Its cancellation outcome remains unknown.</p>}
          {!pending && currentReceipt && <p role="status">Saved cancellation confirmed for operation <code>{currentReceipt.operationId}</code>. No native effect was started by this cancellation.</p>}
          {page?.unavailableReason && <p>{page.unavailableReason === "noSelectedTeam" ? "Select a production team first." : "A current approved plan is required for this scoped recovery view. Older or stopped assignments need separate recovery."}</p>}
          {page?.scope && <>
            <p>Read {page.scannedJobs} of {page.totalJobs} saved preparation jobs in this page. {page.omittedJobs} did not match the current approved assignments; {page.missingOperations} operations had no lifecycle intent.</p>
            <p>This is bounded metadata coverage, not proof that native processes are quiescent.</p>
            {page.items.length === 0 && <p>No recorded operations matched this page.</p>}
            {page.items.map(item => {
              const receipt = item.cancellation ?? owner.receipts.get(identity(item.jobId, item.operationId));
              return <article className="card" key={item.operationId}>
                <h3>{item.assignmentTitle} · {item.kind}</h3>
                <p>{receipt ? "Original never-started intent cancelled — saved history" : states[item.state]}</p>
                <details><summary>Exact saved identity</summary><dl>
                  <dt>Team / approved revision</dt><dd>{page.scope!.teamId} / {page.scope!.approvedPlanRevision}</dd>
                  <dt>Assignment / generation</dt><dd>{item.assignmentId} / {item.assignmentGeneration}</dd>
                  <dt>Preparation / revision</dt><dd>{item.jobId} / {item.jobRevision}</dd>
                  <dt>Operation / revision</dt><dd>{item.operationId} / {item.operationRevision}</dd>
                  <dt>Lifecycle registry revision</dt><dd>{item.lifecycleRevision}</dd>
                  {receipt && <><dt>Authenticated cancellation command</dt><dd>{receipt.commandId}</dd><dt>Settlement revision</dt><dd>{receipt.settledRevision}</dd><dt>Original evidence digest</dt><dd>{receipt.originDigest}</dd></>}
                </dl></details>
                {item.cancelAvailable && !receipt && <><p>This assessment is advisory. Current scope, ownership, writers and revisions are rechecked when cancellation commits.</p>
                  <button className="button secondary" disabled={busy || !!pending} onClick={() => void submit(requestFor(page.scope!, item))}>Cancel never-started intent</button></>}
              </article>;
            })}
            {page.nextCursor && <button className="button secondary" disabled={busy} onClick={() => void load(page.nextCursor)}>Read next recovery page</button>}
          </>}
        </>}
  </section>;
}
