import { GithubPublicationChecks } from "./GithubPublicationChecks";
import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationPreview } from "@codeswitchos/shared";
import { publicationOwner } from "./github-publication-owner";
import { sourceControlOwner } from "./source-control-owner";
import { historyOwner } from "./external-history-owner";
function commitTime(timestamp: number, offset: number) {
  const local = new Date((timestamp + offset * 60) * 1000).toISOString().replace(/\.000Z$/, "");
  const absolute = Math.abs(offset);
  return `${local}${offset < 0 ? "-" : "+"}${String(Math.floor(absolute / 60)).padStart(2, "0")}:${String(absolute % 60).padStart(2, "0")}`;
}
export function PublicationPreview({ preview }: { preview: GithubPublicationPreview }) {
  const binaries = preview.snapshot.files.filter(file => file.binaryContentOmitted);
  return <section aria-label="Saved local publication preview"><h4>{preview.title}</h4>
    <p>{preview.owner}/{preview.repository} · issue #{preview.issueNumber}</p>
    <p>This is a saved local review. Publishing still requires an isolated implementation, recorded checks and review, exact publication approval, GitHub write consent and a qualified release.</p>
    <dl><dt>Workflow</dt><dd>{preview.original}</dd><dt>Working copy</dt><dd>{preview.workingCopy.workingCopyId}</dd><dt>Commit</dt><dd>{preview.snapshot.commit}</dd><dt>Base commit</dt><dd>{preview.snapshot.baseCommit}</dd><dt>Proposed branches</dt><dd>{preview.headBranch} → {preview.baseBranch}</dd><dt>Preview digest</dt><dd>{preview.contentDigest}</dd></dl>
    {preview.gitData ? <details><summary>Exact commit metadata ({preview.gitData.commits.length} commits)</summary>
      <p>{preview.gitData.blobCount} file objects and {preview.gitData.treeCount} directory objects; {preview.gitData.objectBytes} bytes. Object manifest: {preview.gitData.digest}</p>
      <ol>{preview.gitData.commits.map(commit => <li key={commit.oid}><p>{commit.oid}</p><pre>{commit.message}</pre><p>Author: {commit.author.name} &lt;{commit.author.email}&gt;; {commitTime(commit.author.timestamp, commit.author.offsetMinutes)}.</p><p>Committer: {commit.committer.name} &lt;{commit.committer.email}&gt;; {commitTime(commit.committer.timestamp, commit.committer.offsetMinutes)}.</p><p>Parent: {commit.parents[0]}</p></li>)}</ol>
    </details> : <p>This older preview has no exact Git object manifest. A new review is required before publication.</p>}
    {preview.restPlan ? <details><summary>Exact draft pull request body</summary><pre>{preview.restPlan.draftBody}</pre><p>Publication request digest: {preview.restPlan.digest}</p><p>{preview.restPlan.objectRequests} Git object requests, one new branch and one draft pull request; {preview.restPlan.serializedBodyBytes} serialized body bytes.</p></details> : <><pre>{preview.body}</pre><p>This older preview has no frozen publication requests. A new review is required before publication.</p></>}<details><summary>Captured patch ({preview.snapshot.files.length} files)</summary><pre>{preview.snapshot.patch}</pre></details>
    {binaries.length > 0 && <p>Binary content is omitted from the text preview: {binaries.map(file => file.path).join(", ")}. Exact old and new blob identities are retained.</p>}
    <details><summary>Captured file identities and issue provenance</summary><p>Recorded issue action: {preview.issueAction}</p><p>Issue evidence digest: {preview.issueEvidenceDigest}</p><pre>{JSON.stringify(preview.snapshot.files, null, 2)}</pre></details>
  </section>;
}
export function GithubPublication({ api, browser, project, issueAction }: { api: CoordinatorApi; browser: boolean; project: { id: string; revision: number } | null; issueAction?: string }) {
  const owner = publicationOwner(api, project?.id ?? null), history = historyOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const scm = useMemo(() => sourceControlOwner(api, project?.id ?? ""), [api, project?.id]);
  useSyncExternalStore(scm.subscribe, scm.snapshot, scm.snapshot);
  useEffect(() => { scm.bind(project?.revision ?? -1); setCopy(""); }, [scm, project?.revision]);
  const copies = scm.revision === project?.revision ? scm.status?.workingCopies ?? [] : [];
  const [copy, setCopy] = useState(""), [base, setBase] = useState(""), [branch, setBranch] = useState("main"), [title, setTitle] = useState(""), [body, setBody] = useState(""), [recovery, setRecovery] = useState(""), [recordRevision, setRecordRevision] = useState(2);
  const available = !browser && owner.available;
  const selectedCopy = copies.find(candidate => candidate.id === copy);
  const workingCopyId = selectedCopy?.workingCopyId ?? (selectedCopy?.kind === "original" ? "original" : null);
  return <section aria-label="Local GitHub publication review"><h3>Review changes for GitHub</h3>
    <p>Inspect a completed issue read above, then capture committed changes from a clean working copy. This saves a local review without contacting GitHub.</p>
    <form onSubmit={event => { event.preventDefault(); if (project && issueAction && workingCopyId) void owner.capture({ project: project.id, projectRevision: project.revision, issueAction, workingCopyId, baseCommit: base, baseBranch: branch, title, body }); }}>
      <button type="button" className="button secondary" disabled={!available || !project || scm.reading} onClick={() => { void scm.refresh(); }}>Load working copies</button>
      <label>Working copy<select value={copy} onChange={e => setCopy(e.target.value)}><option value="">Select a working copy</option>{copies.map(candidate => <option key={candidate.id} value={candidate.id} disabled={!candidate.workingCopyId && candidate.kind !== "original"}>{candidate.name} ({candidate.kind})</option>)}</select></label>
      {scm.error && <p role="status">Working copies could not be loaded. Refresh the selected project and try again.</p>}
      <label>Base commit SHA<input value={base} onChange={e => setBase(e.target.value)} pattern="[0-9a-f]{40}" required /></label>
      <label>Base branch<input value={branch} onChange={e => setBranch(e.target.value)} maxLength={200} required /></label>
      <label>Draft pull request title<input value={title} onChange={e => setTitle(e.target.value)} maxLength={160} required /></label>
      <label>Draft pull request description<textarea value={body} onChange={e => setBody(e.target.value)} maxLength={16384} /></label>
      <button className="button" disabled={!available || owner.pending || !project || !issueAction || !workingCopyId}>Save local publication preview</button>
    </form>
    {owner.pending && <p role="status">Capturing the original local changes…</p>}{owner.failure && <p role="alert">{owner.failure}</p>}
    {owner.preview && <><PublicationPreview preview={owner.preview} /><GithubPublicationChecks api={api} browser={browser} preview={owner.preview} /></>}
    <div className="workspace-section-actions"><button className="button secondary" disabled={!available || owner.refreshing} onClick={() => { void owner.refresh(); }}>Refresh active publication previews</button></div>
    <form onSubmit={event => { event.preventDefault(); if (project) void history.select({ kind: "publication", project: project.id, original: recovery }); }}>
      <label>Saved workflow ID<input value={recovery} onChange={e => setRecovery(e.target.value)} pattern="[0-9a-f-]{36}" required /></label><button className="button secondary" disabled={!available || !project || history.pending}>Read saved publication preview</button>
    </form>
    <form onSubmit={event => { event.preventDefault(); if (project) void history.select({ kind: "publicationWorkflow", project: project.id, original: recovery, revision: recordRevision }); }}>
      <label>Saved publication record revision<input type="number" min={2} step={1} value={recordRevision} onChange={event => setRecordRevision(Number(event.target.value))} required /></label>
      <button className="button secondary" disabled={!available || !project || history.pending || !/^[0-9a-f-]{36}$/.test(recovery) || !Number.isSafeInteger(recordRevision) || recordRevision < 2}>Read original publication outcome</button>
      <p>This reads the exact saved workflow ID above and record revision. Historical results cannot resume a publication or recreate its approval.</p>
    </form>
    {owner.omitted > 0 && <p>Older preview rows are omitted. Saved workflows remain readable by their original ID.</p>}
    {owner.rows.size > 0 && <details><summary>Publication preview recovery</summary><ul>{[...owner.rows.values()].map(row => <li key={row.original}>
      <p>Workflow {row.original}: {row.joined ? "Finished" : row.stopped ? "Stop requested" : row.started ? "Capturing" : "Prepared"}</p>
      <button className="button secondary" disabled={!available} onClick={() => { void owner.inspect(row.original); }}>Inspect preview {row.original}</button>
      <button className="button secondary" disabled={!available || row.joined} onClick={() => { void owner.stop(row.original); }}>Stop preview {row.original}</button>
      <button className="button secondary" disabled={!available || row.project !== project?.id || history.pending} onClick={() => { void history.select({ kind: "publication", project: row.project, original: row.original }); }}>Read saved preview {row.original}</button>
    </li>)}</ul></details>}
  </section>;
}
