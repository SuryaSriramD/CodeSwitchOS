import { useEffect, useSyncExternalStore } from "react";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
import { reviewEnqueueOwner, type PreparationRow, type ReviewEnqueueOwner } from "./review-enqueue-owner";
function Preparation({ owner, project, row, rowKey }: { owner: ReviewEnqueueOwner; project: string; row: PreparationRow; rowKey: string }) {
  const v = row.item.view;
  useEffect(() => {
    if ((v.joined || v.noWorkerStarted) && v.receipt && v.publication && !v.recoveryRequired) owner.incorporate(project, rowKey, v.publication);
  }, [owner, project, rowKey, v.joined, v.noWorkerStarted, v.receipt, v.publication, v.recoveryRequired]);
  return <li>
    <p>{row.item.owner.kind === "terminal" ? "Terminal" : "Task service"} preparation for process {v.reference.processRunId}.</p>
    <p>Original observation: {v.reference.eventId}.</p>
    {v.recoveryRequired ? <p>The original preparation is unresolved. Its retained owner requires recovery.</p>
      : v.receipt?.original ? <p>Review job {v.receipt.original}: {v.receipt.phase}{v.receipt.duplicate ? " (existing job)" : ""}.</p>
      : v.receipt?.omitted ? <p>Preparation omitted: {v.receipt.omitted}</p>
      : <p>Preparation is pending. No completed result has been received.</p>}
    {v.noWorkerStarted && <p>The native worker did not start. This omission does not assert a thread join.</p>}
    {v.stopped && <p>Preparation Stop was requested. A queue write that already completed remains recorded.</p>}
    {v.historyOnly && <p>Acknowledged preparation history.</p>}
    {row.missing && <p>Absent from the latest listing. The earlier observation remains retained; absence does not prove completion.</p>}
    {row.error && <p role="alert">{row.error}</p>}
    {v.error && <p role="alert">{v.error}</p>}
    {!v.acknowledged && <div className="learning-actions">
      {!v.joined && !v.noWorkerStarted && <button disabled={row.stopping} onClick={() => void owner.stop(project, rowKey)}>Stop preparation {v.reference.eventId}</button>}
      {(v.joined || v.noWorkerStarted) && v.receipt && !v.recoveryRequired && <button disabled={!owner.canAcknowledge(row)} onClick={() => void owner.acknowledge(project, rowKey)}>Acknowledge preparation result {v.reference.eventId}</button>}
    </div>}
  </li>;
}
export function ReviewEnqueueMetadata({ api, project }: { api: LearningApiOwner; project: LearningProject | null }) {
  const owner = reviewEnqueueOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot);
  const state = project ? owner.project(project.id) : null;
  return <section aria-label="Review preparation">
    <h4>Review preparation</h4>
    <p>Inspect optional review queue preparation from saved process observations. These controls do not run a reviewer or stop the original process. Process output is omitted and descendant completion remains unverified.</p>
    <button disabled={!project || !owner.available || state?.loading} onClick={() => project && void owner.inspect(project.id)}>Inspect review preparations</button>
    {!owner.available && <p>Preparation controls require the current native desktop app.</p>}
    {state?.error && <p role="alert">{state.error}</p>}
    {state?.inspected && state.rows.size === 0 && <p>No retained preparations were returned. This does not establish whether earlier preparation completed.</p>}
    {project && state && state.rows.size > 0 && <ul aria-label="Retained review preparations">{[...state.rows].map(([key, row]) => <Preparation key={key} rowKey={key} owner={owner} project={project.id} row={row}/>)}</ul>}
  </section>;
}
