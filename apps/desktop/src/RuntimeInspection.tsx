import { useEffect, useState, useSyncExternalStore } from "react";
import type {
  CodexRuntimeInspection, ContinuityIsolationObservation, CoordinatorApi, InspectCodexRuntimeRequest,
  RuntimeInspectionHistoryPage, RuntimeInspectionRecord,
} from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "inspectCodexRuntime" | "getRuntimeInspection" | "getRuntimeInspectionHistory">;
type Attempt = {
  request: InspectCodexRuntimeRequest;
  inFlight: boolean;
  resolving: boolean;
  uncertain: boolean;
  notFound: boolean;
  record: RuntimeInspectionRecord | null;
  source: "explicit" | "recovered";
  error: "inspect" | "lookup" | null;
};
type Cache = { id: number; version: number; historyEpoch: number; attempts: Attempt[]; listeners: Set<() => void> };
const caches = new WeakMap<Api, Cache>();
let nextCacheId = 0;
const LIMIT = 16;
function retained(api: Api) {
  let cache = caches.get(api);
  if (!cache) {
    cache = { id: ++nextCacheId, version: 0, historyEpoch: 0, attempts: [], listeners: new Set() };
    caches.set(api, cache);
  }
  return cache;
}
function notify(cache: Cache) { cache.version += 1; cache.listeners.forEach(listener => listener()); }
function unresolved(attempt: Attempt) { return attempt.uncertain || !attempt.record || attempt.record.state === "pending"; }
function validIsolation(value: unknown): value is ContinuityIsolationObservation {
  if (!value || typeof value !== "object" || Array.isArray(value)) return false;
  const fields = value as Record<string, unknown>;
  return Object.keys(fields).length === 6
    && fields.scope === "currentProcess"
    && ["macos", "unsupported"].includes(fields.platform as string)
    && ["supported", "unsupported", "apiUnavailable", "unknown"].includes(fields.virtualization as string)
    && ["present", "absent", "disabled", "invalidType", "unknown"].includes(fields.entitlement as string)
    && fields.provisioning === "nativeGuestOwnerUnavailable" && fields.execution === "unavailable"
    && (fields.platform === "macos" || (fields.virtualization === "apiUnavailable" && fields.entitlement === "unknown"));
}
function validate(record: RuntimeInspectionRecord) {
  const report = record.report;
  if (record.executionEligible !== false || !Number.isSafeInteger(record.sequence) || record.sequence < 1
    || !Number.isSafeInteger(record.revision) || record.revision < 1
    || !["pending", "completed", "failed", "interrupted"].includes(record.state)
    || (record.state === "completed") !== (report !== null)
    || (report && (report.provider !== "codex" || report.inspectionCwd !== "/" || report.executionEligible
      || (report.continuityIsolation !== undefined && !validIsolation(report.continuityIsolation))
      || report.credentialPrecedenceVerified || report.connection.executionEligible || report.connection.credentialPrecedenceVerified))) {
    throw new Error("Incompatible inspection record");
  }
}
function remember(attempt: Attempt, record: RuntimeInspectionRecord, source: Attempt["source"]) {
  validate(record);
  if (record.commandId !== attempt.request.commandId) throw new Error("Different inspection request");
  const prior = attempt.record;
  if (prior && (record.sequence !== prior.sequence || record.revision < prior.revision
    || (prior.state !== "pending" && record.state !== prior.state))) throw new Error("Stale inspection result");
  attempt.record = record; attempt.source = source; attempt.uncertain = false; attempt.notFound = false; attempt.error = null;
}

const sandboxNames = { readOnly: "Read only (reported)", workspaceWrite: "Workspace write (reported)", fullAccess: "Full access (reported)", unknown: "Unknown" };
const approvalNames = { onRequest: "On request", onFailure: "On failure", untrusted: "Untrusted commands", never: "Never", granular: "Granular configuration", unknown: "Unknown" };
const presence = (value: boolean | null) => value === null ? "Unknown" : value ? "Present" : "Empty in reported configuration";
const stateText: Record<RuntimeInspectionRecord["state"], string> = {
  pending: "Completion is not recorded. This does not establish that an inspection is still running.",
  completed: "Inspection report recorded. Execution remains unavailable.",
  failed: "The inspection failed. No successful report was recorded for this request.",
  interrupted: "The inspection was interrupted in an earlier core. It will not restart automatically.",
};

const supportNames = { supported: "Supported (observed)", unsupported: "Unsupported (observed)", apiUnavailable: "Unavailable on this platform", unknown: "Unknown" };
const entitlementNames = { present: "Present for this app process (observed)", absent: "Absent", disabled: "Disabled", invalidType: "Unrecognized entitlement value", unknown: "Could not be verified" };
function ContinuityHost({ observation }: { observation: ContinuityIsolationObservation | undefined }) {
  if (!observation) return <p className="fine-print">Continuity isolation was not observed in this saved report.</p>;
  return <section aria-label="Continuity isolation prerequisites">
    <p><strong>Continuity sending remains unavailable</strong></p>
    <dl className="account-facts">
      <div><dt>Host virtualization</dt><dd>{supportNames[observation.virtualization]}</dd></div>
      <div><dt>App virtualization permission</dt><dd>{entitlementNames[observation.entitlement]}</dd></div>
      <div><dt>Isolated runtime</dt><dd>An isolated runtime is not available.</dd></div>
    </dl>
    <p className="fine-print">Host support and app permissions do not qualify a provider, account or isolated connection. Native tool chat has separate limits; this observation does not change them.</p>
  </section>;
}

function Report({ report }: { report: CodexRuntimeInspection }) {
  return <>
    <p><strong>Observed configuration · execution remains unavailable</strong></p>
    <dl className="account-facts">
      <div><dt>Runtime</dt><dd>{report.runtimeVersion}</dd></div>
      <div><dt>Observed</dt><dd><time dateTime={report.observedAt}>{report.observedAt}</time></dd></div>
      <div><dt>Inspection scope</dt><dd>Installation settings at <code>{report.inspectionCwd}</code>; project settings may differ.</dd></div>
      <div><dt>Authentication</dt><dd>{report.connection.authentication}</dd></div>
      <div><dt>Sandbox</dt><dd>{sandboxNames[report.configuration.sandbox]}</dd></div>
      <div><dt>Approval setting</dt><dd>{approvalNames[report.configuration.approval]}</dd></div>
      <div><dt>Workspace network setting</dt><dd>{report.configuration.workspaceNetworkAccess === null ? "Unknown" : report.configuration.workspaceNetworkAccess ? "Enabled (reported)" : "Disabled (reported)"}</dd></div>
      <div><dt>Custom model providers</dt><dd>{presence(report.configuration.customProvidersPresent)}</dd></div>
      <div><dt>MCP configuration</dt><dd>{presence(report.configuration.mcpConfigurationPresent)}</dd></div>
      <div><dt>Hook configuration</dt><dd>{presence(report.configuration.hooksConfigurationPresent)}</dd></div>
      <div><dt>Credential environment overrides</dt><dd>{report.environment.credentialOverridesPresent ? "Present; values are not shown" : "None in the inspected environment"}</dd></div>
    </dl>
    <ContinuityHost observation={report.continuityIsolation} />
    <details><summary>Measured executable and observation identity</summary>
      <p><code>{report.executable.path}</code></p>
      <p>Executable SHA-256: <code>{report.executable.sha256}</code></p>
      <p>Inspection digest: <code>{report.inspectionDigest}</code></p>
    </details>
    <p className="fine-print">This is a partial settings summary and measurement of one executable file. Account identity, effective credentials, charge exposure, containment and lifecycle still require qualification. No model turn, login, token refresh or execution enrollment was requested.</p>
  </>;
}
function Record({ record }: { record: RuntimeInspectionRecord }) {
  return <>
    <p>{stateText[record.state]}</p>
    <p>Started <time dateTime={record.startedAt}>{record.startedAt}</time>{record.completedAt && <> · Recorded <time dateTime={record.completedAt}>{record.completedAt}</time></>}</p>
    {record.report && <Report report={record.report} />}
    <details><summary>Saved inspection identity and provenance</summary>
      <p>Request <code>{record.commandId}</code> · sequence {record.sequence} · revision {record.revision}</p>
      <p>Original core <code>{record.coreInstance}</code> · generation {record.coreGeneration}</p>
      <ul>{record.sources.slice(0, LIMIT).map((source, index) => <li key={`${source.eventId}:${index}`}>
        Event <code>{source.eventId}</code>, sequence {source.eventSequence}, revision {source.revision}; command <code>{source.commandId}</code>.
      </li>)}</ul>
      {record.sources.length > LIMIT && <p>Additional source references are omitted from this bounded view.</p>}
    </details>
  </>;
}

/** API-scoped requests survive navigation; neither mount nor history starts a probe. */
export function RuntimeInspection({ api, browser }: { api: Api; browser: boolean }) {
  const cache = retained(api);
  return <InspectionView key={`${cache.id}:${browser}`} api={api} cache={cache} browser={browser} />;
}
function InspectionView({ api, cache, browser }: { api: Api; cache: Cache; browser: boolean }) {
  useSyncExternalStore(listener => { cache.listeners.add(listener); return () => { cache.listeners.delete(listener); }; }, () => cache.version);
  const attempts = cache.attempts;
  const current = attempts.at(-1);
  const busy = attempts.some(attempt => attempt.inFlight || attempt.resolving);
  const pending = attempts.filter(unresolved);
  const full = pending.length >= LIMIT;

  const inspect = async (existing?: Attempt) => {
    if (browser || cache.attempts.some(attempt => attempt.inFlight || attempt.resolving) || (!existing && full)) return;
    const attempt = existing ?? {
      request: { commandId: crypto.randomUUID() }, inFlight: false, resolving: false, uncertain: false,
      notFound: false, record: null, source: "explicit" as const, error: null,
    };
    if (!existing) cache.attempts = [...cache.attempts.filter(unresolved), attempt];
    attempt.inFlight = true; attempt.error = null; notify(cache);
    try {
      const record = await api.inspectCodexRuntime(attempt.request);
      remember(attempt, record, "explicit"); cache.historyEpoch += 1;
    } catch { attempt.uncertain = true; attempt.error = "inspect"; }
    finally { attempt.inFlight = false; notify(cache); }
  };
  const check = async (attempt: Attempt) => {
    if (browser || attempt.inFlight || attempt.resolving) return;
    attempt.resolving = true; attempt.error = null; notify(cache);
    try {
      const record = await api.getRuntimeInspection(attempt.request);
      if (record) { remember(attempt, record, "recovered"); cache.historyEpoch += 1; }
      else { attempt.notFound = true; attempt.uncertain = true; }
    } catch { attempt.error = "lookup"; }
    finally { attempt.resolving = false; notify(cache); }
  };

  return <section className="saved-binding" aria-label="Codex runtime inspection">
    <h3>Runtime configuration</h3>
    <p className="fine-print">Inspect the installed Codex runtime and its reported account and settings. This checks configuration from the filesystem root; a worker’s project settings may differ.</p>
    <button className="button secondary" disabled={browser || busy || full} onClick={() => void inspect()}>
      {current?.inFlight ? "Inspecting runtime…" : pending.length ? "Start a separate inspection" : "Inspect Codex runtime"}
    </button>
    {browser ? <p className="fine-print">Runtime inspection is available in the desktop app.</p> : <>
      {pending.length > 0 && <p>A separate inspection uses a new request. It does not replay or resolve an earlier unknown outcome.</p>}
      {full && <p>Resolve retained requests before starting another inspection. At most 16 unresolved requests are retained in this view.</p>}
      {attempts.filter(attempt => attempt === current || unresolved(attempt)).map(attempt => <article key={attempt.request.commandId} aria-label="Inspection request">
        <h4>{attempt.source === "recovered" ? "Recovered saved result"
          : attempt.record?.state === "completed" ? "Observation returned in this session" : "Inspection requested in this session"}</h4>
        {attempt.source === "explicit" && attempt.record?.state === "completed" && <p>This response may be an existing saved result. Its original observation time is shown below.</p>}
        <p>Request <code>{attempt.request.commandId}</code></p>
        {attempt.error === "inspect" && <p role="alert">The inspection reply is uncertain. Check the saved result or retry this exact request; neither action creates a replacement request.</p>}
        {attempt.error === "lookup" && <p role="alert">The saved result could not be read. The original request is retained.</p>}
        {attempt.notFound && <p>No saved outcome was found. Retry the exact request to resolve it; a probe will not restart automatically.</p>}
        {attempt.record && <Record record={attempt.record} />}
        {unresolved(attempt) && <div className="connection-actions">
          <button className="button secondary" disabled={attempt.inFlight || attempt.resolving} onClick={() => void check(attempt)}>{attempt.resolving ? "Checking saved result…" : "Check saved result"}</button>
          <button className="button secondary" disabled={busy} onClick={() => void inspect(attempt)}>Retry exact inspection</button>
        </div>}
      </article>)}
      <InspectionHistory api={api} refreshEpoch={cache.historyEpoch} />
    </>}
  </section>;
}

function InspectionHistory({ api, refreshEpoch }: { api: Api; refreshEpoch: number }) {
  const [page, setPage] = useState<RuntimeInspectionHistoryPage | null>(null);
  const [pageBefore, setPageBefore] = useState<number | null>(null);
  const [query, setQuery] = useState<{ before: number | null; epoch: number; refresh: number }>({ before: null, epoch: refreshEpoch, refresh: 0 });
  const before = query.epoch === refreshEpoch ? query.before : null;
  const [busy, setBusy] = useState(true);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    let active = true;
    setBusy(true); setFailed(false);
    void api.getRuntimeInspectionHistory({ beforeSequence: before, limit: LIMIT }).then(next => {
      if (!active) return;
      if (next.items.length > LIMIT) throw new Error("Oversized history");
      let previous = before ?? Infinity;
      const ids = new Set<string>();
      for (const record of next.items) {
        validate(record);
        if (record.sequence >= previous || ids.has(record.commandId)) throw new Error("Unordered history");
        previous = record.sequence; ids.add(record.commandId);
      }
      if (next.nextBeforeSequence !== null && (!Number.isSafeInteger(next.nextBeforeSequence)
        || next.nextBeforeSequence < 1 || next.nextBeforeSequence >= (before ?? Infinity)
        || next.nextBeforeSequence > previous)) throw new Error("Nonadvancing history");
      setPage(next); setPageBefore(before);
    }).catch(() => { if (active) setFailed(true); })
      .finally(() => { if (active) setBusy(false); });
    return () => { active = false; };
  }, [api, before, query.refresh, refreshEpoch]);
  return <section aria-label="Saved runtime inspection history">
    <h4>Saved inspection history</h4>
    <p>Historical observations do not establish current settings or authorize execution. The newest entry is the most recently started inspection; a later failure does not replace an earlier successful report.</p>
    <button className="button secondary" disabled={busy} onClick={() => setQuery(previous => ({ before: null, epoch: refreshEpoch, refresh: previous.refresh + 1 }))}>Refresh saved inspections</button>
    {busy && <p>Loading saved inspections…</p>}
    {page && (busy || failed) && <p>Showing the last loaded page; newer saved records may exist.</p>}
    {failed && <div role="alert"><p>Saved inspection history could not be verified. Native inspection remains a separate explicit action.</p>
      <button className="button secondary" disabled={busy} onClick={() => setQuery(previous => ({ before, epoch: refreshEpoch, refresh: previous.refresh + 1 }))}>Retry history page</button></div>}
    {page && <>
      {!page.items.length && <p>No saved inspections on this page.</p>}
      {page.items.map((record, index) => <article key={record.commandId} aria-label="Saved inspection">
        <h5>{pageBefore === null && index === 0 ? "Latest saved inspection" : "Earlier saved inspection"}</h5>
        <Record record={record} />
      </article>)}
      {page.nextBeforeSequence !== null && <button className="button secondary" disabled={busy || failed}
        onClick={() => setQuery(previous => ({ before: page.nextBeforeSequence, epoch: refreshEpoch, refresh: previous.refresh }))}>Older inspections</button>}
    </>}
  </section>;
}
