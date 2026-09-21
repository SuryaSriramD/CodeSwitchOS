import { useEffect, useId, useRef, useState } from "react";
import type {
  ApplicationReviewsApi, ApplicationReviewRequest, ApplicationReviewReceipt, IntegrationCandidateReceipt,
  ReviewOperationView, ReviewReadView, ReviewReadRequest, ReviewPage, ReviewClassificationPage,
  ReviewClassificationKind, ReviewHistoryPage, ReviewFileObservation,
  ReviewPageRequest, ReviewClassificationPageRequest, ReviewClassificationSummary,
} from "@codeswitchos/shared";
import {
  newReviewRequest, validateReviewOperation, validateReviewLookup, validateReviewRead,
  validateReviewPage, validateClassificationPage, validateReviewHistory, acceptNewerReceipt,
  sameReview, classificationKinds,
} from "./application-reviews-validation";
import "./IntegrationApplicationReviews.css";
import { ApplicationRunHistory, readApplicationHistory, useApplicationRunBusy } from "./ApplicationRunHistory";

type Api = ApplicationReviewsApi & { transport: "native" | "browser-preview"; };
type Pending = {
  request: ApplicationReviewRequest;
  view: ReviewOperationView | null;
  receipt: ApplicationReviewReceipt | null;
  inFlight: boolean;
  recovering: boolean;
  actionEpoch: number;
  actionAfterRevision: number;
  stopEpoch: number;
  stopping: boolean;
  stopRequested: boolean;
  canRetire: boolean;
  error: string;
};
type Reading = {
  request: ReviewReadRequest;
  receipt: ApplicationReviewReceipt;
  kind: ReviewReadView["kind"];
  manifestDigest?: string;
  view: ReviewReadView | null;
  inFlight: boolean;
  recovering: boolean;
  actionEpoch: number;
  stopEpoch: number;
  originalAwaiting: boolean;
  stopping: boolean;
  stopRequested: boolean;
  absent: boolean;
  page: ReviewPage | null;
  classificationPage: ReviewClassificationPage | null;
  pageAttempt: PageAttempt | null;
  error: string;
};
type PageAttempt = {
  epoch: number;
  originalPending: boolean;
  recovering: boolean;
  previousPath?: string;
} & (
    | { kind: "open"; request: ReviewPageRequest; receipt: ApplicationReviewReceipt; }
    | { kind: "classify"; request: ReviewClassificationPageRequest; summary: ReviewClassificationSummary; }
  );
type Cache = {
  pending: Pending | null;
  read: Reading | null;
  notice: string;
  listeners: Set<() => void>;
};
const caches = new WeakMap<Api, Cache>();
const cacheFor = (api: Api): Cache => {
  let cache = caches.get(api);
  if (!cache) {
    cache = { pending: null, read: null, notice: "", listeners: new Set() };
    caches.set(api, cache);
  }
  return cache;
};
const notify = (cache: Cache) => {
  for (const listener of cache.listeners) listener();
};
const liveRead = (r: Reading | null) => !!r
  && (r.inFlight || r.recovering || r.stopping || r.view?.inFlight || (!r.view && !r.absent));
const livePreparation = (p: Pending | null) => !!p
  && (p.inFlight || p.recovering || p.stopping || p.view?.ownerRetained || (!p.view && !p.canRetire));
const unavailable = "The reply is unavailable or could not be verified. Recover the original request.";
function completionTime(unixMs: number): string {
  const date = new Date(unixMs);
  return Number.isNaN(date.getTime()) ? `at Unix time ${unixMs} ms` : date.toLocaleString();
}
const labels: Record<ReviewClassificationKind, string> = {
  before: "Matches the saved before state",
  staged: "Matching staged bytes observed",
  after: "Matching candidate and retained original observed",
  displaced: "Matching displaced original observed",
  diverged: "Differs from the saved states",
  unknown: "Could not establish a comparison",
};
function operationText(p: Pending): string {
  switch (p.view?.phase) {
    case "preparing": return p.stopRequested ? "Stop requested. Waiting for preparation to end." : "Preparing the review of the original checkout.";
    case "saving": return p.stopRequested ? "Stop requested. Waiting for the original save to end." : "Saving the original review data.";
    case "persistencePending": return "The save reply is uncertain. Recover its receipt or retry the same retained save.";
    case "ready": return "Review data saved. This does not approve or apply changes.";
    case "historyOnly": return "An incomplete saved review was found. Its original preparation cannot be restored.";
    case "stopped": return "Preparation stopped. Recover the original receipt to inspect any saved data.";
    case "failed": return "Preparation ended with an error. Recover the original receipt to inspect any saved data.";
    default: return "Preparation reply is unknown. Recover the original request before starting another.";
  }
}
function readText(r: Reading): string {
  if (r.absent) return "No retained read was found. A fresh read requires an explicit action.";
  switch (r.view?.phase) {
    case "running": return r.stopRequested ? "Stop requested for the original read." : "Reading the selected review.";
    case "complete": return r.kind === "classify" ? "Checkout comparison recorded as a frozen observation." : "Saved review data read.";
    case "stopped": return "The original read stopped.";
    case "failed": return "The original read failed. Saved review history remains available.";
    default: return "Read reply is unknown. Recover its original read status.";
  }
}
function Metadata({ value, label }: { value: ReviewFileObservation | null; label: string; }) {
  return <div>
    <strong>{label}</strong>
    {value ? <p>{value.fingerprint.bytes} bytes · mode {value.mode.toString(8)} · owner {value.uid}:{value.gid}<br />
      Content SHA256 <code>{value.fingerprint.contentHash}</code><br />
      Caller-accessible attributes: {value.callerAccessibleXattrs.count} · {value.callerAccessibleXattrs.valueBytes} value bytes<br />
      Attribute SHA256 <code>{value.callerAccessibleXattrs.sha256}</code></p> : <p>No regular file observation.</p>}
  </div>;
}
function Receipt({ value }: { value: ApplicationReviewReceipt; }) {
  return <div>
    <p>Saved phase: {value.phase}. {value.changeCount !== null && `${value.changeCount} changed paths · ${value.beforeImageBytes} before-image bytes · ${value.beforeXattrBytes} attribute-image bytes.`}</p>
    {value.manifestDigest && <p>Manifest <code>{value.manifestDigest}</code></p>}
    <details><summary>Exact saved review reference</summary><pre>{JSON.stringify(value, null, 2)}</pre></details>
  </div>;
}

/** Native work outlives this component; cached state keeps the original IDs. */
export function IntegrationApplicationReviews({ api, projectId, projectRevision, candidates, creationRetained = false }: {
  api: Api;
  projectId: string | null;
  projectRevision: number;
  candidates: IntegrationCandidateReceipt[];
  creationRetained?: boolean;
}) {
  const cache = cacheFor(api);
  const [, render] = useState(0);
  const heading = useId();
  const [chosen, setChosen] = useState("");
  const [history, setHistory] = useState<ReviewHistoryPage | null>(null);
  const [historyBusy, setHistoryBusy] = useState(false);
  const [historyError, setHistoryError] = useState("");
  const historyEpoch = useRef(0);
  const mounted = useRef(false);
  const refresh = useRef<HTMLButtonElement>(null);
  const selection = useRef<HTMLSelectElement>(null);
  const scope = `${projectId}:${projectRevision}`;
  const latest = useRef({ api, scope });
  latest.current = { api, scope };
  const pending = cache.pending;
  const reading = cache.read;
  const native = api.transport === "native";
  const available = candidates.filter(c => c.record.request.selection.expectedProjectId === projectId);
  const selected = available.find(c => c.record.candidateId === chosen);
  const runReadLive = useApplicationRunBusy(api);
  const readLive = liveRead(reading) || runReadLive;
  const preparationLive = livePreparation(pending);
  const opened = reading?.view?.result?.kind === "open" ? reading.view.result.summary : null;
  const classified = reading?.view?.result?.kind === "classify" ? reading.view.result.summary : null;

  useEffect(() => {
    mounted.current = true;
    const listener = () => render(n => n + 1);
    cache.listeners.add(listener);
    return () => {
      mounted.current = false;
      cache.listeners.delete(listener);
    };
  }, [cache]);
  useEffect(() => {
    historyEpoch.current++;
    setChosen("");
    setHistory(null);
    setHistoryBusy(false);
    setHistoryError("");
  }, [api, scope]);

  const acceptOperation = (p: Pending, raw: unknown) => {
    const next = validateReviewOperation(raw, p.request);
    if (cache.pending !== p) return;
    if (p.view) {
      if (next.revision < p.view.revision) return;
      if ((next.revision === p.view.revision && !sameReview(next, p.view))
        || (p.view.stopRequested && !next.stopRequested) || (!p.view.ownerRetained && next.ownerRetained)) throw new Error(unavailable);
    }
    const before = operationText(p);
    p.receipt = acceptNewerReceipt(p.receipt, next.receipt);
    p.view = next;
    p.stopRequested ||= next.stopRequested;
    p.error = "";
    p.canRetire = !next.ownerRetained && !next.inFlight;
    if (operationText(p) !== before) cache.notice = operationText(p);
    notify(cache);
  };
  const recover = async (p: Pending, poll = false) => {
    if (p.recovering || cache.pending !== p) return;
    p.recovering = true;
    notify(cache);
    try {
      if (poll) {
        const raw = await api.getApplicationReviewStatus(p.request);
        if (raw === null) throw new Error(unavailable);
        acceptOperation(p, raw);
      } else {
        const lookup = validateReviewLookup(await api.getApplicationReviewLookup(p.request), p.request);
        if (cache.pending !== p) return;
        if (lookup.operation) acceptOperation(p, lookup.operation);
        else if (p.view?.ownerRetained) throw new Error(unavailable);
        p.receipt = acceptNewerReceipt(p.receipt, lookup.receipt);
        // An unseen command does not settle an IPC that may still be queued.
        p.canRetire = p.view ? !p.view.ownerRetained && !p.view.inFlight
          : lookup.attempt === "unseen" && !p.inFlight && !p.stopping;
        p.error = "";
        cache.notice = p.receipt ? `Original review receipt recovered: ${p.receipt.phase}.`
          : p.canRetire ? "No saved receipt was found for the completed original request."
            : "No saved receipt was observed. The original attempt still needs reconciliation.";
      }
      if (p.inFlight && p.view && !p.view.inFlight && p.view.revision > p.actionAfterRevision) {
        // Native idle/terminal evidence settles the transport wait, not a new
        // operation. Late Promise handlers cannot clear a later action.
        p.actionEpoch++;
        p.inFlight = false;
      }
      if (p.view && (p.view.stopRequested || !p.view.ownerRetained)) {
        p.stopEpoch++;
        p.stopping = false;
      }
    } catch {
      p.error = unavailable;
    } finally {
      p.recovering = false;
      notify(cache);
    }
  };
  const prepare = async () => {
    if (!native || !selected || selected.record.outcome !== "clean" || cache.pending || liveRead(cache.read) || creationRetained) return;
    const p: Pending = {
      request: newReviewRequest(selected, crypto.randomUUID()), view: null, receipt: null,
      inFlight: true, recovering: false, actionEpoch: 1, actionAfterRevision: 0, stopEpoch: 0,
      stopping: false, stopRequested: false, canRetire: false, error: "",
    };
    cache.pending = p;
    cache.notice = "Review preparation requested for the selected saved candidate.";
    notify(cache);
    try {
      acceptOperation(p, await api.prepareApplicationReview(p.request));
    } catch {
      if (p.actionEpoch === 1) p.error = unavailable;
    } finally {
      if (p.actionEpoch === 1) p.inFlight = false;
      notify(cache);
    }
  };
  const control = async (p: Pending, stop: boolean) => {
    if (cache.pending !== p || p.stopping || (stop && (p.view?.stopRequested || (p.view && !p.view.ownerRetained)))
      || (!stop && (p.inFlight || p.recovering || !p.view?.retryAvailable || p.stopRequested))) return;
    const epoch = stop ? ++p.stopEpoch : ++p.actionEpoch;
    if (stop) {
      p.stopRequested = true;
      p.stopping = true;
    } else {
      p.actionAfterRevision = p.view!.revision;
      p.inFlight = true;
    }
    notify(cache);
    try {
      acceptOperation(p, await (stop ? api.stopApplicationReview(p.request) : api.retryApplicationReview(p.request)));
    } catch {
      if ((stop ? p.stopEpoch : p.actionEpoch) === epoch) p.error = unavailable;
    } finally {
      if (stop && p.stopEpoch === epoch) p.stopping = false;
      if (!stop && p.actionEpoch === epoch) p.inFlight = false;
      notify(cache);
    }
  };
  const finishPending = (p: Pending, trigger: HTMLButtonElement) => {
    if (cache.pending !== p || livePreparation(p) || !p.canRetire) return;
    if (document.activeElement === trigger) refresh.current?.focus();
    cache.pending = null;
    cache.notice = "The original request card was closed. Saved review history remains available.";
    notify(cache);
  };
  const acceptRead = (r: Reading, raw: unknown) => {
    const next = validateReviewRead(raw, r.request, r.kind, r.manifestDigest);
    if (cache.read !== r) return;
    if (r.view) {
      if (next.revision < r.view.revision) return;
      if ((next.revision === r.view.revision && !sameReview(next, r.view)) || (r.view.stopRequested && !next.stopRequested)
        || (r.view.result && !sameReview(r.view.result, next.result))
        || (!r.view.inFlight && next.inFlight)) throw new Error(unavailable);
    }
    const receipt = next.result?.kind === "inspect" ? next.result.inspection.receipt
      : next.result?.kind === "open" ? next.result.summary.receipt : null;
    if (receipt) {
      if (receipt.revision < r.receipt.revision) throw new Error(unavailable);
      acceptNewerReceipt(r.receipt, receipt);
    }
    if (next.result?.kind === "classify" && next.result.summary.totalEntries !== r.receipt.changeCount) throw new Error(unavailable);
    const before = readText(r);
    r.view = next;
    r.stopRequested ||= next.stopRequested;
    r.error = "";
    if (readText(r) !== before) cache.notice = readText(r);
    notify(cache);
  };
  const recoverRead = async (r: Reading) => {
    if (r.recovering || cache.read !== r) return;
    r.recovering = true;
    notify(cache);
    try {
      const raw = await api.getApplicationReviewReadStatus(r.request);
      if (cache.read !== r) return;
      if (raw === null) {
        if (r.originalAwaiting || r.view?.inFlight) throw new Error(unavailable);
        r.absent = true;
        r.error = "";
        cache.notice = readText(r);
      } else {
        acceptRead(r, raw);
        if (r.view && !r.view.inFlight && r.originalAwaiting) {
          r.actionEpoch++;
          r.originalAwaiting = false;
          r.inFlight = false;
        }
        if (r.view && (r.view.stopRequested || !r.view.inFlight)) {
          r.stopEpoch++;
          r.stopping = false;
        }
      }
    } catch {
      r.error = unavailable;
    } finally {
      r.recovering = false;
      notify(cache);
    }
  };
  const startRead = async (receipt: ApplicationReviewReceipt, kind: Reading["kind"]) => {
    if (!native || liveRead(cache.read) || creationRetained || livePreparation(cache.pending)) return;
    if (kind !== "inspect" && receipt.phase !== "ready") return;
    const r: Reading = {
      request: { request: receipt.request, readId: crypto.randomUUID() }, receipt, kind,
      manifestDigest: receipt.manifestDigest ?? undefined, view: null, inFlight: true, stopping: false,
      recovering: false, actionEpoch: 1, stopEpoch: 0, originalAwaiting: true,
      stopRequested: false, absent: false, page: null, classificationPage: null, pageAttempt: null, error: "",
    };
    cache.read = r;
    cache.notice = kind === "classify"
      ? "A fresh read-only checkout comparison was requested." : "Reading the selected saved review.";
    notify(cache);
    try {
      const raw = kind === "inspect" ? await api.inspectApplicationReview(r.request)
        : kind === "open" ? await api.openApplicationReview(r.request)
          : await api.classifyApplicationReview({ ...r.request, manifestDigest: receipt.manifestDigest! });
      acceptRead(r, raw);
    } catch {
      if (r.actionEpoch === 1) r.error = unavailable;
    } finally {
      if (r.actionEpoch === 1) {
        r.inFlight = false;
        r.originalAwaiting = false;
      }
      notify(cache);
    }
  };
  const stopRead = async (r: Reading) => {
    if (r.stopping || r.view?.stopRequested || (r.view && !r.view.inFlight) || cache.read !== r) return;
    r.stopping = true;
    r.stopRequested = true;
    const epoch = ++r.stopEpoch;
    notify(cache);
    try {
      acceptRead(r, await api.stopApplicationReviewRead(r.request));
    } catch {
      if (r.stopEpoch === epoch) r.error = unavailable;
    } finally {
      if (r.stopEpoch === epoch) r.stopping = false;
      notify(cache);
    }
  };
  useEffect(() => {
    const timer = window.setInterval(() => {
      const p = cache.pending, r = cache.read;
      if (p?.view?.inFlight && !p.recovering) void recover(p, true);
      if (r?.view?.inFlight && !r.recovering) void recoverRead(r);
    }, 1000);
    return () => window.clearInterval(timer);
  }, [api, cache]);

  const loadHistory = async (more: boolean) => {
    if (!native || !projectId || historyBusy || runReadLive) return;
    const epoch = ++historyEpoch.current;
    const origin = scope;
    const request = { projectId, cursorToken: more ? history?.nextCursorToken ?? null : null, limit: 16 };
    setHistoryBusy(true);
    setHistoryError("");
    const current = () => mounted.current && epoch === historyEpoch.current && latest.current.api === api && latest.current.scope === origin;
    try {
      const result = validateReviewHistory(await api.listApplicationReviews(request), request);
      if (current()) setHistory(result);
    } catch {
      if (current()) setHistoryError("Saved review history could not be read. Refresh to begin a new scan.");
    } finally {
      if (current()) setHistoryBusy(false);
    }
  };
  const requestPage = async (r: Reading, attempt: PageAttempt, recovery: boolean) => {
    const current = () => cache.read === r && r.pageAttempt === attempt && r.actionEpoch === attempt.epoch;
    if (!current() || (recovery && attempt.recovering)) return;
    if (recovery) attempt.recovering = true;
    r.error = "";
    notify(cache);
    try {
      if (attempt.kind === "open") {
        const raw = await api.getApplicationReviewPage(attempt.request);
        if (!current()) return;
        r.page = validateReviewPage(raw, attempt.request, attempt.receipt, attempt.previousPath);
      } else {
        const raw = await api.getApplicationReviewClassificationPage(attempt.request);
        if (!current()) return;
        r.classificationPage = validateClassificationPage(raw, attempt.request, attempt.summary, attempt.previousPath);
      }
      // Only an authenticated response for this exact cached page settles it.
      // Retiring the token also makes any late original transport inert.
      r.pageAttempt = null;
      r.inFlight = false;
      r.error = "";
    } catch {
      if (current()) r.error = "The saved page reply is unavailable or could not be verified. Retry the same saved page.";
    } finally {
      if (recovery) attempt.recovering = false;
      else attempt.originalPending = false;
      if (current() && !attempt.originalPending && !attempt.recovering) {
        r.inFlight = false;
        r.pageAttempt = null;
      }
      notify(cache);
    }
  };
  const loadPage = async (r: Reading, first: boolean) => {
    if (r.inFlight || r.recovering || r.stopping || cache.read !== r || r.view?.phase !== "complete") return;
    const result = r.view.result;
    if (!result || result.kind === "inspect") return;
    const after = first ? 0 : result.kind === "open" ? r.page?.nextAfter : r.classificationPage?.nextAfter;
    if (after === null || after === undefined) return;
    const state = { epoch: ++r.actionEpoch, originalPending: true, recovering: false };
    const attempt: PageAttempt = result.kind === "open" ? {
      ...state, kind: "open", receipt: result.summary.receipt,
      request: { request: r.request.request, manifestDigest: result.summary.receipt.manifestDigest!, after },
      previousPath: first ? undefined : r.page?.changes.at(-1)?.path,
    } : {
      ...state, kind: "classify", summary: result.summary,
      request: { ...r.request, manifestDigest: result.summary.manifestDigest, after },
      previousPath: first ? undefined : r.classificationPage?.entries.at(-1)?.path,
    };
    r.inFlight = true;
    r.pageAttempt = attempt;
    await requestPage(r, attempt, false);
  };
  const actions = (receipt: ApplicationReviewReceipt) => <div className="candidate-actions">
    <button disabled={!native || readLive || historyBusy || creationRetained || preparationLive || receipt.request.projectId !== projectId}
      onClick={() => readApplicationHistory(api, receipt)}>Read application history for review {receipt.request.commandId}</button>
    <button disabled={!native || readLive || creationRetained || preparationLive} onClick={() => void startRead(receipt, "inspect")}>Inspect saved data for review {receipt.request.commandId}</button>
    {receipt.phase === "ready" && <button disabled={!native || readLive || creationRetained || preparationLive} onClick={() => void startRead(receipt, "open")}>Open review {receipt.request.commandId}</button>}
  </div>;

  return <section className="application-reviews" aria-labelledby={heading}>
    <h3 id={heading}>Saved application reviews</h3>
    <p>Prepare and save a review of the original checkout for one exact clean candidate. Saved review data does not approve or apply changes.</p>
    {!native && <p>Preparing and reading saved reviews requires the native desktop app.</p>}
    <label>Saved candidate for application review
      <select ref={selection} value={chosen} disabled={!native || !!pending || readLive || creationRetained} onChange={e => setChosen(e.target.value)}>
        <option value="">Choose a saved candidate</option>
        {available.map(c => <option key={c.record.candidateId} value={c.record.candidateId} disabled={c.record.outcome !== "clean"}>
          {c.record.candidateId} · {c.record.outcome === "clean" ? "clean candidate" : "resolve merge conflicts first"}
        </option>)}
      </select>
    </label>
    <div className="candidate-actions">
      <button disabled={!native || !selected || selected.record.outcome !== "clean" || !!pending || readLive || creationRetained} onClick={() => void prepare()}>Prepare review</button>
      <button ref={refresh} disabled={!native || !projectId || historyBusy || runReadLive} onClick={() => void loadHistory(false)}>Refresh saved reviews</button>
    </div>
    <p role="status" aria-live="polite" aria-atomic="true">{cache.notice}</p>
    {pending && <article aria-label="Original application review request">
      <h4>Original review request</h4>
      <p>Project {pending.request.projectId}{pending.request.projectId !== projectId ? " — another project" : ""}<br />Candidate {pending.request.candidateId}</p>
      <p>{operationText(pending)}</p>
      {pending.error && <p role="alert">{pending.error}</p>}
      <details><summary>Original request identity</summary><pre>{JSON.stringify(pending.request, null, 2)}</pre></details>
      {pending.receipt && <Receipt value={pending.receipt} />}
      <div className="candidate-actions">
        <button disabled={pending.recovering} onClick={() => void recover(pending)}>Recover original review receipt</button>
        <button disabled={pending.stopping || !!pending.view?.stopRequested || (!!pending.view && !pending.view.ownerRetained)} onClick={() => void control(pending, true)}>Stop review preparation</button>
        {pending.view?.retryAvailable && <button disabled={pending.inFlight || pending.recovering || pending.stopping || pending.stopRequested} onClick={() => void control(pending, false)}>Retry same review save</button>}
        {pending.canRetire && <button disabled={preparationLive} onClick={e => finishPending(pending, e.currentTarget)}>Close original request card</button>}
      </div>
      {pending.receipt && actions(pending.receipt)}
    </article>}
    {historyError && <p role="alert">{historyError}</p>}
    {history && <section aria-label="Saved review history">
      <h4>Saved review history</h4>
      <p>This page is a non-atomic history scan. Refresh to discover records created before its cursor.</p>
      {history.entries.length === 0 && <p>No review records in this page.</p>}
      {history.entries.map((entry, index) => <article key={`${entry.commandId}:${index}`} aria-label={`Saved review ${entry.commandId ?? index + 1}`}>
        {entry.receipt ? <><p>Review {entry.commandId} · Candidate {entry.receipt.request.candidateId}</p><Receipt value={entry.receipt} />{actions(entry.receipt)}</>
          : <p role="alert">A saved review record could not be authenticated ({entry.issue === "malformedKey" ? "invalid history key" : "unverifiable record"}). {entry.commandId && <code>{entry.commandId}</code>}</p>}
      </article>)}
      {history.nextCursorToken && <button disabled={historyBusy || runReadLive} onClick={() => void loadHistory(true)}>Next saved reviews</button>}
    </section>}
    {reading && <article aria-label="Original saved review read">
      <h4>Selected review read</h4>
      <p>Review {reading.request.request.commandId} · Project {reading.request.request.projectId}{reading.request.request.projectId !== projectId ? " — another project" : ""}</p>
      <p>{readText(reading)}</p>
      {reading.error && <p role="alert">{reading.error}</p>}
      <div className="candidate-actions">
        <button disabled={reading.recovering} onClick={() => void recoverRead(reading)}>Recover original read status</button>
        <button disabled={reading.stopping || !!reading.view?.stopRequested || (!!reading.view && !reading.view.inFlight)} onClick={() => void stopRead(reading)}>Stop original review read</button>
        {reading.pageAttempt && <button disabled={reading.pageAttempt.recovering}
          onClick={() => { if (reading.pageAttempt) void requestPage(reading, reading.pageAttempt, true); }}>Retry same saved page</button>}
      </div>
      {reading.view?.result?.kind === "inspect" && <section aria-label="Saved review data inspection">
        <Receipt value={reading.view.result.inspection.receipt} />
        <p>{reading.view.result.inspection.plannedStreamsAuthenticated ? "The complete planned streams were authenticated in this read." : "Complete planned streams were not authenticated in this read."} This inspection cannot restore a preparation.</p>
        <ul>{reading.view.result.inspection.blobs.map((b, index) => <li key={index}>{b.status === "verified" ? "Verified" : "Missing"} · {b.reference.size} bytes · <code>{b.reference.hash}</code></li>)}</ul>
      </section>}
      {opened && <section aria-label="Ready review metadata">
        <Receipt value={opened.receipt} />
        <p>{opened.currentInputsAvailable ? "The original inputs were eligible when this review was opened." : "The original inputs were not eligible when this review was opened. Historical review data remains readable."}</p>
        <p>Metadata describes the saved preparation. It is not a current checkout observation.</p>
        <div className="candidate-actions">
          <button disabled={reading.inFlight || reading.stopping || runReadLive} onClick={() => void loadPage(reading, true)}>Read first review paths</button>
          <button disabled={readLive || creationRetained || preparationLive} onClick={() => void startRead(opened.receipt, "classify")}>Classify current checkout</button>
        </div>
        {reading.page && <>
          <p>Paths {reading.page.changes.length ? reading.page.after + 1 : 0}–{reading.page.after + reading.page.changes.length} of {reading.page.totalChanges}</p>
          {reading.page.changes.map(c => <details key={c.path}><summary>{c.path} · {!c.before ? "added" : !c.after ? "deleted" : "changed"}</summary>
            <Metadata value={c.before} label="Saved before state" />
            {c.after ? <p>Candidate: {c.after.bytes} bytes · mode {c.installedMode?.toString(8)}<br /><code>{c.after.contentHash}</code></p> : <p>Candidate removes this file.</p>}
          </details>)}
          {reading.page.nextAfter !== null && <button disabled={reading.inFlight || reading.stopping || runReadLive} onClick={() => void loadPage(reading, false)}>Next review paths</button>}
        </>}
      </section>}
      {classified && <section aria-label="Frozen checkout classification">
        <p>Frozen read-only comparison completed {completionTime(classified.completedAtUnixMs)}. Files may have changed since they were sampled; this was not an atomic checkout snapshot.</p>
        <p>{classified.gitUnchanged ? "The observed Git binding matched the saved preparation." : "The observed Git binding differed from the saved preparation."}</p>
        <ul>{classificationKinds.map(kind => <li key={kind}>{labels[kind]}: {classified.counts[kind]}</li>)}</ul>
        <p>Matching states do not prove that application effects occurred. Unknown may include new files or parents without authenticated creation evidence. This result cannot resume or apply changes.</p>
        <button disabled={reading.inFlight || reading.stopping || runReadLive} onClick={() => void loadPage(reading, true)}>Read first comparison paths</button>
        {reading.classificationPage && <>
          <p>Paths {reading.classificationPage.entries.length ? reading.classificationPage.after + 1 : 0}–{reading.classificationPage.after + reading.classificationPage.entries.length} of {reading.classificationPage.totalEntries}</p>
          {reading.classificationPage.entries.map(e => <details key={e.path}><summary>{e.path} · {labels[e.kind]}</summary><Metadata value={e.target} label="Observed target" /><Metadata value={e.retained} label="Observed retained file" /></details>)}
          {reading.classificationPage.nextAfter !== null && <button disabled={reading.inFlight || reading.stopping || runReadLive} onClick={() => void loadPage(reading, false)}>Next comparison paths</button>}
        </>}
      </section>}
    </article>}
    <ApplicationRunHistory api={api} projectId={projectId} otherReadBusy={liveRead(reading) || creationRetained || preparationLive || historyBusy} />
  </section>;
}
