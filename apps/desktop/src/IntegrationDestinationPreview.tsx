import { useEffect, useId, useRef, useState } from "react";
import type {
  CoordinatorApi, IntegrationCandidateReceipt, IntegrationDestinationRequest,
  IntegrationDestinationSummary, IntegrationDestinationPage, IntegrationDestinationIssue,
  IntegrationDestinationBlocker, IntegrationFileFingerprint,
} from "@codeswitchos/shared";
import {
  destinationRequest, destinationIdentity, validateDestinationSummary,
  validateDestinationPage, validateDestinationStop, sameCandidate,
} from "./integration-candidates-validation";

type Api = Pick<CoordinatorApi, "transport" | "observeIntegrationDestination"
  | "getIntegrationDestinationSummary" | "getIntegrationDestinationPage" | "stopIntegrationDestination">;
type Observation = {
  request: IntegrationDestinationRequest;
  receipt: IntegrationCandidateReceipt;
  originScope: string;
  summary: IntegrationDestinationSummary | null;
  page: IntegrationDestinationPage | null;
  reading: boolean;
  stopping: boolean;
  stopRequested: boolean;
  error: string;
};
type Cache = { observation: Observation | null; listeners: Set<() => void> };
const caches = new WeakMap<Api, Cache>();
function cacheFor(api: Api): Cache {
  let cache = caches.get(api);
  if (!cache) {
    cache = { observation: null, listeners: new Set() };
    caches.set(api, cache);
  }
  return cache;
}
function notify(cache: Cache) {
  for (const listener of cache.listeners) listener();
}
const message = (error: unknown) => error instanceof Error ? error.message : "Destination preview is unavailable. The original candidate selection is retained.";
const issueLabels: Record<IntegrationDestinationIssue, string> = {
  workingDiffersFromBaseline: "Destination differs from the captured baseline",
  changedSinceCapture: "Changed since the original capture",
  unselectedDirtyAtCapture: "An unselected local change was present at capture",
  pathCollision: "A destination path collides with this change",
  ancestorObstruction: "A parent path prevents access",
  indexConflict: "Git index has an unresolved conflict",
  indexDiffersFromBaseline: "Git index differs from the captured baseline",
};
const blockerLabels: Record<IntegrationDestinationBlocker, string> = {
  currentInputsUnavailable: "The original candidate inputs are no longer eligible",
  headChanged: "HEAD differs from the original capture",
  indexConflicts: "The Git index contains unresolved conflicts",
  affectedPathsNeedReview: "Affected destination paths need review",
  completeChecksUnavailable: "Complete required check evidence is unavailable",
};
function Fingerprint({ value, label }: { value: IntegrationFileFingerprint | null; label: string }) {
  return <div>
    <strong>{label}</strong>
    {value ? <p>{value.bytes} bytes · mode {value.executable ? "100755" : "100644"}<br />
      Content SHA256 <code>{value.contentHash}</code><br />Git object <code>{value.gitObjectId}</code></p>
      : <p>No regular file fingerprint.</p>}
  </div>;
}

/** Read-only samples remain associated with their original candidate across navigation. */
export function IntegrationDestinationPreview({ api, projectId, projectRevision, candidates, creationRetained = false }: {
  api: Api;
  projectId: string | null;
  projectRevision: number;
  candidates: IntegrationCandidateReceipt[];
  creationRetained?: boolean;
}) {
  const cache = cacheFor(api), [, render] = useState(0);
  const [selected, setSelected] = useState("");
  const select = useRef<HTMLSelectElement>(null);
  const headingRef = useRef<HTMLHeadingElement>(null);
  const heading = useId(), scope = `${projectId}:${projectRevision}`;
  const observation = cache.observation;
  const native = api.transport === "native";
  const eligible = candidates.filter(c => c.record.request.selection.expectedProjectId === projectId);
  const candidate = eligible.find(c => c.record.candidateId === selected);
  const working = !!observation && (observation.reading || observation.stopping);

  useEffect(() => {
    const listener = () => render(value => value + 1);
    cache.listeners.add(listener);
    return () => { cache.listeners.delete(listener); };
  }, [cache]);
  useEffect(() => { setSelected(""); }, [api, scope]);

  const read = async (original: Observation, recover: boolean) => {
    if (original.reading || original.stopping || cache.observation !== original) return;
    original.reading = true;
    original.error = "";
    notify(cache);
    try {
      const raw = recover
        ? await api.getIntegrationDestinationSummary(original.request)
        : await api.observeIntegrationDestination(original.request);
      const summary = validateDestinationSummary(raw, original.receipt);
      if (cache.observation !== original) return;
      if (original.summary && !sameCandidate(summary, original.summary)) {
        throw new Error("The retained destination sample changed. Start a fresh explicit destination check.");
      }
      original.summary = summary;
      // A completed reply can arrive after Stop. It remains a frozen sample;
      // do not continue reading pages after the cancellation request.
      if (!original.stopRequested) {
        const rawPage = await api.getIntegrationDestinationPage({ ...destinationIdentity(summary), after: 0, limit: 64 });
        const page = validateDestinationPage(rawPage, summary, 0);
        if (cache.observation === original) original.page = page;
      }
    } catch (error) {
      if (cache.observation === original) original.error = message(error);
    } finally {
      original.reading = false;
      notify(cache);
    }
  };
  const check = () => {
    if (!native || working || creationRetained || !candidate || candidate.record.outcome !== "clean") return;
    const original: Observation = {
      request: destinationRequest(candidate), receipt: candidate, originScope: scope,
      summary: null, page: null, reading: false, stopping: false, stopRequested: false, error: "",
    };
    cache.observation = original;
    void read(original, false);
  };
  const stop = async (original: Observation) => {
    if (original.stopping || original.stopRequested || cache.observation !== original) return;
    original.stopping = true;
    original.stopRequested = true;
    notify(cache);
    try {
      validateDestinationStop(await api.stopIntegrationDestination(original.request), original.request);
    } catch (error) {
      if (cache.observation === original) original.error = message(error);
    } finally {
      original.stopping = false;
      notify(cache);
    }
  };
  const page = async (original: Observation, first: boolean) => {
    const summary = original.summary;
    if (!summary || original.reading || original.stopping || original.stopRequested || cache.observation !== original) return;
    const after = first ? 0 : original.page?.nextAfter;
    if (after === null || after === undefined) return;
    original.reading = true;
    original.error = "";
    notify(cache);
    try {
      const raw = await api.getIntegrationDestinationPage({ ...destinationIdentity(summary), after, limit: 64 });
      const next = validateDestinationPage(raw, summary, after, first ? undefined : original.page?.entries.at(-1)?.path);
      if (cache.observation === original) original.page = next;
    } catch (error) {
      if (cache.observation === original) original.error = message(error);
    } finally {
      original.reading = false;
      notify(cache);
    }
  };
  const discard = (original: Observation, button: HTMLButtonElement) => {
    if (original.reading || original.stopping || cache.observation !== original) return;
    if (document.activeElement === button) {
      if (select.current && !select.current.disabled) select.current.focus();
      else headingRef.current?.focus();
    }
    cache.observation = null;
    notify(cache);
  };
  const status = !observation ? "No destination has been observed."
    : observation.stopping ? "Requesting Stop for the original destination observation."
      : observation.reading ? observation.stopRequested ? "Stop requested; waiting for the original reply." : "Reading the selected candidate's destination."
        : observation.stopRequested ? "Stop requested. Any displayed sample remains frozen."
          : observation.summary ? "Frozen destination preview received. It does not authorize application."
            : "The destination reply is unavailable. Recover the retained sample or explicitly start a fresh check.";

  return <section className="candidate-destination" aria-labelledby={heading}>
    <h3 id={heading} ref={headingRef} tabIndex={-1}>Destination preview</h3>
    <p>Choose a saved clean candidate, then check its original project checkout. This reads affected paths and Git metadata without changing files.</p>
    <label>Saved candidate for destination preview
      <select ref={select} value={selected} disabled={!native || working || creationRetained} onChange={event => setSelected(event.target.value)}>
        <option value="">Choose a saved candidate</option>
        {eligible.map(receipt => <option key={receipt.record.candidateId} value={receipt.record.candidateId} disabled={receipt.record.outcome !== "clean"}>
          {receipt.record.candidateId} · versions {receipt.record.request.artifacts.map(a => a.artifact.revision).join(" + ")}
          {receipt.record.outcome === "conflicts" ? " · resolve merge conflicts first" : ""}
        </option>)}
      </select>
    </label>
    <button disabled={!native || working || creationRetained || candidate?.record.outcome !== "clean"} onClick={check}>Check destination</button>
    {!native && <p>Destination preview requires the native desktop app.</p>}
    {eligible.length === 0 && <p>Refresh saved candidates to choose a version.</p>}
    <p role="status" aria-live="polite" aria-atomic="true">{status}</p>
    {observation && <article aria-label="Original destination observation">
      <h4>Frozen destination preview</h4>
      <p>Candidate <code>{observation.request.candidateId}</code><br />Project <code>{observation.request.projectId}</code>
        {observation.request.projectId !== projectId ? " — another project" : ""}</p>
      <p>Files may have changed since this sample was taken. Recovering it or paging through it does not read the checkout again. Use Check destination for a fresh observation.</p>
      {observation.originScope !== scope && <p>The project selection changed after this observation was requested. These results still belong to the original candidate.</p>}
      {observation.error && <p role="alert">{observation.error}</p>}
      <div className="candidate-actions">
        <button disabled={working || observation.stopRequested} onClick={() => void read(observation, true)}>Recover frozen destination preview</button>
        <button disabled={observation.stopping || observation.stopRequested} onClick={() => void stop(observation)}>Stop destination observation</button>
        <button disabled={working} onClick={event => discard(observation, event.currentTarget)}>Dismiss destination preview</button>
      </div>
      {observation.summary && <>
        <h5>Observed repository metadata</h5>
        <dl>
          <dt>HEAD at original capture</dt><dd><code>{observation.summary.sourceHead ?? "No commit"}</code></dd>
          <dt>HEAD in this sample</dt><dd><code>{observation.summary.observedHead ?? "No commit"}</code></dd>
          <dt>HEAD changed</dt><dd>{observation.summary.headChanged ? "Yes" : "No"}</dd>
          <dt>Index SHA256</dt><dd><code>{observation.summary.indexHash ?? "Index absent"}</code></dd>
          <dt>Index entries / conflicted paths</dt><dd>{observation.summary.indexEntryCount} / {observation.summary.indexConflictPathCount}</dd>
          <dt>Affected paths needing review</dt><dd>{observation.summary.issuePaths} of {observation.summary.totalPaths}</dd>
          <dt>Original inputs eligible when observed</dt><dd>{observation.summary.currentInputsAtObservation ? "Yes" : "No"}</dd>
        </dl>
        <p>This is a non-atomic sample of affected paths and index metadata. Unrelated working files were not inspected. The current index was compared with the captured baseline; no historical index comparison is available.</p>
        <h5>Application remains unavailable</h5>
        <ul>{observation.summary.blockers.map(blocker => <li key={blocker}>{blockerLabels[blocker]}</li>)}</ul>
        <p>No check result or approval is created by this preview. Journaled application remains a separate, unavailable step.</p>
        <details><summary>Exact sample identity</summary><pre>{JSON.stringify({ ...destinationIdentity(observation.summary), candidateContentDigest: observation.summary.candidateContentDigest, candidateSource: observation.summary.candidateSource }, null, 2)}</pre></details>
        {observation.page && <section aria-label="Observed affected paths">
          <h5>Affected destination paths</h5>
          {observation.page.entries.length === 0 && <p>No affected paths.</p>}
          {observation.page.entries.map(entry => <details key={entry.path}>
            <summary>{entry.path} — {entry.change} · {entry.issues.length ? `${entry.issues.length} review issue${entry.issues.length === 1 ? "" : "s"}` : "no affected-path issues observed"}</summary>
            <p>Observed kind: {entry.destinationKind}{entry.obstructionPath ? ` · obstructed by ${entry.obstructionPath}` : ""}</p>
            <ul>{entry.issues.map(issue => <li key={issue}>{issueLabels[issue]}</li>)}</ul>
            <p>{!entry.capturedWorkingObserved ? "This path was not observed at the original capture."
              : entry.changedSinceCapture ? "The observed path changed since capture." : "No change since capture was observed for this path."}</p>
            <div className="candidate-sides">
              <Fingerprint label="Captured baseline" value={entry.baseline} />
              <Fingerprint label="Candidate result" value={entry.candidate} />
              <Fingerprint label="Observed destination" value={entry.destination} />
            </div>
            <h6>Observed index entries</h6>
            {entry.index.length ? <ul>{entry.index.map(index => <li key={index.stage}>
              Stage {index.stage} · mode {index.executable ? "100755" : "100644"} · <code>{index.gitObjectId}</code>
              {index.assumeValid ? " · assume-valid flag set" : ""}
            </li>)}</ul> : <p>Path absent from the index.</p>}
            <details><summary>Capture comparison fingerprint</summary><p><code>{entry.capturedWorkingFingerprint ?? "No captured regular-file fingerprint"}</code></p><p>This fingerprint includes file mode and bytes; it is distinct from content SHA256.</p></details>
          </details>)}
          <p>Paths {observation.page.entries.length ? observation.page.after + 1 : 0}–{observation.page.after + observation.page.entries.length} of {observation.page.totalPaths}</p>
          <div className="candidate-actions">
            {observation.page.after > 0 && <button disabled={working || observation.stopRequested} onClick={() => void page(observation, true)}>First observed paths</button>}
            {observation.page.nextAfter !== null && <button disabled={working || observation.stopRequested} onClick={() => void page(observation, false)}>Next observed paths</button>}
          </div>
        </section>}
      </>}
    </article>}
  </section>;
}
