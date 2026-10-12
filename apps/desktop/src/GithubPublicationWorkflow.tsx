import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationConsentView, GithubPublicationPreview, NativeCheckEvidenceRef, GithubPublicationWorkflowView } from "@codeswitchos/shared";
import { publicationWorkflowOwner } from "./github-publication-workflow-owner";
function phase(row: GithubPublicationWorkflowView) {
  if (row.stopped) return "Stop requested; the original outcome remains available.";
  if (row.phase === "recoveryRequired") return "The original review or publication needs inspection.";
  if (row.phase === "qualificationRequired") return "Publication is waiting for verified native runtime and release qualification.";
  if (row.phase === "review") return "Review the exact content approval below.";
  if (row.phase === "approved") return "Exact content approval saved locally.";
  if (row.phase === "ready") return "The native publication workflow is ready for its next explicit action.";
  if (row.phase === "running") return "The original publication action is running.";
  return "Preparing the original local review…";
}
export function GithubPublicationWorkflow({ api, browser, preview, check, checksVerified }: { api: CoordinatorApi; browser: boolean; preview: GithubPublicationPreview; check: NativeCheckEvidenceRef; checksVerified: boolean }) {
  const owner = publicationWorkflowOwner(api, preview.project); useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const [grants, setGrants] = useState<GithubPublicationConsentView[]>([]), [grant, setGrant] = useState(""), [loading, setLoading] = useState(false), [error, setError] = useState(false);
  const epoch = useRef(0), polling = useRef(new Map<string, number>());
  const available = !browser && owner.available;
  useEffect(() => { epoch.current++; setGrants([]); setGrant(""); setError(false); setLoading(false); polling.current.clear(); if (available) void owner.refresh(); return () => { epoch.current++; }; }, [api, api.githubPublicationConsent, api.githubPublicationWorkflow, available, owner, preview.project, preview.original]);
  const rows = [...owner.rows.values()].filter(row => row.project === preview.project && row.previewOriginal === preview.original);
  // Bounded status observation only; never repeat approval, preparation or HTTP submission.
  useEffect(() => {
    if (!available) return;
    const pending = rows.filter(row => !row.stopped && ["preparing", "approving", "running"].includes(row.phase) && (polling.current.get(row.original) ?? 0) < 40);
    if (!pending.length) return;
    const timer = setTimeout(() => { for (const row of pending) { polling.current.set(row.original, (polling.current.get(row.original) ?? 0) + 1); void owner.inspect(row.original); } }, 250);
    return () => clearTimeout(timer);
  }, [available, owner, owner.snapshot()]);
  async function load() {
    if (!available || loading || !api.githubPublicationConsent) return; const current = ++epoch.current; setLoading(true); setError(false); setGrants([]); setGrant("");
    try { const values = await api.githubPublicationConsent.list(); if (epoch.current !== current) return; setGrants(values.filter(row => row.project === preview.project && row.phase === "approved" && !row.stopped && !row.originalRevocationObserved && row.originalCommitObserved && row.preview?.owner === preview.owner && row.preview.repository === preview.repository && JSON.stringify(row.preview.workingCopy) === JSON.stringify(preview.workingCopy) && row.preview.rights.includes("draftPullRequest") && row.preview.rights.includes("newBranch"))); }
    catch { if (epoch.current === current) setError(true); } finally { if (epoch.current === current) setLoading(false); }
  }
  const selected = grants.find(row => row.original === grant);
  return <section aria-label="Exact publication approval"><h4>Approve and publish reviewed changes</h4>
    <p>Publication uses the saved commit metadata, new branch and draft pull request body shown above. Repository consent and exact content approval are separate steps.</p>
    {!checksVerified && <p>Recorded checks still have unresolved requirements. Complete those requirements before preparing a content approval.</p>}
    <button className="button secondary" disabled={!available || loading} onClick={() => { void load(); }}>Load matching publication consents</button>
    <label>Repository publication consent<select value={grant} onChange={event => setGrant(event.target.value)}><option value="">Select saved consent</option>{grants.map(row => <option key={row.original} value={row.original}>{row.preview!.projectName} · {row.preview!.owner}/{row.preview!.repository}</option>)}</select></label>
    {error && <p role="alert">Matching publication consents could not be verified.</p>}
    <button className="button secondary" disabled={!available || !checksVerified || !selected || !preview.restPlan || !preview.gitData || rows.length > 0 || owner.pending.has(`prepare:${preview.original}`)} onClick={() => { if (selected) void owner.prepare({ grant: selected.original, preview: preview.original, check }); }}>Prepare exact content approval</button>
    <button className="button secondary" disabled={!available || owner.pending.has("list")} onClick={() => { void owner.refresh(); }}>Refresh original publications</button>
    {owner.failure && <p role="alert">{owner.failure}</p>}
    {rows.map(row => { const matches = owner.matches(row, preview, check), last = row.outcome?.observation, finished = last?.state === "pullRequest", unresolved = row.outcome?.phase === "intent" || last?.state === "unresolved" || last?.state === "conflict"; return <article key={row.original} aria-label="Original publication">
      <p role="status">{phase(row)}</p>
      {row.approval && matches && <><p>{preview.owner}/{preview.repository}: {preview.headBranch} → {preview.baseBranch}; commit {preview.snapshot.commit}.</p><p>{preview.restPlan!.objectRequests} Git objects, one new branch and one draft pull request.</p><pre>{preview.restPlan!.draftBody}</pre><button className="button primary" disabled={row.phase !== "review" || owner.pending.has(`approve:${row.original}`)} onClick={() => { void owner.approve(row, preview, check); }}>Approve these exact changes</button></>}
      {row.phase === "approved" && <button className="button secondary" onClick={() => { void owner.activate(row); }}>Check publication readiness</button>}
      {row.phase === "ready" && !row.stopped && (!row.action || (row.action.joined && row.action.outcome)) && !finished && <button className="button secondary" onClick={() => { void owner.prepareAction(row, unresolved); }}>{unresolved ? "Prepare original remote inspection" : "Prepare next approved publication action"}</button>}
      {row.action && <p>{row.action.joined ? "Original remote action finished." : row.action.started ? "Waiting for the original remote action." : "The original remote action is prepared."} {row.action.reconciliation ? "This action inspects the original remote outcome." : "This action publishes one frozen request from the approved content."}</p>}
      {row.action && !row.action.started && !row.action.joined && <button className="button primary" disabled={row.stopped || owner.pending.has(`submit:${row.original}`)} onClick={() => { void owner.submit(row); }}>{row.action.reconciliation ? "Inspect original remote outcome" : "Submit prepared publication action"}</button>}
      {finished && <p>Original pull request #{last.number} verified{last.closed ? " (closed)" : ""}.</p>}{unresolved && <p>The original remote outcome is unresolved. No replacement publication will be sent.</p>}
      <button className="button secondary" disabled={!available || owner.pending.has(`status:${row.original}`)} onClick={() => { void owner.inspect(row.original); }}>Inspect original publication</button>
      <button className="button secondary" disabled={!available} onClick={() => { void owner.stop(row.original); }}>{row.stopped ? "Request publication Stop again" : "Stop original publication"}</button>
      <details><summary>Publication provenance</summary><pre>{JSON.stringify({ original: row.original, approval: row.approval, outcome: row.outcome, action: row.action }, null, 2)}</pre></details>
    </article>; })}
  </section>;
}
