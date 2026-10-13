import { useEffect, useRef, useSyncExternalStore } from "react";
import type { AppSnapshot, CoordinatorApi } from "@codeswitchos/shared";
import { simulationOwner, type SimulationOwner } from "./simulation-command-owner";
export function SimulationRecovery({ api, onSnapshot }: { api: CoordinatorApi; onSnapshot: (snapshot: AppSnapshot) => void }) {
  const previous=useRef<SimulationOwner|undefined>(undefined);const owner=simulationOwner(api,previous.current);previous.current=owner;
  useSyncExternalStore(owner.subscribe,owner.snapshot);
  const task=owner.task, result=task?.view, callback=useRef(onSnapshot);callback.current=onSnapshot;
  useEffect(()=>{void owner.refresh();},[owner]);
  useEffect(()=>{
    if(task && result?.joined && !task.incorporated){
      if(result.snapshot && owner.current(api))callback.current(structuredClone(result.snapshot));
      // This effect runs only after the exact joined result has been rendered.
      // Acknowledgment below belongs solely to this local metadata owner.
      owner.incorporate(task);
    }
  },[owner,api,task,result]);
  useEffect(()=>{
    if(task?.incorporated && result?.snapshot && !task.stopRequested && !result.stopped && owner.current(api) && !task.acknowledged && !task.acknowledging && !task.error)void owner.acknowledge();
  },[owner,api,task,result,task?.incorporated,task?.acknowledged]);
  if(!owner.retained && owner.rows.length===0 && !owner.error)return null;
  return <section className="card" aria-label="Simulation command recovery">
    <h3>Simulation action</h3>
    {task && !task.acknowledged && <>
      <p role="status">{result?.joined ? result.snapshot ? `Saved ${result.snapshot.project?.name ?? "project"} at revision ${result.snapshot.revision}.` : result.recoveryRequired ? "The original action ended with an unconfirmed result." : "The original action finished without a saved result." : task.stopRequested ? "Stopping the original action…" : "The original action is running. Its status remains available here."}</p>
      {!owner.current(api) && <p>The native connection changed. Inspect or stop the original action here.</p>}
      <button className="button secondary" disabled={task.polling || !task.submitted} onClick={()=>void owner.inspect()}>Inspect original action</button>
      {!result?.joined && <button className="button secondary" disabled={task.stopping} onClick={()=>void owner.stop()}>Stop original action</button>}
      {result?.recoveryRequired && <p role="status">The original write needs recovery. Its saved identity is retained, and another action cannot start.</p>}
      {result?.joined && !result.recoveryRequired && result.publication && <button className="button secondary" disabled={!task.incorporated || task.acknowledging} onClick={()=>void owner.acknowledge()}>Dismiss completed action</button>}
    </>}
    {!owner.retained && owner.rows.map(row=><button className="button secondary" key={row.requestId} onClick={()=>owner.recover(row.requestId)}>Inspect retained action {row.requestId}</button>)}
    {(task?.error || owner.error) && <p role="alert">{task?.error || owner.error}</p>}
  </section>;
}
