import { useEffect, useState } from "react";
import { WorkerQualification } from "./WorkerQualification";
import { WorkerToolScope, WorkerToolScopeRecovery } from "./WorkerToolScope";
import type { ToolScopeApi } from "./worker-tool-scope-owner";
import type { CoordinatorApi, PrepareAssignmentWorkerRequest, WorkerLaunchView, WorkerRequestView } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getWorkerLaunches" | "prepareWorkerTurn" | "getWorkerQualification"> & ToolScopeApi;
type Pending = { request: PrepareAssignmentWorkerRequest; inFlight: boolean };
type Retained = { pending: Map<string, Pending>; receipts: Map<string, WorkerRequestView>; epoch: number };
const retained = new WeakMap<Api, Retained>();
function requests(api: Api) {
  let entries = retained.get(api);
  if (!entries) { entries = { pending: new Map(), receipts: new Map(), epoch: 0 }; retained.set(api, entries); }
  return entries;
}
const phaseOrder: Record<WorkerRequestView["phase"], number> = {
  queued: 0, preparing: 1, confirmation: 2, ended: 3, reconciliationRequired: 4,
};
function remember(cache: Retained, receipt: WorkerRequestView) {
  const prior = cache.receipts.get(receipt.request.jobId);
  if (prior && !same(prior.request, receipt.request)) throw new Error("different owner request");
  const latest = prior && phaseOrder[prior.phase] > phaseOrder[receipt.phase] ? prior : receipt;
  cache.receipts.set(receipt.request.jobId, latest);
  return latest;
}
function same(a: PrepareAssignmentWorkerRequest, b: PrepareAssignmentWorkerRequest) {
  return a.commandId === b.commandId && a.jobId === b.jobId && a.expectedJobRevision === b.expectedJobRevision;
}

/** Preparation creates a retained preview; sending it requires separate consent. */
export function WorkerLaunches({ api, projectId = null }: { api: Api; projectId?: string | null }) {
  const [views, setViews] = useState<WorkerLaunchView[]>([]);
  const [fresh, setFresh] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [, redraw] = useState(0);
  const cache = requests(api);
  const pending = cache.pending;
  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      const began = cache.epoch;
      try {
        const next = await api.getWorkerLaunches();
        if (!active || began !== cache.epoch) return;
        const merged = next.map(view => {
          if (view.request) remember(cache, view.request);
          const saved = cache.receipts.get(view.jobId);
          const exact = pending.get(view.jobId);
          if (exact && saved && same(exact.request, saved.request)) pending.delete(view.jobId);
          return saved ? { ...view, preparationAvailable: false, request: saved } : view;
        });
        setViews(merged); setFresh(true);
      } catch { if (active && began === cache.epoch) { setFresh(false); setError("Worker preparation status could not be refreshed."); } }
      finally { if (active) timer = setTimeout(poll, 750); }
    };
    void poll();
    return () => { active = false; clearTimeout(timer); };
  }, [api, cache, pending]);

  const prepare = async (view: WorkerLaunchView) => {
    if (cache.receipts.has(view.jobId)) return;
    const old = pending.get(view.jobId);
    if (old?.inFlight || (!old && (!fresh || !view.preparationAvailable))) return;
    const entry = old ?? { request: { jobId: view.jobId, expectedJobRevision: view.expectedJobRevision, commandId: crypto.randomUUID() }, inFlight: false };
    cache.epoch += 1;
    entry.inFlight = true; pending.set(view.jobId, entry); redraw(v => v + 1); setError(null);
    try {
      const receipt = await api.prepareWorkerTurn(entry.request);
      if (!same(receipt.request, entry.request)) throw new Error("different request");
      const saved = remember(cache, receipt);
      pending.delete(view.jobId);
      cache.epoch += 1;
      setViews(previous => previous.map(current => current.jobId === view.jobId
        ? { ...current, preparationAvailable: false, request: saved } : current));
      // This is a command receipt, not a fresh owner snapshot. Polling alone
      // controls preparation availability; never restore it from a late reply.
    } catch { setError("The preparation reply is uncertain. Retry the original request; a second worker will not be queued."); }
    finally { entry.inFlight = false; redraw(v => v + 1); }
  };

  if (api.transport !== "native") return null;
  return <section className="workspace-preparation-panel" aria-label="Prepare worker input">
    <h2>Prepare worker input</h2>
    <p>Prepare a turn in a ready workspace, then review and confirm its exact input below. Preparation starts no model inference.</p>
    <WorkerToolScopeRecovery api={api} />
    {error && <p role="alert">{error}</p>}
    {!views.length && <p>Prepare an approved assignment in Managed workspaces first. Provider qualification is required before a turn can be prepared.</p>}
    {views.map(view => {
      const entry = pending.get(view.jobId);
      return <article key={view.jobId}>
        <p>Workspace job <code>{view.jobId}</code></p>
        <WorkerQualification api={api} jobId={view.jobId} jobRevision={view.expectedJobRevision} />
        <WorkerToolScope api={api} jobId={view.jobId} jobRevision={view.expectedJobRevision} projectId={projectId} />
        {view.request ? <p>Request state: {view.request.phase}. {view.request.dispatchId && <>Turn <code>{view.request.dispatchId}</code>.</>} {view.request.error}</p> : <>
          {view.reason && <p>{view.reason}</p>}
          <button className="secondary-button" disabled={Boolean(entry?.inFlight) || (!entry && (!fresh || !view.preparationAvailable))} onClick={() => void prepare(view)}>
            {entry?.inFlight ? "Preparing input…" : entry ? "Retry exact preparation" : "Prepare turn for review"}
          </button>
        </>}
      </article>;
    })}
  </section>;
}
