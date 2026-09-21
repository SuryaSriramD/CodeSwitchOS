import { useEffect, useMemo, useRef, useState } from "react";
import type {
  CoordinatorApi, InboxRecipient, PrepareSupervisorRequest, ProductionPlanView,
  SupervisorConfirmationInput, SupervisorDispatchView, SupervisorReviewCursor,
  SupervisorReviewSelectionPage, SupervisorReviewSelectionRequest, SupervisorTurnView,
} from "@codeswitchos/shared";
import {
  mergeSupervisorDispatch, mergeSupervisorTurn, sameSupervisorValue,
  validateSupervisorDispatch, validateSupervisorRequests, validateSupervisorSelectionPage,
  validateSupervisorTurn, validateSupervisorTurns,
} from "./supervisor-dispatch-validation";

type Api = Pick<CoordinatorApi, "transport" | "prepareSupervisorTurn" | "getSupervisorRequests" | "getSupervisorTurns" | "confirmSupervisorTurn" | "stopSupervisorRequest" | "getSupervisorReviewSelection">;
type Original = {
  request: PrepareSupervisorRequest;
  view: SupervisorDispatchView | null;
  prepareBusy: boolean;
  prepareRetryBusy: boolean;
  prepareEpoch: number;
  confirmation: SupervisorConfirmationInput | null;
  confirmBusy: boolean;
  confirmRetryBusy: boolean;
  confirmEpoch: number;
  stopIntent: boolean;
  stopConfirmed: boolean;
  stopBusy: boolean;
  stopRetryBusy: boolean;
  stopEpoch: number;
  stopPending: number;
  error: string | null;
};
type StatusLane = { busy: boolean; recoveryBusy: boolean; epoch: number; pending: number; };
const statusLane = (): StatusLane => ({ busy: false, recoveryBusy: false, epoch: 0, pending: 0 });
type Cache = {
  originals: Map<string, Original>;
  turns: Map<string, SupervisorTurnView>;
  listeners: Set<() => void>;
  statusBusy: boolean;
  statusRecoveryBusy: boolean;
  requestStatus: StatusLane;
  turnStatus: StatusLane;
  statusError: string | null;
  notice: string;
};
type TriggerRead = {
  request: SupervisorReviewSelectionRequest;
  recipient: InboxRecipient;
  pending: number;
  retryBusy: boolean;
};
const caches = new WeakMap<Api, Cache>();
function cacheFor(api: Api): Cache {
  let cache = caches.get(api);
  if (!cache) {
    cache = { originals: new Map(), turns: new Map(), listeners: new Set(), statusBusy: false, statusRecoveryBusy: false, requestStatus: statusLane(), turnStatus: statusLane(), statusError: null, notice: "" };
    caches.set(api, cache);
  }
  return cache;
}
const emit = (cache: Cache) => cache.listeners.forEach(listener => listener());
const original = (request: PrepareSupervisorRequest): Original => ({ request, view: null, prepareBusy: false, prepareRetryBusy: false, prepareEpoch: 0, confirmation: null, confirmBusy: false, confirmRetryBusy: false, confirmEpoch: 0, stopIntent: false, stopConfirmed: false, stopBusy: false, stopRetryBusy: false, stopEpoch: 0, stopPending: 0, error: null });
const safeError = "The reply was unavailable or could not be verified. Recover the original status or retry the same saved request.";
function confirmStop(entry: Original) {
  entry.stopConfirmed = entry.stopIntent = true;
  entry.stopBusy = entry.stopRetryBusy = false;
  entry.stopPending = 0;
  ++entry.stopEpoch;
}
function matchingTurn(entry: Original, turn: SupervisorTurnView) {
  return entry.view?.phase !== "eligibilityBlocked" && entry.view?.requestId === turn.request.requestId
    && entry.request.selection.expectedProjectId === turn.request.projectId
    && entry.request.selection.expectedTeamId === turn.request.teamId
    && sameSupervisorValue(entry.request.purpose, turn.request.purpose);
}
function acceptDispatch(cache: Cache, incoming: SupervisorDispatchView) {
  let entry = cache.originals.get(incoming.request.commandId);
  if (!entry) {
    if (cache.originals.size >= 64) throw new Error("Request history is full.");
    entry = original(incoming.request);
    cache.originals.set(incoming.request.commandId, entry);
  }
  if (!sameSupervisorValue(entry.request, incoming.request)) throw new Error("Original request changed.");
  const next = mergeSupervisorDispatch(entry.view, incoming);
  const changed = !sameSupervisorValue(entry.view, next);
  entry.view = next;
  entry.prepareBusy = entry.prepareRetryBusy = false;
  ++entry.prepareEpoch;
  if (incoming.stopRequested) confirmStop(entry);
  entry.error = null;
  if (changed) cache.notice = next.phase === "eligibilityBlocked"
    ? "Supervisor request is blocked by runtime eligibility. No turn was started."
    : `Supervisor request status: ${phaseLabel(next.phase)}.`;
  const retainedTurn = cache.turns.get(next.requestId);
  if (retainedTurn) acceptTurn(cache, retainedTurn);
}
function acceptTurn(cache: Cache, incoming: SupervisorTurnView) {
  const prior = cache.turns.get(incoming.request.requestId) ?? null;
  const next = mergeSupervisorTurn(prior, incoming);
  const entry = [...cache.originals.values()].find(e => e.view?.requestId === next.request.requestId);
  if (entry) {
    if (!matchingTurn(entry, next)) throw new Error("Turn does not match the original request.");
    if (entry.confirmation && next.confirmation && !sameSupervisorValue(entry.confirmation, next.confirmation)) throw new Error("Confirmation changed.");
    if (next.confirmation) {
      entry.confirmation = next.confirmation;
      entry.confirmBusy = entry.confirmRetryBusy = false;
      ++entry.confirmEpoch;
    }
    if (next.stopRequested) confirmStop(entry);
  }
  if (!prior && cache.turns.size >= 64) throw new Error("Turn history is full.");
  cache.turns.set(next.request.requestId, next);
  if (!sameSupervisorValue(prior, next)) cache.notice = `Supervisor turn status: ${phaseLabel(next.phase)}.`;
}
function updateStatusLanes(cache: Cache) {
  const pending = [cache.requestStatus, cache.turnStatus].filter(lane => lane.busy);
  cache.statusBusy = pending.length > 0;
  cache.statusRecoveryBusy = [cache.requestStatus, cache.turnStatus].every(lane => lane.busy && lane.recoveryBusy);
  emit(cache);
}
async function readStatus(api: Api, cache: Cache, recovery = false) {
  if (api.transport !== "native" || (recovery ? !cache.statusBusy || cache.statusRecoveryBusy : cache.statusBusy)) return;
  cache.statusError = null;
  async function read(lane: StatusLane, load: () => Promise<unknown>, accept: (value: unknown) => void) {
    const retry = recovery && lane.busy;
    if (retry ? lane.recoveryBusy : lane.busy) return;
    const epoch = lane.epoch;
    ++lane.pending;
    lane.busy = true;
    if (retry) lane.recoveryBusy = true;
    updateStatusLanes(cache);
    let accepted = false;
    try {
      const value = await load();
      if (epoch !== lane.epoch) return;
      accept(value);
      accepted = true;
    } catch {
      if (epoch === lane.epoch) cache.statusError = safeError;
    } finally {
      if (epoch === lane.epoch) {
        if (accepted) {
          ++lane.epoch;
          lane.pending = 0;
          lane.busy = lane.recoveryBusy = false;
        } else {
          --lane.pending;
          lane.busy = lane.pending > 0;
          if (retry) lane.recoveryBusy = false;
          if (!lane.busy) ++lane.epoch;
        }
        updateStatusLanes(cache);
        if (accepted && !cache.statusBusy && !cache.originals.size && !cache.turns.size) {
          cache.notice = "No retained supervisor requests are visible in this app session.";
          emit(cache);
        }
      }
    }
  }
  // Each endpoint publishes and settles independently. A lost turn-status reply
  // cannot prevent accepting an exact request, and vice versa.
  await Promise.all([
    read(cache.requestStatus, () => api.getSupervisorRequests(), value => {
      for (const view of validateSupervisorRequests(value)) acceptDispatch(cache, view);
    }),
    read(cache.turnStatus, () => api.getSupervisorTurns(), value => {
      for (const view of validateSupervisorTurns(value)) acceptTurn(cache, view);
    }),
  ]);
}
async function prepare(api: Api, cache: Cache, entry: Original, retry = false) {
  if (entry.stopIntent) return;
  if (retry ? entry.prepareRetryBusy : entry.prepareBusy) return;
  if (entry.view) return;
  if (retry) entry.prepareRetryBusy = true; else entry.prepareBusy = true;
  const epoch = entry.prepareEpoch;
  entry.error = null; emit(cache);
  try {
    const result = validateSupervisorDispatch(await api.prepareSupervisorTurn(entry.request), entry.request);
    if (epoch !== entry.prepareEpoch) return;
    acceptDispatch(cache, result);
  } catch { if (epoch === entry.prepareEpoch) entry.error = safeError; }
  finally {
    if (epoch === entry.prepareEpoch) {
      if (retry) entry.prepareRetryBusy = false; else entry.prepareBusy = false;
    }
    emit(cache);
  }
}
async function confirm(api: Api, cache: Cache, entry: Original, input: SupervisorConfirmationInput, retry = false) {
  if (entry.stopIntent || (retry ? entry.confirmRetryBusy : entry.confirmBusy)) return;
  if (entry.confirmation && !sameSupervisorValue(entry.confirmation, input)) return;
  entry.confirmation = input;
  if (retry) entry.confirmRetryBusy = true; else entry.confirmBusy = true;
  const epoch = entry.confirmEpoch;
  entry.error = null; emit(cache);
  try {
    const result = validateSupervisorTurn(await api.confirmSupervisorTurn(input));
    if (epoch !== entry.confirmEpoch) return;
    if (!matchingTurn(entry, result) || !sameSupervisorValue(result.confirmation, input)) throw new Error("Original confirmation unavailable.");
    acceptTurn(cache, result);
  } catch { if (epoch === entry.confirmEpoch) entry.error = safeError; }
  finally {
    if (epoch === entry.confirmEpoch) {
      if (retry) entry.confirmRetryBusy = false; else entry.confirmBusy = false;
    }
    emit(cache);
  }
}
async function stop(api: Api, cache: Cache, entry: Original, retry = false) {
  if (entry.stopConfirmed || (retry ? entry.stopRetryBusy : entry.stopBusy)) return;
  const epoch = entry.stopEpoch;
  ++entry.stopPending;
  entry.stopIntent = true; entry.stopBusy = true;
  if (retry) entry.stopRetryBusy = true;
  entry.error = null; emit(cache);
  try {
    const result = validateSupervisorDispatch(await api.stopSupervisorRequest(entry.request.commandId), entry.request);
    if (epoch !== entry.stopEpoch) return;
    if (!result.stopRequested) throw new Error("Stop is not confirmed.");
    acceptDispatch(cache, result);
    cache.notice = "Stop was requested for the original supervisor request. Process settlement remains unverified.";
  } catch { if (epoch === entry.stopEpoch) entry.error = "Stop reply unavailable. Retry Stop for the same original request or recover its status."; }
  finally {
    if (epoch === entry.stopEpoch) {
      --entry.stopPending;
      entry.stopBusy = entry.stopPending > 0;
      if (retry) entry.stopRetryBusy = false;
      if (!entry.stopBusy) ++entry.stopEpoch;
    }
    emit(cache);
  }
}
function phaseLabel(phase: string) {
  return ({ eligibilityBlocked: "Blocked by runtime eligibility", queued: "Queued for preparation", preparing: "Preparing exact input", retained: "Original request retained", reconciliationRequired: "Recovery needed; original request retained", waitingConfirmation: "Waiting for your exact-input confirmation", confirming: "Confirmation retained", running: "Turn submitted", resultPending: "Result persistence pending" } as Record<string, string>)[phase] ?? phase;
}
export function supervisorExpiry(value: number) {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? `${value} Unix milliseconds` : date.toISOString();
}
function currentScope(projectId: string | null, view: ProductionPlanView | null) {
  const selection = view?.selection, team = view?.team;
  if (!projectId || view?.projectId !== projectId || !selection || !team || selection.projectId !== projectId || team.projectId !== projectId || selection.teamId !== team.teamId || selection.supervisorId !== team.supervisorId || team.status === "stopped") return null;
  return { selection: { expectedProjectId: projectId, expectedSelectionRevision: selection.revision, expectedTeamId: selection.teamId }, team };
}
function recipientFor(view: ProductionPlanView): InboxRecipient {
  const team = view.team!, approved = team.approved!;
  return { projectId: team.projectId, conversationId: team.conversationId, teamId: team.teamId, approvedPlanRevision: approved.revision, approvedPlanHash: approved.contentHash, role: "supervisor", agentId: team.supervisorId, generation: team.supervisorGeneration, assignmentId: null, parentAgentId: null, parentGeneration: null };
}

/** Explicit calls only. The cache retains inert original IDs, never native authority. */
export function SupervisorDispatch({ api, projectId, view }: { api: Api; projectId: string | null; view: ProductionPlanView | null; }) {
  const cache = useMemo(() => cacheFor(api), [api]);
  const [, redraw] = useState(0);
  const scope = currentScope(projectId, view);
  const scopeKey = JSON.stringify(scope ? [projectId, scope.selection, scope.team.revision, scope.team.objectiveRevision, scope.team.draftRevision, scope.team.approved?.contentHash] : [projectId, null]);
  const active = useRef({ api, scopeKey }); active.current = { api, scopeKey };
  const mounted = useRef(false);
  const listRead = useRef<TriggerRead | null>(null);
  const [listBusy, setListBusy] = useState(false);
  const [listRetryBusy, setListRetryBusy] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [saved, setSaved] = useState<{ key: string; page: SupervisorReviewSelectionPage; } | null>(null);
  const [chosen, setChosen] = useState("");
  const page = saved?.key === scopeKey ? saved.page : null;
  useEffect(() => {
    mounted.current = true;
    const listener = () => redraw(n => n + 1);
    cache.listeners.add(listener);
    return () => { cache.listeners.delete(listener); mounted.current = false; listRead.current = null; };
  }, [cache]);
  useEffect(() => {
    listRead.current = null;
    setListBusy(false); setListRetryBusy(false); setListError(null); setChosen(""); setSaved(null);
  }, [api, scopeKey]);
  const current = () => mounted.current && active.current.api === api && active.current.scopeKey === scopeKey;
  const occupied = !!scope && [...cache.originals.values()].some(e => e.request.selection.expectedTeamId === scope.selection.expectedTeamId && e.view?.phase !== "eligibilityBlocked");
  const full = cache.originals.size >= 64;
  async function readTriggers(cursor: SupervisorReviewCursor | null = null, retry = false) {
    if (!scope || scope.team.status !== "approved" || !view || api.transport !== "native") return;
    let token = listRead.current;
    if (retry) {
      if (!token || token.retryBusy) return;
      token.retryBusy = true;
      setListRetryBusy(true);
    } else {
      if (token) return;
      token = { request: { selection: scope.selection, expectedTeamRevision: scope.team.revision, cursor, limit: 16 }, recipient: recipientFor(view), pending: 0, retryBusy: false };
      listRead.current = token;
    }
    ++token.pending;
    const retained = token;
    const live = () => current() && listRead.current === retained;
    setListBusy(true); setListError(null); setChosen("");
    try {
      const result = validateSupervisorSelectionPage(await api.getSupervisorReviewSelection(retained.request), retained.request, retained.recipient);
      if (!live()) return;
      setSaved({ key: scopeKey, page: result });
      listRead.current = null;
      setListBusy(false); setListRetryBusy(false);
    } catch {
      if (live()) setListError("Review evidence could not be verified. Retry the original read or refresh the plan.");
    } finally {
      if (live()) {
        --retained.pending;
        if (retry) { retained.retryBusy = false; setListRetryBusy(false); }
        if (!retained.pending) { listRead.current = null; setListBusy(false); }
      }
    }
  }
  function create(kind: "planning" | "review") {
    if (!scope || !current() || occupied || full || api.transport !== "native") return;
    if (kind === "planning" && scope.team.status !== "empty" && scope.team.status !== "draft") return;
    const selected = kind === "review" ? page?.entries.find(e => e.triggerId === chosen && e.unresolvedSequences.length > 0) : null;
    if (kind === "review" && (!selected || !page || scope.team.status !== "approved")) return;
    const request: PrepareSupervisorRequest = {
      commandId: crypto.randomUUID(), selection: scope.selection, expectedTeamRevision: scope.team.revision,
      purpose: kind === "planning" ? { type: "planning", expectedObjectiveRevision: scope.team.objectiveRevision, expectedDraftRevision: scope.team.draftRevision }
        : { type: "review", triggerId: selected!.triggerId, expectedDecisionRevision: page!.decisionProgress.revision }
    };
    const entry = original(request);
    cache.originals.set(request.commandId, entry);
    void prepare(api, cache, entry);
  }
  return <section className="saved-binding" aria-label="Supervisor requests and confirmation">
    <h3>Supervisor requests and confirmation</h3>
    <p>Prepare a request for the current plan, then review its exact input before confirming a turn. Runtime eligibility is checked separately. Preparing never confirms input or charge exposure.</p>
    {api.transport !== "native" ? <p>Supervisor requests are unavailable in browser preview.</p> : <>
      {scope ? <p>Current plan: team revision {scope.team.revision}, objective revision {scope.team.objectiveRevision}, draft revision {scope.team.draftRevision}.</p> : <p>Load a current team plan to prepare a new request. Original requests remain available below.</p>}
      <button className="button secondary" disabled={!scope || (scope.team.status !== "empty" && scope.team.status !== "draft") || occupied || full} onClick={() => create("planning")}>Prepare planning request</button>
      {occupied && <p>An original request for this team remains unresolved or retained. Recover it before considering new work.</p>}
      {full && <p>This session has reached its retained request limit.</p>}
      <h4>Explicit review evidence</h4>
      <button className="button secondary" disabled={!scope || scope.team.status !== "approved" || listBusy} onClick={() => void readTriggers()}>Load review triggers</button>
      {listBusy && <p role="status">Reading authenticated review evidence…</p>}
      {listBusy && <button className="button secondary" disabled={listRetryBusy} onClick={() => void readTriggers(null, true)}>Retry original trigger read</button>}
      {listError && <p role="alert">{listError}</p>}
      {page && <>
        <p>{page.coverage}</p>
        <p>Recorded triggers: {page.triggerProgress.triggerCount}. These are historical records, not a backlog or completed work count. Decision revision: {page.decisionProgress.revision}.</p>
        <label>Review trigger <select value={chosen} onChange={e => setChosen(e.target.value)}>
          <option value="">Choose exact saved evidence</option>
          {page.entries.map(e => <option key={e.triggerId} value={e.triggerId} disabled={!e.unresolvedSequences.length}>Trigger {e.ordinal} · {e.unresolvedSequences.length} unresolved evidence items</option>)}
        </select></label>
        {page.entries.filter(e => e.triggerId === chosen).map(e => <details key={e.triggerId} open><summary>Selected original evidence</summary>
          <p>Trigger <code>{e.triggerId}</code> · Recorded {e.recordedAt} · Original team revision {e.sourceTeamRevision}</p>
          <ul>{e.evidence.map(item => <li key={item.sequence}>Queue {item.sequence} · {item.reason} · Update <code>{item.updateId}</code> · Event <code>{item.source.eventId}</code> · Command <code>{item.source.commandId}</code></li>)}</ul>
          {e.latestAttempt && <p>Prior attempt {e.latestAttempt.attempt} · Dispatch <code>{e.latestAttempt.dispatchId}</code>. This history does not authorize another turn.</p>}
        </details>)}
        <button className="button secondary" disabled={!chosen || occupied || full || listBusy} onClick={() => create("review")}>Prepare selected review request</button>
        <button className="button secondary" disabled={listBusy || !page.nextCursor} onClick={() => { if (page.nextCursor) void readTriggers(page.nextCursor); }}>Next review trigger page</button>
      </>}
      <h4>Original requests in this app session</h4>
      <p>Recovering status is read-only. Missing status after an app restart cannot restore a native owner or prove that a prior request did not run.</p>
      <button className="button secondary" disabled={cache.statusBusy} onClick={() => void readStatus(api, cache)}>Recover supervisor status</button>
      {cache.statusBusy && <button className="button secondary" disabled={cache.statusRecoveryBusy} onClick={() => void readStatus(api, cache, true)}>Retry status read</button>}
      {cache.statusError && <p role="alert">{cache.statusError}</p>}
      <p role="status" aria-live="polite">{cache.notice}</p>
      {[...cache.originals.values()].map(entry => <RequestCard key={entry.request.commandId} api={api} cache={cache} entry={entry} turn={entry.view ? cache.turns.get(entry.view.requestId) ?? null : null} currentProject={projectId} />)}
      {[...cache.turns.values()].filter(turn => ![...cache.originals.values()].some(e => e.view?.requestId === turn.request.requestId)).map(turn => <article key={turn.request.requestId} aria-label={`Unmatched supervisor turn ${turn.request.requestId}`}><h5>Original request correlation unavailable</h5><TurnDetails turn={turn} /><p>Recover request status before confirming or stopping this turn. Its original command identity is not available here.</p></article>)}
    </>}
  </section>;
}
function RequestCard({ api, cache, entry, turn, currentProject }: { api: Api; cache: Cache; entry: Original; turn: SupervisorTurnView | null; currentProject: string | null; }) {
  const [reviewed, setReviewed] = useState(false), [charge, setCharge] = useState(false);
  const [now, setNow] = useState(Date.now());
  useEffect(() => { const timer = window.setInterval(() => setNow(Date.now()), 1000); return () => window.clearInterval(timer); }, []);
  const id = entry.request.commandId;
  const canConfirm = !!turn && turn.confirmAvailable && !entry.stopIntent && !entry.confirmation && reviewed && (turn.chargeExposure !== "unknown" || charge) && now < turn.expiresAtMs;
  const acknowledged = !!turn?.confirmation;
  return <article aria-labelledby={`supervisor-request-${id}`}>
    <h5 id={`supervisor-request-${id}`}>{entry.request.purpose.type === "planning" ? "Planning request" : "Evidence review request"} · {entry.view ? phaseLabel(entry.view.phase) : "Reply pending or unavailable"}</h5>
    <p>Original command <code>{id}</code> · Project <code>{entry.request.selection.expectedProjectId}</code> · Team <code>{entry.request.selection.expectedTeamId}</code></p>
    {currentProject !== entry.request.selection.expectedProjectId && <p>This request belongs to another project. Controls retain its original identity.</p>}
    <p>Selection revision {entry.request.selection.expectedSelectionRevision} · Team revision {entry.request.expectedTeamRevision}</p>
    {entry.request.purpose.type === "planning" ? <p>Objective revision {entry.request.purpose.expectedObjectiveRevision} · Draft revision {entry.request.purpose.expectedDraftRevision}</p> : <p>Trigger <code>{entry.request.purpose.triggerId}</code> · Decision revision {entry.request.purpose.expectedDecisionRevision}</p>}
    {entry.view && <p>Request <code>{entry.view.requestId}</code> · {entry.view.live ? "Native request remains live or retained." : "Native request is not reported live; this alone does not prove process settlement."}</p>}
    {entry.view?.error && <p role="alert">{entry.view.error}</p>}
    {entry.error && <p role="alert">{entry.error}</p>}
    {!entry.view && <button className="button secondary" disabled={entry.prepareRetryBusy || entry.stopIntent} onClick={() => void prepare(api, cache, entry, true)}>Retry same request</button>}
    <button className="button secondary" disabled={entry.stopRetryBusy || entry.stopConfirmed} onClick={() => void stop(api, cache, entry, entry.stopBusy)}>{entry.stopConfirmed ? "Stop requested" : entry.stopIntent ? "Retry original Stop" : "Stop original request"}</button>
    {entry.stopIntent && !entry.stopConfirmed && <p>Stop intent is retained locally; native acknowledgment is still unavailable.</p>}
    {turn && <>
      <TurnDetails turn={turn} />
      {turn.confirmAvailable && !entry.confirmation && !entry.stopIntent && <>
        <label><input type="checkbox" checked={reviewed} onChange={e => setReviewed(e.target.checked)} /> I reviewed this exact supervisor input and its digests.</label>
        {turn.chargeExposure === "unknown" && <label><input type="checkbox" checked={charge} onChange={e => setCharge(e.target.checked)} /> I acknowledge that charge exposure is unknown for this turn.</label>}
        {now >= turn.expiresAtMs && <p>Confirmation has expired. Recover the original status; an expired input cannot be confirmed here.</p>}
        <button className="button" disabled={!canConfirm} onClick={() => {
          if (!canConfirm) return;
          void confirm(api, cache, entry, { requestId: turn.request.requestId, commandId: crypto.randomUUID(), reviewDigest: turn.reviewDigest, acknowledgeChargeExposure: charge });
        }}>Confirm exact supervisor input</button>
      </>}
      {entry.confirmation && <p>Original confirmation <code>{entry.confirmation.commandId}</code> · {turn.confirmationAcknowledged ? "Durable acknowledgment recorded" : acknowledged ? "Retained by native owner; durable acknowledgment pending" : "Reply pending or unavailable"}</p>}
      {entry.confirmation && !acknowledged && !entry.stopIntent && <button className="button secondary" disabled={entry.confirmRetryBusy} onClick={() => void confirm(api, cache, entry, entry.confirmation!, true)}>Retry same confirmation</button>}
    </>}
  </article>;
}
function TurnDetails({ turn }: { turn: SupervisorTurnView; }) {
  return <div>
    <strong>{phaseLabel(turn.phase)}</strong>
    <p>Run <code>{turn.request.runId}</code> · Dispatch <code>{turn.request.dispatchId}</code> · Profile <code>{turn.request.profileId}</code></p>
    {turn.reviewDigest ? <>
      <p>Input bytes: {turn.inputBytes} · Charge exposure: {turn.chargeExposure} · Confirmation expires {supervisorExpiry(turn.expiresAtMs)}</p>
      <p>{turn.inputRedacted ? "This displayed input is redacted. Digests identify the original input; the preview cannot reconstruct omitted text." : "Exact input preview supplied by the original native owner."}</p>
      <pre aria-label="Supervisor input preview">{turn.inputPreview}</pre>
      <dl><dt>Review digest</dt><dd><code>{turn.reviewDigest}</code></dd><dt>Frame digest</dt><dd><code>{turn.frameDigest}</code></dd><dt>Context hash</dt><dd><code>{turn.request.contextHash}</code></dd></dl>
    </> : <p>Exact input is unavailable because setup did not reach confirmation.</p>}
    {turn.error && <p role="alert">{turn.error}</p>}
    {turn.persistencePending && <p>Persistence is uncertain. Keep the original request and recover its status.</p>}
    <p>Process settlement is unverified. This status does not release a retained request, approve worker writes, or prove dynamic tool availability.</p>
  </div>;
}
