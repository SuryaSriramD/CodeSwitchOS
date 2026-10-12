import { GithubPublicationChecks } from "./GithubPublicationChecks";
import { GithubPublication, PublicationPreview } from "./GithubPublication";
import { useSyncExternalStore } from "react";
import type { CoordinatorApi, ExternalActionPhase } from "@codeswitchos/shared";
import { historyOwner } from "./external-history-owner";
const labels: Record<ExternalActionPhase, string> = { queued: "Queued", prepared: "Prepared", dispatchClaimed: "Submitted; outcome pending", completed: "Completed", stoppedBeforeDispatch: "Stopped before submission", failedBeforeDispatch: "Failed before submission", uncertain: "Outcome uncertain", rejectedBeforeDispatch: "Rejected before submission" };
export function ExternalHistory({ api, browser }: { api: CoordinatorApi; browser: boolean }) {
  const owner = historyOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const available = !browser && owner.available, project = owner.project, page = owner.page, evidence = owner.evidence;
  return <section className="card" aria-label="GitHub action history">
    <h3>GitHub action history</h3>
    <p>Inspect saved actions and results for the selected project. History is available without a live GitHub session. Loading it makes no GitHub requests.</p>
    {!available && <p>Saved GitHub history requires the native desktop app.</p>}
    <div className="workspace-section-actions">
      <button className="button secondary" disabled={!available || owner.pending} onClick={() => { void owner.loadSelected(); }}>Load selected project history</button>
      <button className="button secondary" disabled={!available || owner.refreshing} onClick={() => { void owner.refresh(); }}>Refresh active history reads</button>
    </div>
    {owner.failure && <p role="alert">{owner.failure}</p>}
    {owner.pending && <p role="status">Reading authenticated local history…</p>}
    {project && <h4>{project.name}</h4>}
    {page && project && <>
      {page.actions.length === 0 ? <p>No saved GitHub actions in this page.</p> : <ol aria-label="Saved GitHub actions">{page.actions.map(action => <li key={action.original}>
        <p>{labels[action.phase]}{action.failure ? ` · ${action.failure}` : ""}</p><small>Action reference: {action.original}</small>
        <button className="button secondary" disabled={!available || owner.pending} onClick={() => { void owner.select({ kind: "action", project: project.id, original: action.original }); }}>Inspect action {action.original}</button>
      </li>)}</ol>}
      <button className="button secondary" disabled={!available || owner.pending || !page.hasMore} onClick={() => { void owner.select({ kind: "page", project: project.id, after: page.after, upperBound: page.upperBound, limit: 32 }); }}>Next history page</button>
    </>}
    {evidence && <section aria-label="Saved GitHub action evidence">
      <h4>Recorded {evidence.tool} action</h4><p>{labels[evidence.status.phase]}</p>
      <p>These are the original recorded request and response. A remote response is a service claim; it does not independently verify repository state.</p>
      <details><summary>Original request and provenance</summary><dl>
        <dt>Action</dt><dd>{evidence.status.original}</dd><dt>Session</dt><dd>{evidence.session}</dd><dt>Consent</dt><dd>{evidence.approvalOriginal}</dd><dt>Tool catalog digest</dt><dd>{evidence.catalogDigest}</dd><dt>Consent digest</dt><dd>{evidence.consentDigest}</dd>
      </dl><pre>{JSON.stringify(evidence.arguments, null, 2)}</pre></details>
      {evidence.result === null ? <p>No authenticated result was recorded. Missing content does not mean the request was unused or safe to retry.</p> : <details><summary>Recorded response</summary><pre>{JSON.stringify(evidence.result, null, 2)}</pre></details>}
    </section>}
    <GithubPublication api={api} browser={browser} project={project} issueAction={evidence?.tool === "issue_read" && evidence.status.phase === "completed" ? evidence.status.original : undefined} />
    {owner.publicationPreview && <><PublicationPreview preview={owner.publicationPreview} /><GithubPublicationChecks api={api} browser={browser} preview={owner.publicationPreview} /></>}
    {owner.publicationOutcome && <section aria-label="Saved publication outcome"><h4>Original publication record</h4>
      <p>Revision {owner.publicationOutcome.revision}: {owner.publicationOutcome.phase}{owner.publicationOutcome.stopped ? " · stopped" : ""}.</p>
      <p>This is an authenticated historical observation. It supplies no live publication approval, retry permission or runtime access.</p>
      {owner.publicationOutcome.observation?.state === "pullRequest" && <p>Recorded pull request #{owner.publicationOutcome.observation.number}{owner.publicationOutcome.observation.closed ? " (closed)" : ""}.</p>}
      <details><summary>Exact original intent and recorded outcome</summary><pre>{JSON.stringify(owner.publicationOutcome, null, 2)}</pre></details>
    </section>}
    {owner.omittedReads > 0 && <p>Older local read rows are omitted from this view. Refresh active history reads to recover any remaining read controls.</p>}
    {owner.rows.size > 0 && <details><summary>Local history reads and recovery</summary><p>If a read reply was lost, inspect or stop that read. A fresh snapshot reads local records again and cannot repeat a GitHub action.</p><ul>{[...owner.rows.values()].map(row => <li key={row.original}>
      <p>History read {row.original}: {row.joined ? "Finished" : row.stopped ? "Stop requested" : row.started ? "Reading" : "Prepared"}</p>
      <button className="button secondary" disabled={!available} onClick={() => { void owner.inspect(row.original); }}>Inspect history read {row.original}</button>
      <button className="button secondary" disabled={!available || row.joined} onClick={() => { void owner.stop(row.original); }}>{row.stopped ? "Request history Stop again" : "Stop history read"} {row.original}</button>
    </li>)}</ul></details>}
  </section>;
}
