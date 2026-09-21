import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { RefreshCw, ShieldCheck } from "lucide-react";
import { WorkerHistory } from "./WorkerHistory";
import type {
  CoordinatorApi, WorkerTurnConfirmationInput, WorkerTurnConfirmationReceipt,
  WorkerTurnStopInput, WorkerTurnStopReceipt, WorkerTurnView,
} from "@codeswitchos/shared";

export type WorkerTurnsApi = Pick<CoordinatorApi,
  "transport" | "getWorkerTurns" | "confirmWorkerTurn" | "stopWorkerTurn" | "getWorkerHistory">;
type Pending = { kind: "confirm"; input: WorkerTurnConfirmationInput; uncertain: boolean }
  | { kind: "stop"; input: WorkerTurnStopInput; uncertain: boolean };
type Retained = {
  id: number;
  pending: Map<string, Pending>;
  confirmations: Map<string, WorkerTurnConfirmationReceipt>;
  stops: Map<string, WorkerTurnStopReceipt>;
  inFlight: Set<string>;
  epoch: number;
  revision: number;
  notify: () => void;
  subscribe: (listener: () => void) => () => void;
  snapshot: () => number;
};

// These are UI intents, never native frames or authority. Keep their exact IDs
// across navigation, including while an earlier IPC reply is still outstanding.
const retainedByApi = new WeakMap<WorkerTurnsApi, Retained>();
let nextApiId = 0;
function retainedFor(api: WorkerTurnsApi): Retained {
  const existing = retainedByApi.get(api);
  if (existing) return existing;
  const listeners = new Set<() => void>();
  const retained: Retained = {
    id: ++nextApiId,
    pending: new Map(), confirmations: new Map(), stops: new Map(), inFlight: new Set(),
    epoch: 0, revision: 0,
    notify: () => { retained.revision += 1; for (const listener of listeners) listener(); },
    subscribe: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    snapshot: () => retained.revision,
  };
  retainedByApi.set(api, retained);
  return retained;
}
const sameStop = (a: WorkerTurnStopInput, b: WorkerTurnStopInput) =>
  a.commandId === b.commandId && a.dispatchId === b.dispatchId && a.expectedRevision === b.expectedRevision;
const sameConfirmation = (a: WorkerTurnConfirmationInput, b: WorkerTurnConfirmationInput) =>
  sameStop(a, b) && a.reviewDigest === b.reviewDigest && a.acknowledgeChargeExposure === b.acknowledgeChargeExposure;
const finalConfirmation = (receipt: WorkerTurnConfirmationReceipt) =>
  receipt.state === "acknowledged" || receipt.state === "rejected" || receipt.state === "reconciliationRequired";

function acceptConfirmation(cache: Retained, receipt: WorkerTurnConfirmationReceipt): boolean {
  const prior = cache.confirmations.get(receipt.request.commandId);
  const pending = cache.pending.get(receipt.request.commandId);
  if ((prior && !sameConfirmation(prior.request, receipt.request))
    || (pending && (pending.kind !== "confirm" || !sameConfirmation(pending.input, receipt.request)))) return false;
  if (prior && finalConfirmation(prior)) return true;
  cache.confirmations.set(receipt.request.commandId, receipt);
  if (finalConfirmation(receipt)) cache.pending.delete(receipt.request.commandId);
  else cache.pending.set(receipt.request.commandId, { kind: "confirm", input: receipt.request, uncertain: false });
  cache.notify();
  return true;
}
function acceptStop(cache: Retained, receipt: WorkerTurnStopReceipt): boolean {
  const prior = cache.stops.get(receipt.request.commandId);
  const pending = cache.pending.get(receipt.request.commandId);
  if ((prior && !sameStop(prior.request, receipt.request))
    || (pending && (pending.kind !== "stop" || !sameStop(pending.input, receipt.request)))) return false;
  if (!prior) cache.stops.set(receipt.request.commandId, receipt);
  cache.pending.delete(receipt.request.commandId);
  cache.notify();
  return true;
}
const identity = (view: WorkerTurnView) => JSON.stringify([
  view.projectId, view.teamId, view.runId, view.actionId, view.assignmentId, view.assignmentGeneration,
  view.workspaceId, view.approvedPlanRevision, view.approvedPlanHash, view.nativeSessionId,
  view.reviewDigest, view.frameDigest, view.contextManifestHash, view.contextInputHash,
  view.inputPreview, view.inputBytes, view.inputTruncated, view.inputRedacted,
  view.provider, view.accountLabel, view.runtimeVersion, view.chargeExposure, view.chargeDisclosure, view.expiresAtMs,
]);
const phaseText: Record<WorkerTurnView["phase"], string> = {
  waitingConfirmation: "Awaiting your confirmation", confirming: "Saving your confirmation", running: "Turn running",
  stopping: "Stop requested", finished: "Owner finished", expired: "Confirmation expired",
  reconciliationRequired: "Turn needs reconciliation",
};
const confirmationText: Record<WorkerTurnConfirmationReceipt["state"], string> = {
  queued: "Confirmation queued", applying: "Saving confirmation",
  acknowledged: "Consent saved. This does not establish that model input was sent.",
  rejected: "Confirmation was rejected; no new permission was granted.",
  reconciliationRequired: "Confirmation outcome needs reconciliation. The turn will not be replayed here.",
};
const stopText: Record<WorkerTurnStopReceipt["state"], string> = {
  requested: "Stop requested. This does not prove the process or its effects have stopped.",
  alreadyEnded: "The turn owner has already ended. Its effects remain recorded separately.",
  reconciliationRequired: "Stop outcome needs reconciliation. No turn will be recreated.",
};

export function WorkerTurns({ api }: { api: WorkerTurnsApi }) {
  return <div key={retainedFor(api).id} className="tool-approvals">
    <WorkerTurnsView api={api} />
    <WorkerHistory api={api} />
  </div>;
}

function WorkerTurnsView({ api }: { api: WorkerTurnsApi }) {
  const cache = retainedFor(api);
  useSyncExternalStore(cache.subscribe, cache.snapshot);
  const [views, setViews] = useState<WorkerTurnView[]>([]);
  const [failure, setFailure] = useState<string | null>(null);
  const [commandFailure, setCommandFailure] = useState<string | null>(null);
  const [ready, setReady] = useState(false);
  const [refresh, setRefresh] = useState(0);
  const [clock, setClock] = useState(Date.now());
  const [acknowledgments, setAcknowledgments] = useState<Record<string, boolean>>({});
  const current = useRef(new Map<string, WorkerTurnView>());
  const owner = useRef({ active: true, api });

  useEffect(() => {
    const lifetime = { active: true, api };
    owner.current = lifetime;
    return () => { lifetime.active = false; };
  }, [api]);

  useEffect(() => {
    if (api.transport !== "native") return;
    const timer = setInterval(() => setClock(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [api]);

  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const poll = async () => {
      const epoch = cache.epoch;
      try {
        const incoming = await api.getWorkerTurns();
        if (!active) return;
        // An older read must not overwrite a newly submitted/acknowledged intent.
        if (epoch === cache.epoch) {
          const merged = new Map<string, WorkerTurnView>();
          for (const view of incoming) {
            const prior = current.current.get(view.dispatchId);
            const identityChanged = prior && identity(prior) !== identity(view);
            const older = prior && view.revision < prior.revision;
            merged.set(view.dispatchId, identityChanged || older ? {
              ...prior, live: view.live, confirmAvailable: false,
              stopAvailable: view.live && view.stopAvailable,
              error: identityChanged ? "reviewChanged" : prior.error,
            } : view);
            for (const receipt of view.confirmations) if (receipt.request.dispatchId === view.dispatchId) acceptConfirmation(cache, receipt);
            for (const receipt of view.stops) if (receipt.request.dispatchId === view.dispatchId) acceptStop(cache, receipt);
          }
          // Keep facts visible after eviction; absence cannot restore a live owner.
          for (const [id, prior] of current.current) if (!merged.has(id)) {
            merged.set(id, { ...prior, live: false, confirmAvailable: false, stopAvailable: false });
          }
          current.current = merged;
          setViews([...merged.values()]); setReady(true); setFailure(null); setClock(Date.now());
        }
      } catch {
        if (active) setFailure("Turn status could not be refreshed. Run is unavailable until status is checked again. You can still request Stop for a known owner.");
      }
      if (active) timer = setTimeout(() => void poll(), 750);
    };
    void poll();
    return () => { active = false; clearTimeout(timer); };
  }, [api, cache, refresh]);

  const submit = async (pending: Pending) => {
    const { input, kind } = pending;
    const slot = `${input.dispatchId}:${kind}`;
    if (cache.inFlight.has(slot)) return;
    const lifetime = owner.current;
    cache.pending.set(input.commandId, { ...pending, uncertain: false });
    cache.inFlight.add(slot); cache.epoch += 1; cache.notify();
    try {
      if (kind === "confirm") {
        const receipt = await api.confirmWorkerTurn(pending.input);
        if (!sameConfirmation(receipt.request, pending.input) || !acceptConfirmation(cache, receipt)) throw new Error("Mismatched confirmation");
      } else {
        const receipt = await api.stopWorkerTurn(pending.input);
        if (!sameStop(receipt.request, pending.input) || !acceptStop(cache, receipt)) throw new Error("Mismatched stop");
      }
      if (lifetime.active) setCommandFailure(null);
    } catch {
      // A newer status receipt may already have reconciled this exact IPC call.
      if (cache.pending.has(input.commandId)) cache.pending.set(input.commandId, { ...pending, uncertain: true });
      if (lifetime.active) setCommandFailure("The command response is unknown. Check status or retry the exact saved request; do not create another turn.");
    } finally {
      cache.inFlight.delete(slot); cache.epoch += 1; cache.notify();
      if (lifetime.active) setRefresh((value) => value + 1);
    }
  };

  if (api.transport !== "native") return <section className="empty-panel">
    <h2>Native turn confirmation</h2><p>Open the desktop app to review an actual retained native turn. Browser preview cannot prepare or run one.</p>
  </section>;

  return <section className="tool-approvals" aria-labelledby="worker-turn-heading">
    <div className="recovery-heading"><div><h2 id="worker-turn-heading">Native turn confirmation</h2>
      <p>Review the retained input for one turn. Confirmation does not authorize later turns or tool effects.</p></div>
      <button className="button secondary" onClick={() => setRefresh((value) => value + 1)}><RefreshCw size={15} aria-hidden /> Refresh turns</button>
    </div>
    {failure && <p className="error-banner" role="alert">{failure}</p>}
    {commandFailure && <p className="error-banner" role="alert">{commandFailure}</p>}
    {!ready && !failure && <p role="status">Loading retained turns…</p>}
    {ready && views.length === 0 && <div className="empty-panel"><ShieldCheck size={26} aria-hidden />
      <h3>No retained native turns</h3><p>A turn appears only after trusted setup retains its exact input. Opening this view starts no work.</p>
    </div>}
    {views.map((view) => {
      const pending = [...cache.pending.values()].filter((entry) => entry.input.dispatchId === view.dispatchId);
      const confirmations = [...cache.confirmations.values()].filter((entry) => entry.request.dispatchId === view.dispatchId);
      const stops = [...cache.stops.values()].filter((entry) => entry.request.dispatchId === view.dispatchId);
      const confirming = cache.inFlight.has(`${view.dispatchId}:confirm`);
      const stopping = cache.inFlight.has(`${view.dispatchId}:stop`);
      const acknowledged = confirmations.some((entry) => entry.state === "acknowledged");
      const stopped = stops.some((entry) => entry.cancellationRequested || entry.state !== "requested");
      const savedAcknowledgment = pending.find((entry) => entry.kind === "confirm");
      const checked = savedAcknowledgment?.kind === "confirm" ? savedAcknowledgment.input.acknowledgeChargeExposure
        : confirmations.find((entry) => entry.state === "acknowledged")?.request.acknowledgeChargeExposure
          ?? acknowledgments[`${view.dispatchId}:${view.reviewDigest}`] ?? false;
      const available = view.live && view.confirmAvailable && view.phase === "waitingConfirmation" && !view.error
        && view.expiresAtMs > clock && !view.inputTruncated && view.chargeExposure !== "metered"
        && !failure && !acknowledged && !stopped && pending.length === 0 && !confirming && !stopping;
      return <article className="tool-turn" key={view.dispatchId}>
        <header><h3>{view.title}</h3><span>{view.live ? phaseText[view.phase] : "Saved turn · no live owner"}</span></header>
        <p>{view.provider === "codex" ? "Codex" : "Claude Code"} · {view.runtimeVersion} · {view.accountLabel ?? "Account label unavailable"}</p>
        <div className="tool-review"><h4>Retained turn input</h4><pre>{view.inputPreview}</pre>
          <p>{view.inputBytes.toLocaleString()} input bytes</p>
          {view.inputRedacted && <p>Sensitive values are redacted in this review. The digest binds the original retained input.</p>}
          {view.inputTruncated && <p role="alert">The full input cannot be reviewed here. This turn cannot be confirmed.</p>}
        </div>
        <h4>Charge disclosure</h4><p>{view.chargeDisclosure}</p>
        {view.chargeExposure === "metered" && <p>Metered execution is unavailable.</p>}
        {view.chargeExposure === "unknown" && view.live && view.phase === "waitingConfirmation" && <label>
          <input type="checkbox" checked={checked} disabled={pending.length > 0 || confirming || acknowledged}
            onChange={(event) => setAcknowledgments((old) => ({ ...old, [`${view.dispatchId}:${view.reviewDigest}`]: event.target.checked }))} />
          I acknowledge unknown charge exposure for this exact turn.
        </label>}
        <details><summary>Exact turn identifiers</summary><dl className="tool-review">
          {Object.entries({ Project: view.projectId, Team: view.teamId, Assignment: view.assignmentId,
            "Assignment generation": view.assignmentGeneration, "Approved plan revision": view.approvedPlanRevision,
            "Approved plan hash": view.approvedPlanHash, Workspace: view.workspaceId, Run: view.runId,
            Action: view.actionId, Dispatch: view.dispatchId, "Native session": view.nativeSessionId,
            "Frame digest": view.frameDigest, "Review digest": view.reviewDigest,
            "Context manifest hash": view.contextManifestHash, "Context input hash": view.contextInputHash,
          }).map(([label, value]) => <div key={label}><dt>{label}</dt><dd><code>{value}</code></dd></div>)}
        </dl></details>
        {view.error && <p role="alert">This turn needs reconciliation. Its recorded input cannot be replaced here.</p>}
        {view.expiresAtMs <= clock && <p>Confirmation expired. No turn will be recreated.</p>}
        {confirmations.map((receipt) => <p role="status" key={receipt.request.commandId}>{confirmationText[receipt.state]}</p>)}
        {stops.map((receipt) => <p role="status" key={receipt.request.commandId}>{stopText[receipt.state]}</p>)}
        {pending.filter((entry) => entry.uncertain).map((entry) => {
          const retryAvailable = view.live && (entry.kind === "stop" || entry.input.reviewDigest === view.reviewDigest);
          return <div className="tool-retry" key={entry.input.commandId}>
            <p>{entry.kind === "confirm" ? "Confirmation" : "Stop"} result is unknown. {retryAvailable ? "Retry keeps the original request and command ID." : "The original owner is unavailable; reconciliation is required."}</p>
            {retryAvailable && <button className="button secondary" disabled={cache.inFlight.has(`${view.dispatchId}:${entry.kind}`)}
              onClick={() => void submit(entry)}>{entry.kind === "confirm" ? "Retry same confirmation" : "Retry same Stop"}</button>}
          </div>;
        })}
        <div className="tool-actions">
          {view.live && view.phase === "waitingConfirmation" && <button className="button primary"
            disabled={!available || (view.chargeExposure === "unknown" && !checked)}
            onClick={() => void submit({ kind: "confirm", uncertain: false, input: {
              dispatchId: view.dispatchId, expectedRevision: view.revision, reviewDigest: view.reviewDigest,
              commandId: crypto.randomUUID(), acknowledgeChargeExposure: checked,
            } })}>Run this turn</button>}
          {view.live && view.stopAvailable && <button className="button secondary" disabled={stopping || stopped || pending.some((entry) => entry.kind === "stop")}
            onClick={() => void submit({ kind: "stop", uncertain: false, input: {
              dispatchId: view.dispatchId, expectedRevision: view.revision, commandId: crypto.randomUUID(),
            } })}>Stop</button>}
        </div>
      </article>;
    })}
    {[...cache.pending.values()].filter((entry) => !views.some((view) => view.dispatchId === entry.input.dispatchId)).map((entry) =>
      <p role="status" key={entry.input.commandId}>A saved {entry.kind === "confirm" ? "confirmation" : "Stop"} request awaits its owner’s status. It will not be replayed automatically.</p>)}
  </section>;
}
