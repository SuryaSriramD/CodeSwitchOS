import { useEffect, useState } from "react";
import type { CoordinatorApi, WorkerHistoryItem, WorkerHistoryPage } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getWorkerHistory">;
const PAGE_SIZE = 16;
const apiIds = new WeakMap<Api, number>();
let nextApiId = 0;
const states: Record<WorkerHistoryItem["state"], string> = {
  prepared: "Preparation recorded", incomplete: "Preparation interrupted",
  acknowledged: "Admission acknowledgment recorded", recordedOutcome: "Execution observations recorded",
  reconciliationRequired: "Reconciliation required", invalidEvidence: "Evidence could not be verified",
};
const issues: Record<string, string> = {
  incompletePreparation: "Preparation did not finish. Its original request cannot be replayed here.",
  ownerUnavailable: "The original live owner is unavailable. Saved records cannot recreate it.",
  missingEvidence: "Required evidence is missing. Its outcome remains unresolved.",
  invalidEvidence: "Some recorded evidence could not be authenticated.",
  unknownEffects: "The effects of this work remain unknown and need separate reconciliation.",
};
const admissionStates: Record<string, string> = {
  reserved: "Admission reserved", claimed: "Submission claimed", reconciled: "Admission reconciled",
};
const kindText: Record<WorkerHistoryItem["kind"], string> = {
  request: "Saved worker preparation", review: "Saved turn review", confirmation: "Saved turn consent",
};

/** Saved evidence deliberately has no path into the live turn/action caches. */
function SavedRecord({ item }: { item: WorkerHistoryItem }) {
  const request = item.request;
  const review = item.review;
  const identifiers: Record<string, string | number | null | undefined> = {
    Project: item.projectId, Run: item.runId, Action: item.actionId, Dispatch: item.dispatchId,
    "Original core": item.sourceCoreInstance, "Original core generation": item.sourceCoreGeneration,
    "Request command": item.requestCommandId,
    "Workspace job": request?.jobId, Workspace: request?.workspaceId ?? review?.workspaceId,
    Team: request?.teamId ?? review?.teamId, Assignment: request?.assignmentId ?? review?.assignmentId,
    "Assignment generation": request?.assignmentGeneration ?? review?.assignmentGeneration,
    "Approved plan revision": request?.approvedPlanRevision ?? review?.approvedPlanRevision,
    "Approved plan hash": request?.approvedPlanHash ?? review?.approvedPlanHash,
    "Prepared context hash": request?.contextHash,
    "Native session": review?.nativeSessionId, "Frame digest": review?.frameDigest,
    "Review digest": review?.reviewDigest ?? item.confirmation?.reviewDigest,
    "Context manifest hash": review?.contextManifestHash, "Context input hash": review?.contextInputHash,
    "Consent command": item.confirmation?.commandId, "Acknowledgment ID": item.acknowledgmentId,
  };
  return <article className="tool-turn" aria-label={kindText[item.kind] ?? "Saved worker record"}>
    <header><h3>{kindText[item.kind] ?? "Saved worker record"}</h3><span>Read-only history</span></header>
    {(request?.assignmentTitle || review?.title) && <p><strong>{request?.assignmentTitle ?? review?.title}</strong></p>}
    <p>{states[item.state] ?? "This record needs review"}</p>
    {item.issue && <p>{issues[item.issue] ?? "This saved record needs separate evidence reconciliation."}</p>}
    {item.kind === "confirmation" && <>
      <p>{item.confirmation ? "User consent intent recorded." : "User consent intent is unavailable."}</p>
      <p>{item.acknowledgmentRecorded
        ? "Exact one-turn acknowledgment recorded. Delivery and effects remain separate."
        : "Admission acknowledgment is not recorded in this history."}</p>
      {item.confirmation && <p>Unknown charge exposure acknowledged: {item.confirmation.acknowledgeChargeExposure ? "Yes" : "No"}.</p>}
    </>}
    {review && <div className="tool-review">
      <h4>Recorded input preview</h4><pre>{review.inputPreview}</pre>
      <p>{review.chargeDisclosure}</p>
      {review.inputRedacted && <p>Sensitive values were redacted from this saved preview.</p>}
      {review.inputTruncated && <p>This saved preview is truncated.</p>}
    </div>}
    {item.outcome && <div className="tool-review">
      <h4>Recorded observations</h4>
      <p>{admissionStates[item.outcome.admissionState ?? ""] ?? "Admission state is unavailable."}</p>
      <ul>
        <li>{item.outcome.inputWritten ? "Input write recorded." : "No input write is recorded here."}</li>
        <li>{item.outcome.providerAccepted ? "Provider acceptance recorded." : "No provider acceptance is recorded here."}</li>
        <li>{item.outcome.terminalRecorded ? "Native terminal observation recorded." : "No native terminal observation is recorded here."}</li>
      </ul>
      <p>Effects remain unknown. These observations do not prove successful work or release a writer.</p>
    </div>}
    <details><summary>Saved identities and provenance</summary><dl className="tool-review">
      {Object.entries(identifiers).filter(([, value]) => value !== null && value !== undefined).map(([label, value]) =>
        <div key={label}><dt>{label}</dt><dd><code>{value}</code></dd></div>)}
    </dl>
      {item.sources.length > 0 ? <ul>{item.sources.slice(0, 16).map((source, index) => <li key={`${source.eventId}:${index}`}>
        Event <code>{source.eventId}</code>, sequence {source.eventSequence}, revision {source.revision}; command <code>{source.commandId}</code>.
      </li>)}</ul> : <p>No verified source receipt is available for this record.</p>}
      {item.sources.length > 16 && <p>Additional source references are omitted from this bounded view.</p>}
    </details>
  </article>;
}

/** A single bounded page, loaded independently of native turn polling/controls. */
export function WorkerHistory({ api, projectId = null }: { api: Api; projectId?: string | null }) {
  let apiId = apiIds.get(api);
  if (apiId === undefined) { apiId = ++nextApiId; apiIds.set(api, apiId); }
  return <WorkerHistoryPageView key={`${apiId}:${JSON.stringify(projectId)}`} api={api} projectId={projectId} />;
}

function WorkerHistoryPageView({ api, projectId }: { api: Api; projectId: string | null }) {
  const [page, setPage] = useState<WorkerHistoryPage | null>(null);
  const [after, setAfter] = useState<string | null>(null);
  const [refresh, setRefresh] = useState(0);
  const [busy, setBusy] = useState(true);
  const [failure, setFailure] = useState(false);

  useEffect(() => {
    if (api.transport !== "native") return;
    let active = true;
    // A changed API/project remounts this page; its core/filter cursor is discarded.
    const cursor = after;
    setBusy(true); setFailure(false);
    void api.getWorkerHistory({ projectId, after: cursor, limit: PAGE_SIZE }).then((next) => {
      if (!active) return;
      if (next.items.length > PAGE_SIZE || (cursor !== null && next.nextCursor === cursor)) {
        setFailure(true); return;
      }
      setPage(next);
    }).catch(() => { if (active) setFailure(true); })
      .finally(() => { if (active) setBusy(false); });
    return () => { active = false; };
  }, [api, projectId, after, refresh]);

  if (api.transport !== "native") return null;
  return <section className="tool-approvals" aria-labelledby="worker-history-heading">
    <div className="recovery-heading"><div><h2 id="worker-history-heading">Saved worker history</h2>
      <p>Recorded preparation, review and consent are evidence only. This view cannot resume work, confirm a turn or release a writer.</p></div>
      <button className="button secondary" disabled={busy} onClick={() => { setAfter(null); setRefresh((value) => value + 1); }}>Refresh saved history</button>
    </div>
    {failure && <div className="error-banner" role="alert">
      <p>Saved worker history could not be loaded. Live status and controls are separate. Refresh history after a core or project change.</p>
      <button className="button secondary" disabled={busy} onClick={() => setRefresh((value) => value + 1)}>Retry history page</button>
    </div>}
    {busy && <p role="status">Loading saved worker records…</p>}
    {page && <>
      {page.items.length === 0 && <p>No saved worker records on this page.</p>}
      {page.items.map((item) => <SavedRecord key={item.id} item={item} />)}
      <p>Showing {page.items.length} saved records. Records for one dispatch may appear separately as preparation, review and consent.</p>
      {page.nextCursor && <button className="button secondary" disabled={busy || failure}
        onClick={() => setAfter(page.nextCursor)}>Next saved records</button>}
    </>}
  </section>;
}
