import { IntegrationCheckSelection } from "./IntegrationCheckSelection";
import type { IntegrationCheckSelectionApi } from "@codeswitchos/shared";
import { useEffect, useId, useRef, useState } from "react";
import type {
  CoordinatorApi, DependencyArtifact, IntegrationCandidateInputs, IntegrationCandidateRequest,
  IntegrationCandidateReceipt, IntegrationCandidateCreation, IntegrationInspectionSummary,
  IntegrationInspectionPage, IntegrationInspectionFile, IntegrationInspectionEntry,
} from "@codeswitchos/shared";
import {
  validateCandidateInputs, validateCandidateArtifacts, validateCandidateCreation,
  validateCandidateLookup, validateCandidateHistory, validateInspectionSummary,
  validateInspectionPage, validateInspectionFile, inspectionIdentity, sameCandidate,
} from "./integration-candidates-validation";
import "./IntegrationCandidates.css";
import { IntegrationDestinationPreview } from "./IntegrationDestinationPreview";
import { IntegrationApplicationReviews } from "./IntegrationApplicationReviews";
import type { ApplicationReviewsApi } from "@codeswitchos/shared";

type Api = ApplicationReviewsApi & IntegrationCheckSelectionApi & Pick<CoordinatorApi, "transport" | "getIntegrationCandidateInputs" | "getIntegrationCandidateArtifacts"
  | "createIntegrationCandidate" | "getIntegrationCandidateReceipt" | "retryIntegrationCandidate"
  | "stopIntegrationCandidate" | "getIntegrationCandidateHistory" | "inspectIntegrationCandidate"
  | "getIntegrationInspectionPage" | "getIntegrationInspectionFile"
  | "observeIntegrationDestination" | "getIntegrationDestinationSummary"
  | "getIntegrationDestinationPage" | "stopIntegrationDestination">;
type Pending = {
  request: IntegrationCandidateRequest;
  view: IntegrationCandidateCreation | null;
  receipt: IntegrationCandidateReceipt | null;
  canRetire: boolean;
  inFlight: boolean;
  error: string;
};
type Cache = { pending: Pending | null };
const caches = new WeakMap<Api, Cache>();
function cacheFor(api: Api): Cache {
  let c = caches.get(api);
  if (!c) { c = { pending: null }; caches.set(api, c); }
  return c;
}
const message = (e: unknown): string => e instanceof Error ? e.message : "Candidate data is unavailable. The original request is retained.";
const phaseText = (pending: Pending): string => {
  if (pending.receipt) return "Candidate saved. It has not been checked, approved or applied.";
  switch (pending.view?.phase) {
    case "preparing": return pending.view.stopRequested ? "Stop requested. Waiting for the original operation to finish." : "Combining the selected saved versions.";
    case "persistencePending": return "Saving needs recovery. Retry the same retained input or recover its receipt.";
    case "stopped": return "Creation stopped. Recover its receipt before retiring this request.";
    case "failed": return "Creation ended with an error. Recover its receipt before retiring this request.";
    default: return "Creation reply is unknown. Recover the original request; do not submit a replacement.";
  }
};

export function IntegrationCandidates({ api, projectId, projectRevision }: {
  api: Api; projectId: string | null; projectRevision: number;
}) {
  const cache = cacheFor(api), [, render] = useState(0);
  const [inputs, setInputs] = useState<IntegrationCandidateInputs | null>(null);
  const [versions, setVersions] = useState<Record<string, { items: DependencyArtifact[]; next: number | null }>>({});
  const [chosen, setChosen] = useState<Record<string, string>>({});
  const [history, setHistory] = useState<IntegrationCandidateReceipt[]>([]);
  const [historyRevision, setHistoryRevision] = useState<number | null>(null);
  const [historyNext, setHistoryNext] = useState<number | null>(null);
  const [summary, setSummary] = useState<IntegrationInspectionSummary | null>(null);
  const [page, setPage] = useState<IntegrationInspectionPage | null>(null);
  const [file, setFile] = useState<IntegrationInspectionFile | null>(null);
  const [busy, setBusy] = useState(false), [error, setError] = useState("");
  const [notice, setNotice] = useState("");
  const refresh = useRef<HTMLButtonElement>(null), mounted = useRef(false);
  const scope = `${projectId}:${projectRevision}`;
  const scopeRef = useRef({ api, scope });
  scopeRef.current = { api, scope };
  const headingId = useId(), operation = useRef(0);
  const pending = cache.pending;
  const native = api.transport === "native";

  useEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  useEffect(() => {
    operation.current++;
    setBusy(false); setInputs(null); setVersions({}); setChosen({});
    setHistory([]); setHistoryRevision(null); setHistoryNext(null);
    setSummary(null); setPage(null); setFile(null); setError(""); setNotice("");
  }, [api, scope]);
  const update = () => { if (mounted.current) render(n => n + 1); };
  const acceptView = async (p: Pending, value: unknown) => {
    const view = await validateCandidateCreation(value, p.request);
    if (cache.pending !== p) return;
    if (p.view) {
      if (view.revision < p.view.revision) return;
      if ((view.revision === p.view.revision && !sameCandidate(view, p.view))
        || (p.view.stopRequested && !view.stopRequested)
        || (!p.view.ownerRetained && view.ownerRetained)
        || (p.view.receipt && !sameCandidate(p.view.receipt, view.receipt))) {
        throw new Error("Candidate state changed incompatibly. Recover the original receipt.");
      }
    }
    const priorPhase = phaseText(p);
    p.view = view;
    if (view.receipt) p.receipt = view.receipt;
    p.error = "";
    if (mounted.current && scopeRef.current.api === api && phaseText(p) !== priorPhase) setNotice(phaseText(p));
    update();
  };
  const recover = async (p: Pending, user = true) => {
    if (p.inFlight) return;
    p.inFlight = true; update();
    const oldPhase = phaseText(p);
    try {
      const lookup = await validateCandidateLookup(await api.getIntegrationCandidateReceipt(p.request), p.request);
      if (cache.pending !== p) return;
      if (lookup.creation) await acceptView(p, lookup.creation);
      else if (p.view?.ownerRetained) throw new Error("The retained candidate owner is no longer available. Saved history cannot resume it.");
      p.receipt = lookup.receipt ?? p.receipt;
      p.canRetire = lookup.attempt === "terminal" && !lookup.receipt && !p.view?.ownerRetained;
      p.error = "";
      if (mounted.current && scopeRef.current.api === api && (user || phaseText(p) !== oldPhase)) setNotice(phaseText(p));
    } catch (e) { p.error = message(e); }
    finally { p.inFlight = false; update(); }
  };
  useEffect(() => {
    // Poll only the original request. No selection or mutation is inferred.
    const timer = window.setInterval(() => {
      const p = cache.pending;
      if (p?.view?.ownerRetained && p.view.inFlight && !p.inFlight) void recover(p, false);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [api, cache]);

  const read = async (work: (current: () => boolean) => Promise<void>) => {
    if (busy) return;
    const id = ++operation.current, origin = scope;
    const current = () => mounted.current && operation.current === id && scopeRef.current.api === api && scopeRef.current.scope === origin;
    setBusy(true); setError("");
    try { await work(current); }
    catch (e) { if (current()) setError(message(e)); }
    finally { if (current()) setBusy(false); }
  };
  const loadInputs = () => read(async current => {
    if (!projectId) return;
    const value = validateCandidateInputs(await api.getIntegrationCandidateInputs({ expectedProjectId: projectId }), projectId, inputs ?? undefined);
    if (current()) {
      setInputs(value); setChosen({}); setVersions({});
      setNotice(value.scope ? "Choose one saved version for each assignment." : "An approved plan with two assignments is needed to create a candidate.");
    }
  });
  const loadVersions = (assignment: IntegrationCandidateInputs["assignments"][number], more: boolean) => read(async current => {
    if (!inputs?.scope) return;
    const existing = versions[assignment.assignmentId];
    const request = { scope: inputs.scope, assignmentId: assignment.assignmentId, assignmentGeneration: assignment.assignmentGeneration, beforeRevision: more ? existing?.next ?? null : null };
    const result = validateCandidateArtifacts(await api.getIntegrationCandidateArtifacts(request), request, assignment);
    if (current()) {
      const items = more ? [...(existing?.items ?? []), ...result.items] : result.items;
      if (items.length > 64 || new Set(items.map(i => i.pin.artifactId)).size !== items.length) throw new Error("Saved versions changed. Refresh the assignment versions.");
      setVersions(v => ({ ...v, [assignment.assignmentId]: { items, next: result.nextBeforeRevision } }));
      if (!more) setChosen(v => ({ ...v, [assignment.assignmentId]: "" }));
    }
  });
  const create = async () => {
    if (!inputs?.scope || cache.pending || busy || inputs.projectId !== projectId) return;
    const selected = inputs.assignments.map(a => {
      const selected = versions[a.assignmentId]?.items.find(v => v.pin.artifactId === chosen[a.assignmentId] && v.lifecycleSettled);
      return selected ? { assignmentId: a.assignmentId, assignmentGeneration: a.assignmentGeneration, artifact: selected.pin } : null;
    });
    if (selected.length !== 2 || !selected[0] || !selected[1]) return;
    const request: IntegrationCandidateRequest = { commandId: crypto.randomUUID(), ...inputs.scope, artifacts: [selected[0], selected[1]] };
    const p: Pending = { request, view: null, receipt: null, canRetire: false, inFlight: true, error: "" };
    cache.pending = p; setNotice("Candidate creation requested for the two selected versions."); update();
    try { await acceptView(p, await api.createIntegrationCandidate(request)); }
    catch (e) { p.error = message(e); }
    finally { p.inFlight = false; update(); }
  };
  const control = async (p: Pending, stop: boolean) => {
    // Stop remains usable during receipt/creation IPC and reaches the original
    // token directly; a late older reply is rejected by the monotone validator.
    if (!stop && p.inFlight) return;
    if (!stop) p.inFlight = true;
    update();
    try {
      const value = stop ? await api.stopIntegrationCandidate(p.request) : await api.retryIntegrationCandidate(p.request);
      await acceptView(p, value);
      if (mounted.current && scopeRef.current.api === api) setNotice(stop ? "Stop requested for the original candidate operation." : "Retrying the same retained save.");
    } catch (e) { p.error = message(e); }
    finally { if (!stop) p.inFlight = false; update(); }
  };
  const retire = (p: Pending, trigger: HTMLButtonElement) => {
    if (p.inFlight || p.view?.ownerRetained || (!p.receipt && !p.canRetire) || cache.pending !== p) return;
    if (document.activeElement === trigger) refresh.current?.focus();
    cache.pending = null; setNotice(p.receipt ? "Saved candidate remains in project history." : "The completed unsaved request was retired."); update();
  };
  const loadHistory = (more: boolean) => read(async current => {
    if (!projectId) return;
    const request = { projectId, expectedIndexRevision: more ? historyRevision : null, after: more ? historyNext ?? 0 : 0, limit: 16 };
    const result = await validateCandidateHistory(await api.getIntegrationCandidateHistory(request), request);
    if (current()) {
      const combined = more ? [...history, ...result.items] : result.items;
      if (new Set(combined.map(r => r.record.candidateId)).size !== combined.length || combined.length > 64) throw new Error("Candidate history changed. Refresh saved candidates.");
      setHistory(combined); setHistoryRevision(result.indexRevision); setHistoryNext(result.nextAfter);
      setNotice(`${result.indexRevision} saved candidate${result.indexRevision === 1 ? "" : "s"}.`);
    }
  });
  const inspect = (receipt: IntegrationCandidateReceipt) => read(async current => {
    const r = receipt.record;
    const value = await validateInspectionSummary(await api.inspectIntegrationCandidate({ projectId: r.request.selection.expectedProjectId, candidateId: r.candidateId, expectedRevision: 1, expectedMergeDigest: r.mergeDigest }), receipt);
    const paths = await validateInspectionPage(await api.getIntegrationInspectionPage({ ...inspectionIdentity(value), after: 0, limit: 64 }), value, 0);
    if (current()) { setSummary(value); setPage(paths); setFile(null); setNotice(`${value.totalPaths} changed paths in the saved candidate.`); }
  });
  const nextPaths = () => read(async current => {
    if (!summary || !page || page.nextAfter === null) return;
    const paths = await validateInspectionPage(await api.getIntegrationInspectionPage({ ...inspectionIdentity(summary), after: page.nextAfter, limit: 64 }), summary, page.nextAfter, page.entries.at(-1)?.path);
    if (current()) { setPage(paths); setFile(null); }
  });
  const readFile = (entry: IntegrationInspectionEntry) => read(async current => {
    if (!summary) return;
    const value = await validateInspectionFile(await api.getIntegrationInspectionFile({ ...inspectionIdentity(summary), entryId: entry.entryId }), summary, entry);
    if (current()) { setFile(value); setNotice(`Showing exact saved sides for ${entry.path}.`); }
  });

  return <section className="integration-candidates panel" aria-labelledby={headingId}>
    <h2 id={headingId}>Integration candidates</h2>
    <p>Combine two exact saved worker versions and inspect their changes. A clean merge still needs checks, review and explicit approval before it can be applied.</p>
    {!native && <p>Candidate creation and saved archive inspection require the native desktop app.</p>}
    <div className="candidate-actions">
      <button ref={refresh} disabled={!native || !projectId || busy} onClick={() => void loadInputs()}>Refresh candidate inputs</button>
      <button disabled={!native || !projectId || busy} onClick={() => void loadHistory(false)}>Refresh saved candidates</button>
    </div>
    <p role="status" aria-live="polite" aria-atomic="true">{notice}</p>
    {error && <p role="alert">{error}</p>}
    {inputs?.unavailableReason && <p>An approved plan with two assignments is required. Saved candidates remain readable.</p>}
    {inputs?.scope && <div className="candidate-inputs">
      {inputs.assignments.map(a => {
        const saved = versions[a.assignmentId];
        return <fieldset key={a.assignmentId}>
          <legend>{a.title}</legend>
          {!a.workspaceId && <p>This assignment has no prepared workspace or published versions.</p>}
          <button disabled={busy || !!pending || !a.workspaceId} onClick={() => void loadVersions(a, false)}>Load saved versions for {a.title}</button>
          <label>Saved version for {a.title}
            <select value={chosen[a.assignmentId] ?? ""} disabled={busy || !!pending || !saved} onChange={e => setChosen(v => ({ ...v, [a.assignmentId]: e.target.value }))}>
              <option value="">Choose a saved version</option>
              {saved?.items.map(v => <option key={v.pin.artifactId} value={v.pin.artifactId} disabled={!v.lifecycleSettled}>
                Version {v.pin.revision} · {v.fileCount} files · {v.pin.workingTreeDigest.slice(0, 12)}{v.lifecycleSettled ? "" : " · settlement pending"}
              </option>)}
            </select>
          </label>
          {saved?.next !== null && saved?.next !== undefined && <button disabled={busy || !!pending} onClick={() => void loadVersions(a, true)}>Load older versions for {a.title}</button>}
          {chosen[a.assignmentId] && <details><summary>Exact selected version</summary><pre>{JSON.stringify(saved?.items.find(v => v.pin.artifactId === chosen[a.assignmentId])?.pin, null, 2)}</pre></details>}
        </fieldset>;
      })}
      <button disabled={busy || !!pending || inputs.assignments.some(a => !chosen[a.assignmentId])} onClick={() => void create()}>Create candidate from selected versions</button>
    </div>}
    {pending && <article className="candidate-pending" aria-label="Original candidate request">
      <h3>Original candidate request</h3>
      <p>Project {pending.request.selection.expectedProjectId}{pending.request.selection.expectedProjectId !== projectId ? " — another project" : ""}</p>
      <p>{phaseText(pending)}</p>
      {pending.error && <p role="alert">{pending.error}</p>}
      <details><summary>Exact request</summary><pre>{JSON.stringify(pending.request, null, 2)}</pre></details>
      <div className="candidate-actions">
        <button disabled={pending.inFlight} onClick={() => void recover(pending)}>Recover original candidate receipt</button>
        <button disabled={(pending.view !== null && !pending.view.ownerRetained) || pending.view?.stopRequested} onClick={() => void control(pending, true)}>Stop candidate creation</button>
        {pending.view?.phase === "persistencePending" && <button disabled={pending.inFlight || pending.view.stopRequested} onClick={() => void control(pending, false)}>Retry same candidate save</button>}
        {pending.receipt && <button disabled={busy || !!pending.view?.ownerRetained} onClick={() => void inspect(pending.receipt!)}>Inspect saved candidate</button>}
        {!pending.view?.ownerRetained && (pending.receipt || pending.canRetire) && <button disabled={pending.inFlight} onClick={e => retire(pending, e.currentTarget)}>Finish reviewing original request</button>}
      </div>
    </article>}
    {history.map(receipt => <article key={receipt.record.candidateId} className="candidate-history">
      <h3>{receipt.record.outcome === "clean" ? "Clean candidate" : `${receipt.record.conflictCount} merge conflicts`}</h3>
      <p>Versions {receipt.record.request.artifacts.map(p => p.artifact.revision).join(" + ")} · Candidate {receipt.record.candidateId}</p>
      <p>No check, review or application approval is implied.</p>
      <button disabled={busy || !!pending?.view?.ownerRetained} onClick={() => void inspect(receipt)}>Inspect candidate {receipt.record.candidateId}</button>
    </article>)}
    {historyNext !== null && <button disabled={busy} onClick={() => void loadHistory(true)}>Load more saved candidates</button>}
    <IntegrationCheckSelection
      api={api} projectId={projectId} projectRevision={projectRevision}
      candidates={pending?.receipt && !history.some(r => r.record.candidateId === pending.receipt?.record.candidateId) ? [...history, pending.receipt] : history}
      creationRetained={!!pending?.view?.ownerRetained || !!pending?.inFlight}
    />
    <IntegrationDestinationPreview
      api={api}
      projectId={projectId}
      projectRevision={projectRevision}
      candidates={pending?.receipt && !history.some(r => r.record.candidateId === pending.receipt?.record.candidateId)
        ? [...history, pending.receipt] : history}
      creationRetained={!!pending?.view?.ownerRetained || !!pending?.inFlight}
    />
    <IntegrationApplicationReviews
      api={api}
      projectId={projectId}
      projectRevision={projectRevision}
      candidates={pending?.receipt && !history.some(r => r.record.candidateId === pending.receipt?.record.candidateId)
        ? [...history, pending.receipt] : history}
      creationRetained={!!pending?.view?.ownerRetained || !!pending?.inFlight}
    />
    {summary && page && <section className="candidate-inspection" aria-label="Saved candidate inspection">
      <h3>{summary.receipt.record.outcome === "clean" ? "Combined changes" : "Unresolved changes and conflict sides"}</h3>
      <p>{summary.totalPaths} changed paths. Merge digest <code>{summary.receipt.record.mergeDigest}</code>.</p>
      {summary.receipt.record.outcome === "conflicts" && <p>Conflicts prevent creation of a combined tree. Inspect the original baseline and each worker version below.</p>}
      {page.entries.length === 0 && <p>No changed paths.</p>}
      <ul>{page.entries.map(entry => <li key={entry.entryId}>
        <button disabled={busy} onClick={() => void readFile(entry)}>{entry.path} — {entry.change}</button>
        {entry.conflictReasons.length > 0 && <span> · {entry.conflictReasons.join(", ")}</span>}
      </li>)}</ul>
      <p>Paths {page.entries.length ? page.after + 1 : 0}–{page.after + page.entries.length} of {page.totalPaths}</p>
      {page.nextAfter !== null && <button disabled={busy} onClick={() => void nextPaths()}>Next changed paths</button>}
      {file && <section aria-label={`Saved file ${file.entry.path}`}>
        <h4>{file.entry.path}</h4>
        {file.entry.collisionRoot && <p>File/directory collision at {file.entry.collisionRoot}</p>}
        <div className="candidate-sides">{(["baseline", "left", "right", "merged"] as const).map(key => {
          const side = file.sides[key];
          const label = key === "baseline" ? "Original baseline" : key === "merged" ? "Combined result" : `Worker version ${key === "left" ? 1 : 2} (saved version ${summary.receipt.record.request.artifacts[key === "left" ? 0 : 1].artifact.revision})`;
          return <article key={key} aria-label={label}>
            <h5>{label}</h5>
            {side.fingerprint && <p>{side.fingerprint.bytes} bytes · mode {side.fingerprint.executable ? "100755" : "100644"}<br /><code>{side.fingerprint.contentHash}</code></p>}
            {side.kind === "text" ? <pre tabIndex={0} aria-label={`${label} exact text`}>{side.text}</pre>
              : <p>{side.kind === "absent" ? (key === "merged" && summary.receipt.record.outcome === "conflicts" ? "No combined tree exists." : "File absent.")
                : side.kind === "binary" ? "Binary or control-containing content. Exact bytes are not displayed."
                  : "File exceeds the 64 KiB text preview limit. No partial text is displayed."}</p>}
          </article>;
        })}</div>
      </section>}
    </section>}
  </section>;
}
