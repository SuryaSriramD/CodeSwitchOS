import { GithubPublicationWorkflow } from "./GithubPublicationWorkflow";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationPreview, NativeCheckEvidenceSearchHit, PublicationCheckBlocker } from "@codeswitchos/shared";
import { historyOwner } from "./external-history-owner";
import { validatePublicationCheckRef } from "./github-publication-checks-api";
const labels: Record<PublicationCheckBlocker, string> = {
  treeMismatch: "The complete committed tree differs from the checked integration candidate.",
  syntheticCheckRuntime: "The check used a fixture runtime.", checkDidNotExitZero: "The check did not record a successful native exit.",
  incompleteOutput: "The recorded output is incomplete.", checkTreeChanged: "The check did not establish that its tree stayed unchanged.",
  staleCheckInputs: "The check did not establish current inputs.", descendantsUnverified: "Check process descendants have not been verified as stopped.",
  workspaceUnreconciled: "The check workspace has not been reconciled.", candidateUnvalidated: "The candidate has not been validated.",
  requiredSelectionMissing: "No explicit selection of required checks is recorded.", requiredChecksIncomplete: "The full required check list has not completed.",
  requiredCheckFailed: "A required check did not confirm success.", requiredChecksUnverified: "The full required check list has not been independently verified.",
  publicationReviewRequired: "Publication review is still required.", publicationApprovalRequired: "Approval of the exact publication content is still required.",
  qualifiedPublicationRuntimeRequired: "A qualified publication runtime is still required.",
};
export function GithubPublicationChecks({ api, browser, preview }: { api: CoordinatorApi; browser: boolean; preview: GithubPublicationPreview }) {
  const owner = historyOwner(api); useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const [hits, setHits] = useState<NativeCheckEvidenceSearchHit[]>([]), [searching, setSearching] = useState(false), [failure, setFailure] = useState(false);
  const [query, setQuery] = useState(""); const epoch = useRef(0);
  useEffect(() => { epoch.current++; setHits([]); setSearching(false); setFailure(false); return () => { epoch.current++; }; }, [api, api.searchNativeCheckEvidence, preview.project, preview.original, preview.contentDigest]);
  const available = !browser && owner.available && owner.project?.id === preview.project;
  const evidence = owner.publicationChecks?.original === preview.original && owner.publicationChecks.previewDigest === preview.contentDigest ? owner.publicationChecks : null;
  async function search() {
    if (!available || searching) return;
    const current = ++epoch.current; setSearching(true); setFailure(false); setHits([]);
    try {
      const result = await api.searchNativeCheckEvidence({ projectId: preview.project, query, batchId: null, outcome: null, limit: 16 });
      if (current !== epoch.current) return;
      if (result.projectId !== preview.project || result.executionAvailable !== false || !Array.isArray(result.matches) || result.matches.length > 16) throw new Error("Wrong check source");
      for (const hit of result.matches) { validatePublicationCheckRef(hit.reference, preview.project); if (hit.executionAvailable !== false || typeof hit.title !== "string") throw new Error("Invalid check evidence"); }
      setHits(result.matches);
    } catch { if (current === epoch.current) setFailure(true); }
    finally { if (current === epoch.current) setSearching(false); }
  }
  return <section aria-label="Publication check evidence"><h4>Compare recorded checks</h4>
    <p>Select a recorded check to compare every committed file and executable mode with its authenticated integration candidate. This reads local evidence and does not run checks or contact GitHub.</p>
    <form onSubmit={event => { event.preventDefault(); void search(); }}><label>Find recorded checks<input value={query} maxLength={256} onChange={e => setQuery(e.target.value)} /></label><button className="button secondary" disabled={!available || searching}>Find checks</button></form>
    {searching && <p role="status">Finding local check evidence…</p>}{failure && <p role="alert">The selected project’s check evidence could not be read.</p>}
    <ul>{hits.map(hit => <li key={hit.reference.eventId}><span>{hit.title} · {hit.outcome}</span><button className="button secondary" disabled={!available || owner.pending} onClick={() => { void owner.select({ kind: "publicationChecks", project: preview.project, original: preview.original, check: hit.reference }); }}>Compare {hit.title}</button></li>)}</ul>
    {evidence && <div><p>{evidence.treeMatches ? "Every committed file matches the recorded integration candidate." : "Committed files differ from the recorded integration candidate."}</p><p>Selected check: {evidence.nativeCheck.title} · {evidence.nativeCheck.result.outcome}. {evidence.observedCheckCount} of {evidence.requiredCheckCount} selected checks observed. Required check status: {evidence.requiredCheckStatus}.</p>
      <ul aria-label="Remaining publication requirements">{evidence.blockers.map(reason => <li key={reason}>{labels[reason]}</li>)}</ul>
      <details><summary>Check provenance</summary><pre>{JSON.stringify({ reference: evidence.nativeCheck.reference, candidate: evidence.candidate, mergeDigest: evidence.mergeDigest, commit: evidence.commit, tree: evidence.tree, runtimeDigest: evidence.nativeCheck.runtimeDigest }, null, 2)}</pre></details></div>}
    {evidence && <GithubPublicationWorkflow api={api} browser={browser} preview={preview} check={evidence.nativeCheck.reference} checksVerified={evidence.requiredCheckStatus === "verified" && evidence.treeMatches && evidence.blockers.every(reason => ["publicationReviewRequired", "publicationApprovalRequired", "qualifiedPublicationRuntimeRequired"].includes(reason))} />}
  </section>;
}
