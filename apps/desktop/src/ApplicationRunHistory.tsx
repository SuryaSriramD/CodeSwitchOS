import { useEffect, useId, useRef, useState } from "react";
import type {
  ApplicationReviewsApi, ApplicationReviewReceipt, ApplicationRunHistorySummary,
  ApplicationRunReadView, ApplicationRunPinnedRequest, ApplicationRunStepsRequest,
  ApplicationRunStepsSummary, ApplicationRunStepPage, ApplicationRunClassificationSummary,
  ApplicationRunClassificationPage, ApplicationRunClassificationPageRequest, ReviewReadRequest,
  ReviewFileObservation,
} from "@codeswitchos/shared";
import { classificationKinds } from "./application-reviews-validation";
import { acceptRunRead, validateRunRead, validateRunStepPage, validateRunClassificationPage } from "./application-runs-validation";

type Api = ApplicationReviewsApi & { transport: "native" | "browser-preview"; };
type Read = {
  request: ReviewReadRequest | ApplicationRunPinnedRequest | ApplicationRunStepsRequest;
  kind: ApplicationRunReadView["kind"];
  history?: ApplicationRunHistorySummary;
  view: ApplicationRunReadView | null;
  epoch: number;
  originalPending: boolean;
  absent: boolean;
  statusEpoch: number;
  statusPending: boolean;
  statusRetryPending: boolean;
  stopEpoch: number;
  stopPending: boolean;
  stopRetryPending: boolean;
  stopIntent: boolean;
  error: string;
};
type Page = {
  owner: Read;
  epoch: number;
  primaryPending: boolean;
  retryPending: boolean;
} & (
    | { kind: "steps"; request: ApplicationRunStepsRequest; summary: ApplicationRunStepsSummary; }
    | { kind: "classification"; request: ApplicationRunClassificationPageRequest; summary: ApplicationRunClassificationSummary; previousPath?: string; }
  );
type Cache = {
  receipt: ApplicationReviewReceipt | null;
  history: ApplicationRunHistorySummary | null;
  read: Read | null;
  page: Page | null;
  steps: ApplicationRunStepPage | null;
  classification: ApplicationRunClassificationPage | null;
  pageEpoch: number;
  notice: string;
  listeners: Set<() => void>;
};
const caches = new WeakMap<Api, Cache>();
const cacheFor = (api: Api): Cache => {
  let cache = caches.get(api);
  if (!cache) {
    cache = { receipt: null, history: null, read: null, page: null, steps: null, classification: null, pageEpoch: 0, notice: "", listeners: new Set() };
    caches.set(api, cache);
  }
  return cache;
};
const notify = (cache: Cache) => { for (const listener of cache.listeners) listener(); };
const unavailable = "The original read reply is unavailable or could not be verified. Recover its status; no application was requested.";
const readBusy = (read: Read | null): boolean => !!read && (read.originalPending || !!read.view?.inFlight || (!read.view && !read.absent));
const busy = (cache: Cache): boolean => readBusy(cache.read) || !!cache.page && (cache.page.primaryPending || cache.page.retryPending);
function useCache(api: Api): Cache {
  const cache = cacheFor(api), [, render] = useState(0);
  useEffect(() => {
    const listener = () => render(n => n + 1); cache.listeners.add(listener);
    return () => { cache.listeners.delete(listener); };
  }, [cache]);
  return cache;
}
export function useApplicationRunBusy(api: Api): boolean { return busy(useCache(api)); }
function stateText(read: Read): string {
  if (read.absent && !read.view) return "No retained native read was found. This does not restore an application owner.";
  if (!read.view || read.view.inFlight) return read.stopIntent ? "Stop requested for the original read; waiting for its status." : "Reading the selected review's application history.";
  if (read.view.phase === "failed") return "The original read failed. The saved review remains available.";
  if (read.view.phase === "stopped") return "The original read stopped. No application was requested.";
  return read.kind === "runClassify" ? "A frozen checkout comparison was recorded." : "The selected application history read completed.";
}
function accept(cache: Cache, read: Read, value: unknown): void {
  if (cache.read !== read) return;
  const parsed = validateRunRead(value, read.request, read.kind, read.history);
  const previous = stateText(read);
  read.view = acceptRunRead(read.view, parsed);
  read.stopIntent ||= read.view.stopRequested;
  read.error = "";
  if (!read.view.inFlight) { read.epoch++; read.originalPending = false; }
  if (read.view.stopRequested || !read.view.inFlight) {
    read.stopEpoch++; read.stopPending = false; read.stopRetryPending = false;
  }
  if (read.view.result?.kind === "runHistory") {
    cache.history = read.view.result.summary;
    cache.receipt = cache.history.receipt;
  }
  if (stateText(read) !== previous) cache.notice = stateText(read);
  notify(cache);
}
async function start(api: Api, cache: Cache, kind: Read["kind"], after?: number): Promise<void> {
  if (api.transport !== "native" || !cache.receipt || busy(cache)) return;
  if (kind !== "runHistory" && !cache.history?.history) return;
  const request: ReviewReadRequest = { request: cache.receipt.request, readId: crypto.randomUUID() };
  const pinned = kind === "runHistory" ? request : { ...request, historyReadId: cache.history!.historyReadId, ...(kind === "runSteps" ? { after: after ?? 0 } : {}) };
  const read: Read = {
    request: pinned, kind, history: kind === "runHistory" ? undefined : cache.history ?? undefined,
    view: null, epoch: 1, originalPending: true, absent: false, statusEpoch: 1, statusPending: false, statusRetryPending: false,
    stopEpoch: 1, stopPending: false, stopRetryPending: false, stopIntent: false, error: "",
  };
  cache.read = read; cache.page = null; cache.pageEpoch++; cache.steps = null; cache.classification = null;
  if (kind === "runHistory") cache.history = null;
  cache.notice = stateText(read); notify(cache);
  const epoch = read.epoch, current = () => cache.read === read && read.epoch === epoch;
  try {
    const result = kind === "runHistory" ? await api.readApplicationRunHistory(request)
      : kind === "runSteps" ? await api.readApplicationRunSteps(pinned as ApplicationRunStepsRequest)
        : kind === "runInspect" ? await api.inspectApplicationRun(pinned as ApplicationRunPinnedRequest)
          : await api.classifyApplicationRun(pinned as ApplicationRunPinnedRequest);
    if (current()) accept(cache, read, result);
  } catch { if (current()) read.error = unavailable; }
  finally { if (current()) { read.originalPending = false; notify(cache); } }
}
/** Called only by the explicit button on an authenticated saved-review card. */
export function readApplicationHistory(api: Api, receipt: ApplicationReviewReceipt): void {
  const cache = cacheFor(api);
  if (api.transport !== "native" || busy(cache)) return;
  cache.receipt = receipt;
  void start(api, cache, "runHistory");
}
async function recover(api: Api, cache: Cache, read: Read, retry = false): Promise<void> {
  if (cache.read !== read || (retry ? read.statusRetryPending || !read.statusPending : read.statusPending)) return;
  if (retry) read.statusRetryPending = true; else read.statusPending = true;
  const epoch = read.statusEpoch, current = () => cache.read === read && read.statusEpoch === epoch;
  notify(cache);
  try {
    const result = await api.getApplicationReviewReadStatus({ request: read.request.request, readId: read.request.readId });
    if (!current()) return;
    if (result === null) {
      if (read.originalPending || read.view?.inFlight) read.error = "No cached status was returned. The original read remains unresolved.";
      else if (!read.view) { read.absent = true; read.error = ""; cache.notice = stateText(read); }
    } else accept(cache, read, result);
    // A valid status reply retires both status waits, even if the original work
    // is still running. It does not retire that work without terminal evidence.
    read.statusEpoch++; read.statusPending = false; read.statusRetryPending = false;
  } catch { if (current()) read.error = unavailable; }
  finally {
    if (current()) { if (retry) read.statusRetryPending = false; else read.statusPending = false; }
    notify(cache);
  }
}
async function stop(api: Api, cache: Cache, read: Read, retry = false): Promise<void> {
  if (cache.read !== read || read.view?.stopRequested || (read.view && !read.view.inFlight)
    || (retry ? read.stopRetryPending || !read.stopPending : read.stopPending)) return;
  read.stopIntent = true;
  if (retry) read.stopRetryPending = true; else read.stopPending = true;
  const epoch = read.stopEpoch, current = () => cache.read === read && read.stopEpoch === epoch;
  cache.notice = "Stop requested for this original history read."; notify(cache);
  try {
    const result = await api.stopApplicationReviewRead({ request: read.request.request, readId: read.request.readId });
    if (current()) accept(cache, read, result);
  } catch { if (current()) read.error = "The Stop reply is unavailable. Retry the same original Stop or recover status."; }
  finally {
    if (current()) { if (retry) read.stopRetryPending = false; else read.stopPending = false; }
    notify(cache);
  }
}
async function fetchPage(api: Api, cache: Cache, page: Page, retry = false): Promise<void> {
  if (cache.page !== page || (retry ? page.retryPending : page.primaryPending)) return;
  if (retry) page.retryPending = true; else page.primaryPending = true;
  const current = () => cache.page === page && cache.pageEpoch === page.epoch && cache.read === page.owner;
  notify(cache);
  try {
    if (page.kind === "steps") {
      const value = await api.getApplicationRunStepPage(page.request);
      if (!current()) return;
      cache.steps = validateRunStepPage(value, page.request, page.owner.history!, page.summary);
    } else {
      const value = await api.getApplicationRunClassificationPage(page.request);
      if (!current()) return;
      cache.classification = validateRunClassificationPage(value, page.request, page.summary, page.previousPath);
    }
    cache.pageEpoch++; cache.page = null; page.owner.error = "";
    cache.notice = "The exact saved page was read.";
  } catch { if (current()) page.owner.error = "The saved page reply is unavailable. Retry the same cached page; refresh history if its source changed."; }
  finally {
    if (current()) { if (retry) page.retryPending = false; else page.primaryPending = false; }
    notify(cache);
  }
}
function loadPage(api: Api, cache: Cache, after = 0): void {
  const read = cache.read, result = read?.view?.result;
  if (!read || !result || busy(cache) || !cache.history?.history) return;
  let page: Page;
  const fields = { owner: read, epoch: ++cache.pageEpoch, primaryPending: false, retryPending: false };
  if (result.kind === "runSteps") {
    page = { ...fields, kind: "steps", request: read.request as ApplicationRunStepsRequest, summary: result.summary };
  } else if (result.kind === "runClassify") {
    page = {
      ...fields, kind: "classification", request: {
        ...read.request, historyReadId: cache.history.historyReadId,
        manifestDigest: result.summary.manifestDigest, after
      }, summary: result.summary,
      previousPath: after === 0 ? undefined : cache.classification?.entries.at(-1)?.path
    };
  } else return;
  cache.page = page; void fetchPage(api, cache, page);
}
function time(value: number): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? `Unix time ${value} ms` : date.toLocaleString();
}
const labels = {
  before: "Matches the saved before state", staged: "Matching staged bytes observed",
  after: "Matches the saved after state", displaced: "Matching displaced original observed",
  diverged: "Differs from saved states", unknown: "Unknown",
};
function FileFacts({ value, label }: { value: ReviewFileObservation | null; label: string; }) {
  return <div><strong>{label}</strong>{value ? <p>{value.fingerprint.bytes} bytes · mode {value.mode.toString(8)} · uid {value.uid} · gid {value.gid}<br />
    Device {value.identity.device} · inode {value.identity.inode}<br /><code>{value.fingerprint.contentHash}</code><br />
    Caller-accessible metadata: {value.callerAccessibleXattrs.count} attributes · <code>{value.callerAccessibleXattrs.sha256}</code></p>
    : <p>No regular-file observation in this field.</p>}</div>;
}
export function ApplicationRunHistory({ api, projectId, otherReadBusy = false }: {
  api: Api; projectId: string | null; otherReadBusy?: boolean;
}) {
  const cache = useCache(api), heading = useId(), focusTarget = useRef<HTMLHeadingElement>(null);
  const read = cache.read, receipt = cache.receipt, saved = cache.history, h = saved?.history;
  const native = api.transport === "native", currentProject = receipt?.request.projectId === projectId;
  const blocked = !native || !currentProject || otherReadBusy || busy(cache);
  const result = read?.view?.result, comparison = result?.kind === "runClassify" ? result.summary : null;
  return <section aria-labelledby={heading}>
    <h4 id={heading} ref={focusTarget} tabIndex={-1}>Application run history</h4>
    <p>Select “Read application history” on a saved review. These reads cannot start, restore or approve an application.</p>
    <p role="status" aria-live="polite">{cache.notice}</p>
    {!native && <p>Application history requires the native desktop app.</p>}
    {receipt && <article aria-label={`Application history for review ${receipt.request.commandId}`}>
      <p>Review <code>{receipt.request.commandId}</code> · Candidate <code>{receipt.request.candidateId}</code><br />
        Project <code>{receipt.request.projectId}</code>{!currentProject && " — another project; recovery remains tied to this original review."}</p>
      <button disabled={blocked} onClick={() => void start(api, cache, "runHistory")}>Refresh recorded history</button>
      <button disabled={busy(cache)} onClick={event => {
        if (document.activeElement === event.currentTarget) focusTarget.current?.focus();
        cache.read = null; cache.receipt = null; cache.history = null; cache.page = null; cache.pageEpoch++;
        cache.steps = null; cache.classification = null; cache.notice = "The history panel was closed. Saved records remain available."; notify(cache);
      }}>Close selected history</button>
      {read && <>
        <p>{stateText(read)}</p>
        {read.error && <p role="alert">{read.error}</p>}
        <div className="candidate-actions">
          <button disabled={!native || read.statusPending} onClick={() => void recover(api, cache, read)}>Recover original history read</button>
          {read.statusPending && <button disabled={read.statusRetryPending} onClick={() => void recover(api, cache, read, true)}>Retry original status read</button>}
          <button disabled={!native || read.stopPending || !!read.view?.stopRequested || (!!read.view && !read.view.inFlight)} onClick={() => void stop(api, cache, read)}>Stop original history read</button>
          {read.stopPending && !read.view?.stopRequested && <button disabled={read.stopRetryPending} onClick={() => void stop(api, cache, read, true)}>Retry original history Stop</button>}
          {cache.page && <button disabled={cache.page.retryPending} onClick={() => { if (cache.page) void fetchPage(api, cache, cache.page, true); }}>Retry same recorded page</button>}
        </div>
      </>}
      {saved && <>
        <p>Recorded history read {time(saved.completedAtUnixMs)}. This is a non-atomic history sample; refresh explicitly for later records.</p>
        {!h ? <p>No application run was recorded for this saved review in this read.</p> : <>
          <p>Operation <code>{h.operationId}</code> · Journal revision {h.revision}<br />Manifest <code>{h.manifestDigest}</code></p>
          <p>{h.claimCount} recorded claims · {h.observationCount} recorded observations · Original Stop {h.stopRequested ? "requested" : "not recorded"}.</p>
          <p>{h.outcome === "primitiveComplete" ? "The recorded filesystem sequence finished; application approval and writer release are not established."
            : h.outcome === "reconciliationRequired" ? "The recorded attempt needs reconciliation."
              : h.outcome === "stopped" ? "The recorded attempt stopped." : "No terminal outcome is recorded."}</p>
          <p>The writer reservation remains retained. {h.writerReconciliationRequired ? "Its recorded state requires reconciliation." : "This read supplies no release proof."}</p>
          <details><summary>Saved source</summary><code>{h.source.commandId}</code> · event <code>{h.source.eventId}</code> · sequence {h.source.eventSequence}</details>
          <div className="candidate-actions">
            <button disabled={blocked} onClick={() => void start(api, cache, "runSteps", 0)}>Read first recorded steps</button>
            <button disabled={blocked} onClick={() => void start(api, cache, "runInspect")}>Inspect retained review data</button>
            <button disabled={blocked} onClick={() => void start(api, cache, "runClassify")}>Compare current checkout</button>
          </div>
        </>}
      </>}
      {result?.kind === "runSteps" && <section aria-label="Recorded application steps">
        <p>Step read completed {time(result.summary.completedAtUnixMs)} · {result.summary.entryCount} saved sequence slots.</p>
        <button disabled={busy(cache) || otherReadBusy} onClick={() => loadPage(api, cache)}>Show saved step page</button>
        {cache.steps && <>
          {cache.steps.entries.length === 0 && <p>No claimed steps in this page.</p>}
          {cache.steps.entries.map(step => <details key={step.sequence}><summary>Step {step.sequence + 1} · {step.claim?.kind ?? step.observation?.claim.kind ?? "unverifiable claim"} · {step.claim?.path ?? step.observation?.claim.path ?? "path unavailable"}</summary>
            {step.issues.map(issue => <p role="alert" key={issue}>{issue === "unverifiableClaim" ? "The separate claim record could not be authenticated." : "The observation record could not be authenticated."}</p>)}
            {step.observationPending && <p>No authenticated observation is saved for this claim. This does not establish whether a filesystem effect occurred.</p>}
            {step.claim && <><p>Original claim: parent device {step.claim.parent.device} · inode {step.claim.parent.inode}<br />
              Installed mode {step.claim.installedMode?.toString(8) ?? "not applicable"} · retained name {step.claim.retainedName ?? "none"}</p>
              <FileFacts value={step.claim.original} label="Claimed original" /><FileFacts value={step.claim.staged} label="Claimed stage" /></>}
            {step.observation && <>
              <p>Effect entered: {String(step.observation.entered)} · Namespace returned: {step.observation.namespaceReturnedSuccess === null ? "not recorded" : String(step.observation.namespaceReturnedSuccess)}<br />
                Callback returned: {String(step.observation.callbackReturnedSuccess)} · Completed: {String(step.observation.completed)} · Duplicate token attempt: {String(step.observation.duplicateTokenAttempt)}</p>
              <p>Target sampled: {String(step.observation.targetSampled)} · Retained sampled: {String(step.observation.retainedSampled)}</p>
              <FileFacts value={step.observation.target} label="Recorded target" /><FileFacts value={step.observation.retained} label="Recorded retained file" />
              {step.observation.openedDirectoryMetadata && <p>Opened directory: device {step.observation.openedDirectoryMetadata.identity.device} · inode {step.observation.openedDirectoryMetadata.identity.inode} · mode {step.observation.openedDirectoryMetadata.mode.toString(8)} · uid {step.observation.openedDirectoryMetadata.uid} · gid {step.observation.openedDirectoryMetadata.gid}. Creation identity is not proven.</p>}
              {step.observation.failure && <p>{step.observation.failure}</p>}
            </>}
          </details>)}
          {cache.steps.nextAfter !== null && <button disabled={blocked} onClick={() => void start(api, cache, "runSteps", cache.steps!.nextAfter!)}>Next recorded steps</button>}
        </>}
      </section>}
      {result?.kind === "runInspect" && <section aria-label="Retained application data">
        <p>{result.inspection.plannedStreamsAuthenticated ? "Complete planned streams were authenticated." : "Complete planned streams were not authenticated."} No owner was restored.</p>
        <ul>{result.inspection.blobs.map((blob, i) => <li key={i}>{blob.status} · {blob.reference.size} bytes · <code>{blob.reference.hash}</code></li>)}</ul>
      </section>}
      {comparison && <section aria-label="Frozen application checkout comparison">
        <p>Read-only comparison completed {time(comparison.completedAtUnixMs)}. Files may have changed since this non-atomic sample.</p>
        <p>{comparison.gitUnchanged ? "Observed Git binding matched the saved preparation." : "Observed Git binding differed from the saved preparation."}</p>
        <ul>{classificationKinds.map(kind => <li key={kind}>{labels[kind]}: {comparison.counts[kind]}</li>)}</ul>
        <p>Matching states do not prove past effects. New files or parents may remain Unknown. This result cannot resume or apply changes.</p>
        <button disabled={busy(cache) || otherReadBusy} onClick={() => loadPage(api, cache)}>Read first comparison paths</button>
        {cache.classification && <>
          {cache.classification.entries.map(entry => <details key={entry.path}><summary>{entry.path} · {labels[entry.kind]}</summary><FileFacts value={entry.target} label="Observed target" /><FileFacts value={entry.retained} label="Observed retained file" /></details>)}
          {cache.classification.nextAfter !== null && <button disabled={busy(cache) || otherReadBusy} onClick={() => loadPage(api, cache, cache.classification!.nextAfter!)}>Next comparison paths</button>}
        </>}
      </section>}
    </article>}
  </section>;
}
