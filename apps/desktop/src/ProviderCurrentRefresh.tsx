import { useEffect, useRef, useSyncExternalStore } from "react";
import type { CoordinatorApi } from "@codeswitchos/shared";
import { providerInspectionOwner, type ProviderInspectionOwner } from "./provider-current-owner";
export function ProviderCurrentRefresh({ api, onReady }: { api: CoordinatorApi; onReady: () => Promise<void> }) {
  const previous = useRef<ProviderInspectionOwner | undefined>(undefined);
  const owner = providerInspectionOwner(api, previous.current); previous.current = owner;
  useSyncExternalStore(owner.subscribe, owner.snapshot);
  const task = owner.task, notified = useRef<object | null>(null), ready = useRef(onReady); ready.current = onReady;
  useEffect(() => { void owner.refresh(); }, [owner]);
  useEffect(() => {
    if (task && task !== notified.current && task.view?.joined && task.view.revision != null && !task.view.error && !task.view.stopped && !task.stopRequested && owner.current(api)) {
      notified.current = task; void ready.current();
    }
  }, [owner, api, task, task?.view]);
  if (!api.providerCurrent && !owner.retained && owner.rows.length === 0) return null;
  return <section className="card" aria-label="Current provider metadata inspection">
    <h3>Refresh current provider state</h3>
    <p>Recheck saved provider records after recovery. This does not sign in, run a provider, or upgrade stored data.</p>
    {!owner.current(api) && owner.retained && <p role="status">The native source changed. Original status, Stop and acknowledgment remain available.</p>}
    <button className="button secondary" disabled={!owner.canStart(api)} onClick={() => owner.start(api)}>Inspect current provider state</button>
    <button className="button secondary" disabled={owner.refreshing || owner.retained} onClick={() => void owner.refresh()}>List retained inspections</button>
    {task && !task.acknowledged && <>
      <p role="status">{task.view?.joined ? task.view.error || task.view.stopped || !owner.current(api) ? "Inspection finished without current readiness." : `Current metadata revision ${task.view.revision} was inspected.` : "Inspecting the original saved records…"}</p>
      <button className="button secondary" disabled={task.polling} onClick={() => void owner.inspect()}>Inspect original metadata status</button>
      {!task.view?.joined && <button className="button secondary" disabled={task.stopping} onClick={() => void owner.stop()}>Stop metadata inspection</button>}
      {task.view?.joined && task.view.publication && <button className="button secondary" disabled={task.acknowledging} onClick={() => void owner.acknowledge()}>Dismiss completed inspection</button>}
    </>}
    {!owner.retained && owner.rows.length > 0 && <ul>{owner.rows.map(original => <li key={original.requestId}>
      <button className="button secondary" disabled={!owner.canRecover} onClick={() => owner.recover(original.requestId)}>Inspect retained request {original.requestId}</button>
    </li>)}</ul>}
    {(task?.error || owner.error) && <p role="alert">{task?.error || owner.error}</p>}
  </section>;
}
