import { useId, useRef, useSyncExternalStore } from "react";
import type { CoordinatorApi, ManagedRuntimeProbeView, StartManagedRuntimeProbeRequest, StopManagedRuntimeProbeRequest, WorkspaceExecutorView, WorkspacePreparationView } from "@codeswitchos/shared";
import { retainProbeView, sameProbeRequest, uuid, validateProbeView } from "./managed-probe-validation";

type Api = Pick<CoordinatorApi, "transport" | "startManagedRuntimeProbe" | "stopManagedRuntimeProbe" | "getManagedRuntimeProbe">;
type Start = { request: StartManagedRuntimeProbeRequest; inFlight: boolean; resolved: boolean; rearmRevision: number | null };
type Stop = { request: StopManagedRuntimeProbeRequest; inFlight: boolean; acknowledged: boolean };
type Entry = {
  job: WorkspacePreparationView; start: Start | null; stop: Stop | null; view: ManagedRuntimeProbeView | null;
  epoch: number; readSerial: number; reading: boolean; checkedScope: string | null;
  error: "read" | "start" | "stop" | null;
};
type Cache = { version: number; jobs: Map<string, Entry>; listeners: Set<() => void> };
const retained = new WeakMap<Api, Cache>();
const MAX_JOBS = 64;
function cacheFor(api: Api) {
  let cache = retained.get(api);
  if (!cache) { cache = { version: 0, jobs: new Map(), listeners: new Set() }; retained.set(api, cache); }
  return cache;
}
function notify(cache: Cache) { cache.version += 1; cache.listeners.forEach(listener => listener()); }
function jobKey(job: WorkspacePreparationView) {
  return JSON.stringify([job.jobId, job.projectId, job.teamId, job.workspaceId, job.request.assignmentId,
    job.request.assignmentGeneration, job.request.approvedPlanRevision, job.request.approvedPlanHash, job.request.selection.expectedSelectionRevision]);
}
function entryFor(cache: Cache, job: WorkspacePreparationView) {
  const previous = cache.jobs.get(job.jobId);
  if (previous) {
    if (jobKey(previous.job) !== jobKey(job)) throw new Error("Different original job");
    if (job.revision > previous.job.revision) previous.job = structuredClone(job);
    return previous;
  }
  if (cache.jobs.size >= MAX_JOBS || ![job.jobId, job.projectId, job.teamId, job.workspaceId, job.request.assignmentId].every(uuid)) throw new Error("Bounded job unavailable");
  const entry: Entry = { job: structuredClone(job), start: null, stop: null, view: null,
    epoch: 0, readSerial: 0, reading: false, checkedScope: null, error: null };
  cache.jobs.set(job.jobId, entry);
  return entry;
}
function remember(entry: Entry, incoming: ManagedRuntimeProbeView, job: WorkspacePreparationView) {
  const view = validateProbeView(incoming, job);
  if (entry.start && !sameProbeRequest(entry.start.request, view.request)) throw new Error("Different original intent");
  const current = retainProbeView(entry.view, view, entry.start && !entry.start.resolved ? entry.start.rearmRevision : null);
  entry.view = current;
  if (current === view && entry.start && sameProbeRequest(entry.start.request, current.request)) {
    // A read may return the old interrupted revision before an in-flight retry
    // reserves its lane. It must not consume that explicit rearm operation.
    const awaitingRearm = entry.start.rearmRevision !== null && current.controlRevision <= entry.start.rearmRevision
      && current.history === null && !current.live;
    if (!awaitingRearm) entry.start.resolved = true;
  }
  if (entry.stop && current.history?.stopCommandId === entry.stop.request.commandId) entry.stop.acknowledged = true;
  return current === view;
}
const phaseText: Record<ManagedRuntimeProbeView["phase"], string> = {
  preparing: "Preparing the fixed probe", queued: "Probe queued with the retained workspace owner", running: "Probe owner is running",
  stopping: "Stop requested; waiting for the owner", persistencePending: "A durable acknowledgment is pending",
  ended: "Probe owner ended", interrupted: "Probe owner interrupted", history: "Saved historical probe",
};
const labels = { readOnly: "Read only", workspaceWrite: "Workspace write", fullAccess: "Full access", unknown: "Unknown" };
function SavedProbe({ view }: { view: ManagedRuntimeProbeView }) {
  const h = view.history;
  const r = h?.record;
  return <>
    <p><strong>{phaseText[view.phase]}</strong> · control revision {view.controlRevision}</p>
    <p>Probe <code>{view.request.probeId}</code> · Start request <code>{view.request.commandId}</code>.</p>
    {view.stopRequested && <p>Stop is requested. This does not prove that descendants or workspace effects have ended.</p>}
    {view.persistencePending && <p>Persistence is unresolved. Retain this request and check its saved status; no replacement probe will be launched.</p>}
    {view.issue && <p>Probe ownership or saved evidence needs attention. Refresh status and inspect workspace recovery.</p>}
    {h ? <>
      <p>Original project <code>{h.binding.projectId}</code> · team <code>{h.binding.teamId}</code>.</p>
      <p>Assignment <code>{h.binding.assignmentId}</code>, generation {h.binding.assignmentGeneration}; approved plan revision {h.binding.approvedPlanRevision}; job revision {h.binding.jobRevision}.</p>
      <p>Originating core <code>{h.originatingCore}</code>, generation {h.originatingGeneration}. Historical facts do not establish current eligibility.</p>
      {h.stopCommandId && <p>Saved Stop request <code>{h.stopCommandId}</code> · authorization revision {h.authorizationRevision}.</p>}
      {!r && <p>The explicit intent is saved. No native probe observation has been recorded.</p>}
      {r && <>
        <p>Observation revision {r.revision} · {r.phase}. Fixed frames written: {r.writtenFrames}/{r.frameCount}; responses recorded: {r.responseCount}/4.</p>
        <p>Observed output: {r.stdoutBytes} stdout bytes and {r.stderrBytes} stderr bytes. Raw provider output is not shown.</p>
        {r.lifecycleId && <p>Lifecycle <code>{r.lifecycleId}</code> remains fenced. Workspace reconciliation is required before further use.</p>}
        {r.terminal && <p>Native process terminal recorded ({r.terminal.reason}); exit code {r.terminal.exitCode ?? "unavailable"}. Descendant quiescence and workspace reconciliation remain unverified.</p>}
        {r.fault && <p>The probe recorded an incomplete or changed condition: {r.fault}.</p>}
        {r.facts ? <>
          <h5>Partial observed facts</h5>
          <p>Reported authentication: {r.facts.authentication}; reported account mode: {r.facts.authMode}. The two account reports matched.</p>
          <p>Reported sandbox: {labels[r.facts.configuration.sandbox]}; approval setting: {r.facts.configuration.approval}; model provider: {r.facts.configuration.modelProvider}.</p>
          <p>Workspace network setting: {r.facts.configuration.workspaceNetworkAccess === null ? "unknown" : r.facts.configuration.workspaceNetworkAccess ? "enabled (reported)" : "disabled (reported)"}.</p>
          <p>Model requests sent: 0. Credential precedence, billing and effective containment remain unverified. File measurements do not prove which bytes executed.</p>
        </> : <p>No complete typed account/configuration observation was recorded.</p>}
      </>}
    </> : <p>No durable probe history is available in this owner snapshot.</p>}
  </>;
}

/** Navigation does not own the request. No mount, refresh or retry reconstructs a native owner. */
export function ManagedRuntimeProbe({ api, job, ownerFresh, selectionKey }: {
  api: Api; job: WorkspaceExecutorView; ownerFresh: boolean; selectionKey: string | null;
}) {
  const cache = cacheFor(api);
  useSyncExternalStore(listener => { cache.listeners.add(listener); return () => { cache.listeners.delete(listener); }; }, () => cache.version);
  const instance = useId();
  const baseScope = JSON.stringify([jobKey(job.job), job.job.revision, job.revision, job.phase, job.live, job.cancellationRequested, ownerFresh, selectionKey]);
  const navigation = useRef({ cache, baseScope, version: 0 });
  if (navigation.current.cache !== cache || navigation.current.baseScope !== baseScope) {
    navigation.current = { cache, baseScope, version: navigation.current.version + 1 };
  }
  // A remount or away-and-back selection requires a fresh explicit read, even
  // when every durable job field happens to retain its previous value.
  const scope = `${instance}:${navigation.current.version}:${baseScope}`;
  const current = useRef(scope); current.current = scope;
  const entry = cache.jobs.get(job.job.jobId);
  const exact = !entry || jobKey(entry.job) === jobKey(job.job);
  const full = !entry && cache.jobs.size >= MAX_JOBS;
  const eligible = exact && !full && selectionKey !== null && ownerFresh && job.live && job.phase === "ready"
    && !job.cancellationRequested && job.job.status === "prepared" && job.job.stage === "prepared"
    && [job.job.jobId, job.job.projectId, job.job.teamId, job.job.workspaceId, job.job.request.assignmentId].every(uuid);
  const checked = entry?.checkedScope === scope;
  const pendingStart = entry?.start && !entry.start.resolved;
  const pendingStop = entry?.stop && !entry.stop.acknowledged;
  const request = entry?.view?.request ?? entry?.start?.request;
  const preIntentRetry = Boolean(entry?.view?.retryableBeforeIntent && !entry.stop);
  const otherStop = entry?.view?.history?.stopCommandId && entry.view.history.stopCommandId !== entry.stop?.request.commandId;

  const read = async () => {
    if (api.transport !== "native" || !exact || full || entry?.reading) return;
    let target: Entry;
    try { target = entryFor(cache, job.job); } catch { return; }
    const epoch = target.epoch; const serial = ++target.readSerial;
    target.reading = true; target.checkedScope = null; target.error = null; notify(cache);
    try {
      const view = await api.getManagedRuntimeProbe({ jobId: job.job.jobId });
      if (target.epoch !== epoch || target.readSerial !== serial) return;
      if (view) {
        if (!remember(target, view, job.job)) throw new Error("Stale saved observation");
      } else if (target.view) throw new Error("Saved history cannot disappear");
      // A pending identity is retained on a null read. Only a new explicit retry
      // may resend it, and only while this exact owner/selection remains current.
      if (current.current === scope) target.checkedScope = scope;
    } catch { if (target.epoch === epoch && target.readSerial === serial) target.error = "read"; }
    finally { if (target.readSerial === serial) target.reading = false; notify(cache); }
  };
  const start = async () => {
    if (api.transport !== "native" || !eligible || !entry || !checked || entry.reading || entry.start?.inFlight || entry.stop
      || (entry.view && !preIntentRetry) || (entry.start?.resolved && !preIntentRetry)) return;
    const target = entry;
    // The fresh no-intent proof permits only this original identity, including
    // when an earlier Preparing response had resolved the first Start reply.
    const start = target.start ?? { request: target.view?.request ?? { commandId: crypto.randomUUID(), probeId: crypto.randomUUID(), jobId: job.job.jobId, expectedJobRevision: job.job.revision }, inFlight: false, resolved: false, rearmRevision: null };
    if (start.request.expectedJobRevision !== job.job.revision || (target.view && !sameProbeRequest(start.request, target.view.request))) return;
    start.rearmRevision = preIntentRetry ? target.view!.controlRevision : null;
    target.start = start; start.resolved = false; start.inFlight = true;
    target.checkedScope = null; target.error = null; target.epoch += 1; notify(cache);
    try {
      const view = await api.startManagedRuntimeProbe(start.request);
      if (!sameProbeRequest(view.request, start.request)) throw new Error("Mismatched start");
      remember(target, view, target.job);
    } catch { if (!start.resolved) target.error = "start"; }
    finally { start.inFlight = false; target.checkedScope = null; target.epoch += 1; notify(cache); }
  };
  const stop = async () => {
    if (api.transport !== "native" || !exact || !entry || !request || entry.view?.phase === "history" || entry.stop?.inFlight || entry.stop?.acknowledged || otherStop) return;
    if (entry.stop && (!checked || entry.reading)) return;
    const target = entry;
    const stop = target.stop ?? { request: { commandId: crypto.randomUUID(), jobId: request.jobId, probeId: request.probeId }, inFlight: false, acknowledged: false };
    target.stop = stop; stop.inFlight = true; target.checkedScope = null; target.error = null; target.epoch += 1; notify(cache);
    try {
      const view = await api.stopManagedRuntimeProbe(stop.request);
      if (view.request.jobId !== stop.request.jobId || view.request.probeId !== stop.request.probeId) throw new Error("Mismatched stop");
      remember(target, view, target.job);
      if (!stop.acknowledged) target.error = "stop";
    } catch { target.error = "stop"; }
    finally { stop.inFlight = false; target.checkedScope = null; target.epoch += 1; notify(cache); }
  };
  if (api.transport !== "native") return null;
  return <section className="managed-probe" aria-label="Managed runtime probe">
    <h4>Managed runtime probe</h4>
    <p>Explicit fixed Codex account/configuration check in this held workspace. It starts a native process, sends zero model requests, and grants no qualification or enrollment.</p>
    <p>Job <code>{job.job.jobId}</code> · original project <code>{job.job.projectId}</code> · assignment <code>{job.job.request.assignmentId}</code>, generation {job.job.request.assignmentGeneration}.</p>
    <p>Native startup can have effects. Even a completed observation leaves the workspace fenced for reconciliation.</p>
    {!eligible && <p>Starting is unavailable: select this current approved Codex assignment with a fresh retained workspace owner. Saved metadata cannot restore ownership; an ended or uncertain workspace needs reconciliation.</p>}
    {full && <p>The 64-job retained-request limit is reached. Saved requests remain retained; no new probe can start from this view.</p>}
    {!exact && <p role="alert">The job identity changed. Its saved probe cannot be used for this selection.</p>}
    {exact && entry?.error && <p role="alert">{entry.error === "read" ? "Saved probe status could not be verified. Earlier evidence and request identities are retained."
      : entry.error === "start" ? "The Start reply is uncertain. Check saved probe status before retrying the original request."
      : "The Stop acknowledgment is uncertain. Check saved probe status before retrying the original Stop request."}</p>}
    <button className="secondary-button" disabled={!exact || full || entry?.reading} onClick={() => void read()}>{entry?.reading ? "Checking probe status…" : "Check saved probe status"}</button>
    {exact && (!entry?.view || preIntentRetry) && <>
      {checked && <p>{preIntentRetry ? "The latest authenticated read found no saved intent for this interrupted request. Only an explicit retry of its original IDs is available." : "No saved probe intent was found for this job. This is a read result, not proof of native readiness."}</p>}
      <button className="secondary-button" disabled={!eligible || !checked || Boolean(entry?.reading || entry?.start?.inFlight || entry?.stop)} onClick={() => void start()}>
        {entry?.start?.inFlight ? "Starting probe…" : preIntentRetry ? "Retry original pre-intent Start" : pendingStart ? "Retry exact probe Start" : "Start fixed zero-model probe"}
      </button>
    </>}
    {exact && request && <>
      {pendingStart && <p>Retained Start request <code>{request.commandId}</code> · probe <code>{request.probeId}</code>. No replacement identity will be created.</p>}
      {(entry?.view?.live || pendingStart || pendingStop) && !entry?.stop?.acknowledged && !otherStop && <button className="secondary-button"
        disabled={entry?.view?.phase === "history" || Boolean(entry?.stop?.inFlight) || Boolean(entry?.stop && (!checked || entry.reading))} onClick={() => void stop()}>
        {entry?.stop?.inFlight ? "Requesting probe Stop…" : pendingStop ? "Retry exact probe Stop" : "Stop probe"}
      </button>}
      {pendingStop && <p>Retained Stop request <code>{entry!.stop!.request.commandId}</code>. An in-memory Stop request does not establish a durable acknowledgment or completed cleanup.</p>}
      {pendingStop && entry?.view?.phase === "history" && <p>The originating live owner is unavailable. Historical records cannot recreate a Stop lane; workspace reconciliation is required.</p>}
      {otherStop && pendingStop && <p>A different saved Stop request already exists. The retained request will not be replaced or automatically resent.</p>}
      {entry?.stop?.acknowledged && <p>The original Stop request is saved. Native cleanup and workspace reconciliation remain separate.</p>}
    </>}
    {exact && entry?.view && <SavedProbe view={entry.view} />}
    <p><strong>Execution and native qualification remain unavailable.</strong></p>
  </section>;
}
