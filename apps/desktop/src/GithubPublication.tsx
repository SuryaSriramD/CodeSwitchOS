import { useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, GithubPublicationPreview } from "@codeswitchos/shared";
import { publicationOwner } from "./github-publication-owner";
import { historyOwner } from "./external-history-owner";
export function PublicationPreview({ preview }: { preview: GithubPublicationPreview }) {
  const binaries = preview.snapshot.files.filter(file => file.binaryContentOmitted);
  return <section aria-label="Saved local publication preview"><h4>{preview.title}</h4>
    <p>{preview.owner}/{preview.repository} · issue #{preview.issueNumber}</p>
    <p>This is a saved local review. Publishing still requires an isolated implementation, recorded checks and review, exact publication approval, GitHub write consent and a qualified release.</p>
    <dl><dt>Workflow</dt><dd>{preview.original}</dd><dt>Working copy</dt><dd>{preview.workingCopy.workingCopyId}</dd><dt>Commit</dt><dd>{preview.snapshot.commit}</dd><dt>Base commit</dt><dd>{preview.snapshot.baseCommit}</dd><dt>Proposed branches</dt><dd>{preview.headBranch} → {preview.baseBranch}</dd><dt>Preview digest</dt><dd>{preview.contentDigest}</dd></dl>
    <pre>{preview.body}</pre><details><summary>Captured patch ({preview.snapshot.files.length} files)</summary><pre>{preview.snapshot.patch}</pre></details>
    {binaries.length > 0 && <p>Binary content is omitted from the text preview: {binaries.map(file => file.path).join(", ")}. Exact old and new blob identities are retained.</p>}
    <details><summary>Captured file identities and issue provenance</summary><p>Recorded issue action: {preview.issueAction}</p><p>Issue evidence digest: {preview.issueEvidenceDigest}</p><pre>{JSON.stringify(preview.snapshot.files, null, 2)}</pre></details>
  </section>;
}
export function GithubPublication({ api, browser, project, issueAction }: { api: CoordinatorApi; browser: boolean; project: { id: string; revision: number } | null; issueAction?: string }) {
  const owner = publicationOwner(api, project?.id ?? null), history = historyOwner(api);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  const [copy, setCopy] = useState("original"), [base, setBase] = useState(""), [branch, setBranch] = useState("main"), [title, setTitle] = useState(""), [body, setBody] = useState(""), [recovery, setRecovery] = useState("");
  const available = !browser && owner.available;
  return <section aria-label="Local GitHub publication review"><h3>Review changes for GitHub</h3>
    <p>Inspect a completed issue read above, then capture committed changes from a clean working copy. This saves a local review without contacting GitHub.</p>
    <form onSubmit={event => { event.preventDefault(); if (project && issueAction) void owner.capture({ project: project.id, projectRevision: project.revision, issueAction, workingCopyId: copy, baseCommit: base, baseBranch: branch, title, body }); }}>
      <label>Working copy ID<input value={copy} onChange={e => setCopy(e.target.value)} maxLength={256} /></label>
      <label>Base commit SHA<input value={base} onChange={e => setBase(e.target.value)} pattern="[0-9a-f]{40}" required /></label>
      <label>Base branch<input value={branch} onChange={e => setBranch(e.target.value)} maxLength={200} required /></label>
      <label>Draft pull request title<input value={title} onChange={e => setTitle(e.target.value)} maxLength={160} required /></label>
      <label>Draft pull request description<textarea value={body} onChange={e => setBody(e.target.value)} maxLength={16384} /></label>
      <button className="button" disabled={!available || owner.pending || !project || !issueAction}>Save local publication preview</button>
    </form>
    {owner.pending && <p role="status">Capturing the original local changes…</p>}{owner.failure && <p role="alert">{owner.failure}</p>}
    {owner.preview && <PublicationPreview preview={owner.preview} />}
    <div className="workspace-section-actions"><button className="button secondary" disabled={!available || owner.refreshing} onClick={() => { void owner.refresh(); }}>Refresh active publication previews</button></div>
    <form onSubmit={event => { event.preventDefault(); if (project) void history.select({ kind: "publication", project: project.id, original: recovery }); }}>
      <label>Saved workflow ID<input value={recovery} onChange={e => setRecovery(e.target.value)} pattern="[0-9a-f-]{36}" required /></label><button className="button secondary" disabled={!available || !project || history.pending}>Read saved publication preview</button>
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
