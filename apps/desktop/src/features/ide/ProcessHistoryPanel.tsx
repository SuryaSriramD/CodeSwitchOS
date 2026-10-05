import { useEffect, useState } from "react";
import type { ProcessHistory } from "./process-history";

export function ProcessHistoryPanel({ history }: { history: ProcessHistory }) {
  const view = history.view;
  const [expanded, setExpanded] = useState(false);
  useEffect(() => {
    // One bounded first page per selected scope. Further pages and failed/lost
    // reads stay explicit; the owner rejects superseded scope/epoch replies.
    if (expanded && history.available && !view.loaded && !view.loading && !view.error) void history.loadMore();
  }, [history, view, expanded]);
  const phaseLabels = {prepared:"Prepared",launchIssued:"Launch requested",spawnObserved:"Spawn observed",launchNotStarted:"Not started",spawnFailed:"Start failed",leaderExited:"Leader exited",unknown:"Outcome unknown"};
  return <details className="ide-process-history" onToggle={event => setExpanded(event.currentTarget.open)}><summary>Retained process history</summary>
    <p>Read-only records for this working copy. Output is omitted. A leader exit does not prove descendant cleanup or release execution ownership.</p>
    <button type="button" disabled={!history.available} onClick={() => void history.loadMore(true)}>Refresh process history</button>
    {history.available && !view.loaded && !view.loading && !view.error && <p>Process history has not been loaded.</p>}
    {view.loading && <p role="status">Reading history…</p>}
    {!history.available && <p>Native process history is unavailable.</p>}
    {view.error && <p role="alert">{view.error}</p>}
    {view.loaded && !view.entries.length && <p>No process records found in the loaded pages for this working copy.</p>}
    {view.entries.map(record => {
      const descriptor = record.intent.descriptor;
      const last = record.observations.at(-1)?.data;
      return <article key={record.intent.processRunId}>
        <strong>{descriptor.kind === "ptyShell" ? "Shell session" : "Named task"} · {phaseLabels[record.phase]}</strong>
        <p>{descriptor.definition?.taskId}{record.observationPending && " · Observation incomplete"}{!record.liveCoreMatches && " · Historical app session"}</p>
        <code>{record.intent.descriptorRedacted ? "Command details redacted" : [descriptor.program, ...descriptor.args].map(value => JSON.stringify(value)).join(" ")}</code>
        {!record.intent.descriptorRedacted && <p>{descriptor.canonicalCwd}</p>}
        {last?.kind === "leaderExited" && <p>Leader exit: {last.exitCode ?? "unavailable"}{last.signal && ` · Signal: ${last.signal}`} · Duration: {(last.durationMs / 1000).toFixed(2)} s</p>}
        {last && "detail" in last && <p>{last.detail}</p>}
        <small>Request {descriptor.requestId} · Run {record.intent.processRunId} · Revision {record.receipt.revision}</small>
      </article>;
    })}
    {view.hasMore && <button type="button" disabled={view.loading} onClick={() => void history.loadMore()}>Load more process history</button>}
  </details>;
}
