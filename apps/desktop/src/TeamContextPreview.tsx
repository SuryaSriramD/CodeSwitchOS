import { useEffect, useRef, useState } from "react";
import type {
  CoordinatorApi, InboxRecipient, RecipientInboxEntry, TeamContextPreview as Preview,
  TeamContextPreviewRequest, TeamEvidenceRead,
} from "@codeswitchos/shared";

const PAGE_SIZE = 16;
const NORMALIZED_DETAIL = "Peer transcript omitted; this is a core-normalized activity observation. Scoped retrieval through the owning parent is required for source details.";
const recipientFields: (keyof InboxRecipient)[] = ["projectId", "conversationId", "teamId", "approvedPlanRevision", "approvedPlanHash", "role", "agentId", "generation", "assignmentId", "parentAgentId", "parentGeneration"];
const sameRecipient = (a: InboxRecipient, b: InboxRecipient) => recipientFields.every(key => a[key] === b[key]);
const count = (value: number) => Number.isSafeInteger(value) && value >= 0;
const positive = (value: number) => count(value) && value > 0;
const timestamp = (value: string) => typeof value === "string" && Number.isFinite(Date.parse(value));
const sameObject = (left: object, right: object) => {
  const a = Object.entries(left).sort(([a], [b]) => a.localeCompare(b));
  const b = Object.entries(right).sort(([a], [b]) => a.localeCompare(b));
  return JSON.stringify(a) === JSON.stringify(b);
};
const sibling = (entry: RecipientInboxEntry) => entry.update.author.type === "worker"
  && entry.recipient.role === "worker" && entry.recipient.agentId !== entry.update.author.agentId;
class PreviewMismatch extends Error {}
const requireMatch = (condition: boolean) => { if (!condition) throw new PreviewMismatch(); };

/** Checks the bounded display contract only. Authentication remains in Rust. */
export function checkObservationSummary(entry: RecipientInboxEntry): { syntheticRuntime: boolean; outcome: "exitZero" | "exitNonzero" | "interrupted" | "unknown"; requiredCheckCount: number } | null {
  try {
    const u = entry.update;
    if (u.sourceDetailScope !== "integrationCheck" || u.author.type !== "core" || entry.recipient.role !== "supervisor"
      || u.evidenceKind !== "observed" || u.instruction !== false || u.simulation !== false || u.detailTruncated !== false
      || new TextEncoder().encode(u.detail).byteLength > 8192 || u.source.eventKind !== "integrationCheckProgress") return null;
    const d = JSON.parse(u.detail), result = d.result, pin = d.check;
    const uuid = (v: unknown) => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v);
    const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
    const uint = (v: unknown, min = 0, max = Number.MAX_SAFE_INTEGER) => typeof v === "number" && Number.isSafeInteger(v) && v >= min && v <= max;
    const integerOrNull = (v: unknown) => v === null || (typeof v === "number" && Number.isSafeInteger(v) && v >= -2147483648 && v <= 2147483647);
    const fields = (o: unknown, keys: string[]) => !!o && typeof o === "object" && !Array.isArray(o)
      && Object.keys(o).length === keys.length && keys.every(k => Object.hasOwn(o, k));
    if (!fields(d, ["version", "batchId", "candidateId", "candidateRevision", "mergeDigest", "check", "requiredCheckCount", "result", "syntheticRuntime", "teamSource", "executionAvailable"])
      || d.version !== 1 || !uuid(d.batchId) || !uuid(d.candidateId) || d.candidateRevision !== 1 || !hash(d.mergeDigest)
      || !uint(d.requiredCheckCount, 1, 32) || typeof d.syntheticRuntime !== "boolean" || d.executionAvailable !== false
      || !fields(pin, ["checkId", "catalogRevision", "definitionRevision", "definitionHash", "authorizationGeneration"])
      || !uuid(pin.checkId) || !hash(pin.definitionHash) || !uint(pin.catalogRevision, 1) || !uint(pin.definitionRevision, 1, 64) || !uint(pin.authorizationGeneration, 1)
      || u.source.projectionKey !== `integration.check.batch.v1.${d.batchId}`
      || u.source.commandId !== `integration-check:${d.batchId}:${String(u.source.revision).padStart(3, "0")}`
      || !fields(result, ["index", "actionId", "dispatchId", "runnerInstance", "launchDigest", "outcome", "reason", "exitCode", "signal", "output", "rawOutputDigest", "outputComplete", "discardedBytes", "treeUnchanged", "currentInputs", "descendantQuiescenceVerified", "workspaceReconciled", "candidateValidated"])
      || result.index !== 0 || !uuid(result.actionId) || !uuid(result.dispatchId) || !uuid(result.runnerInstance) || !hash(result.launchDigest)
      || !["exitZero", "exitNonzero", "interrupted", "unknown"].includes(result.outcome)
      || !(result.reason === null || ["processExited", "stopRequested", "controlEof", "heartbeatExpired", "runtimeExpired", "protocolViolation", "resultChannelLost", "spawnFailed", "internalFailure", "startupExpired", "inputBackpressure", "inputClosed", "outputBackpressure", "outputIncomplete"].includes(result.reason))
      || !integerOrNull(result.exitCode) || !integerOrNull(result.signal) || !uint(result.discardedBytes)
      || !(result.rawOutputDigest === null || hash(result.rawOutputDigest)) || typeof result.outputComplete !== "boolean"
      || typeof result.treeUnchanged !== "boolean" || typeof result.currentInputs !== "boolean"
      || result.descendantQuiescenceVerified !== false || result.workspaceReconciled !== false || result.candidateValidated !== false
      || !(result.output === null || (fields(result.output, ["hash", "size"]) && hash(result.output.hash) && uint(result.output.size)))
      || !fields(d.teamSource, ["projectionKey", "commandId", "revision", "eventId", "eventSequence", "eventKind", "recordedAt", "eventDigest", "projectionDigest"])
      || d.teamSource.projectionKey !== `plans.team.v1.${u.teamId}` || d.teamSource.eventKind !== "teamPlanChanged"
      || !uint(d.teamSource.revision, 1) || !uint(d.teamSource.eventSequence, 1) || !uuid(d.teamSource.eventId)
      || !hash(d.teamSource.eventDigest) || !hash(d.teamSource.projectionDigest) || typeof d.teamSource.commandId !== "string"
      || !d.teamSource.commandId || d.teamSource.commandId.length > 256 || !timestamp(d.teamSource.recordedAt)) return null;
    return { syntheticRuntime: d.syntheticRuntime, outcome: result.outcome, requiredCheckCount: d.requiredCheckCount };
  } catch { return null; }
}

export function CheckObservationDisplay({ entry }: { entry: RecipientInboxEntry }) {
  const summary = checkObservationSummary(entry);
  if (!summary) return null;
  const outcome = { exitZero: "Command exited zero", exitNonzero: "Command failed", interrupted: "Command interrupted", unknown: "Command outcome unknown" }[summary.outcome];
  return <>
    <p>{outcome}. One command outcome recorded from {summary.requiredCheckCount} selected {summary.requiredCheckCount === 1 ? "check" : "checks"}. Candidate remains unvalidated.</p>
    <p className="fine-print">Complete required checks and descendant quiescence remain unproven.{summary.syntheticRuntime ? " Synthetic runtime fixture; no native qualification." : ""}</p>
    <details><summary>Check observation metadata</summary><pre>{JSON.stringify({ source: entry.update.source, observation: JSON.parse(entry.update.detail) }, null, 2)}</pre></details>
  </>;
}

function validateEntry(entry: RecipientInboxEntry, recipient: InboxRecipient) {
  const update = entry.update, source = update.source;
  requireMatch(sameRecipient(entry.recipient, recipient) && positive(entry.sequence)
    && !!update.updateId && update.projectId === recipient.projectId && update.teamId === recipient.teamId
    && update.conversationId === recipient.conversationId && update.approvedPlanRevision === recipient.approvedPlanRevision
    && update.approvedPlanHash === recipient.approvedPlanHash && update.instruction === false && update.simulation === false
    && ["declared", "observed", "validated"].includes(update.evidenceKind)
    && typeof update.title === "string" && typeof update.detail === "string" && new TextEncoder().encode(update.detail).byteLength <= 8192 && typeof update.detailTruncated === "boolean"
    && !!source.eventId && !!source.commandId && !!source.projectionKey && !!source.eventKind
    && !!source.eventDigest && !!source.projectionDigest && positive(source.revision)
    && positive(source.eventSequence) && timestamp(source.recordedAt));
  if (update.sourceDetailScope === "userApprovedPlan") requireMatch(update.author.type === "user");
  else if (update.sourceDetailScope === "requiredDependency") requireMatch(update.author.type === "user" && source.eventKind === "artifactDependencyChanged");
  else if (update.sourceDetailScope === "integrationCheck") requireMatch(checkObservationSummary(entry) !== null);
  else {
    const author = update.author;
    requireMatch(update.sourceDetailScope === "authorAndParent" && author.type === "worker");
    if (author.type !== "worker") throw new PreviewMismatch();
    requireMatch(!!author.agentId && !!author.assignmentId && positive(author.generation)
      && !!author.parentAgentId && positive(author.parentGeneration)
      && (recipient.role === "supervisor"
        ? recipient.agentId === author.parentAgentId && recipient.generation === author.parentGeneration
        : recipient.parentAgentId === author.parentAgentId && recipient.parentGeneration === author.parentGeneration)
      && (recipient.agentId !== author.agentId
        || (recipient.assignmentId === author.assignmentId && recipient.generation === author.generation)));
    if (sibling(entry)) requireMatch(update.detail === NORMALIZED_DETAIL);
  }
}

function validatePreview(result: Preview, request: TeamContextPreviewRequest, afterSequence: number) {
  const { recipient, expectedTeamRevision, maxBytes } = request;
  const { page, ingestion, package: pkg } = result;
  const manifest = pkg.manifest, binding = manifest.binding;
  const entries = page.entries;
  requireMatch(result.previewOnly === true && result.executionAvailable === false
    && sameRecipient(result.recipient, recipient) && result.teamRevision === expectedTeamRevision && timestamp(result.capturedAt)
    && page.currentAuthority === true && page.executionAvailable === false && sameRecipient(page.recipient, recipient)
    && count(page.revision) && [page.queuedThrough, page.includedThrough, page.providerAcceptedThrough, page.acknowledgedThrough, page.pendingCount].every(count)
    && page.includedThrough <= page.queuedThrough && page.providerAcceptedThrough <= page.includedThrough
    && page.acknowledgedThrough <= page.includedThrough && page.pendingCount === page.queuedThrough - page.includedThrough
    && entries.length <= request.limit && (page.nextCursor === null
      || (typeof page.nextCursor === "string" && page.nextCursor.length > 0 && page.nextCursor.length <= 1024 && page.nextCursor !== request.after && entries.length > 0))
    && ingestion.projectId === recipient.projectId && ingestion.teamId === recipient.teamId && ingestion.executionAvailable === false
    && [ingestion.revision, ingestion.sourceCursor, ingestion.inspectedEvents, ingestion.routedUpdates, ingestion.rejectedEvents].every(count)
    && typeof ingestion.hasMore === "boolean");
  const sourceIds = new Set<string>(), updateIds = new Set<string>();
  let previous = afterSequence;
  for (const entry of entries) {
    validateEntry(entry, recipient);
    requireMatch(entry.sequence > previous && entry.sequence <= page.queuedThrough && !sourceIds.has(entry.update.source.eventId)
      && !updateIds.has(entry.update.updateId));
    previous = entry.sequence; sourceIds.add(entry.update.source.eventId); updateIds.add(entry.update.updateId);
  }
  const missing = recipient.role === "worker" ? ["account", "workspace", "policy"] : ["account", "policy"];
  requireMatch(result.missingBindings.length === missing.length && missing.every(value => result.missingBindings.includes(value))
    && manifest.schemaVersion === 2 && manifest.deliveryStatus === "notDelivered" && binding.phase?.type === "approvedExecution"
    && binding.simulation === false && binding.projectId === recipient.projectId && binding.teamId === recipient.teamId
    && binding.conversationId === recipient.conversationId && binding.recipientId === recipient.agentId
    && binding.assignmentId === recipient.assignmentId && binding.approvedPlanRevision === recipient.approvedPlanRevision
    && binding.supervisorGeneration === (recipient.role === "supervisor" ? recipient.generation : recipient.parentGeneration)
    && binding.assignmentGeneration === (recipient.role === "worker" ? recipient.generation : null)
    && binding.accountBindingId === null && binding.accountGeneration === null && binding.workspaceId === null
    && binding.workspaceGeneration === null && binding.policyRevision === 0
    && binding.sourceRevision === Math.max(expectedTeamRevision, ...entries.map(entry => entry.update.source.revision))
    && binding.evidenceWatermark === Math.max(0, ...entries.map(entry => entry.update.source.eventSequence))
    && manifest.maxBytes === maxBytes && count(manifest.actualBytes)
    && manifest.actualBytes === new TextEncoder().encode(pkg.providerInput).byteLength && manifest.actualBytes <= maxBytes
    && /^[a-f0-9]{64}$/.test(manifest.contentHash) && manifest.tokenCount === null);
  const seen = new Set<string>(), exclusions = new Set(request.excludedEventIds);
  for (const id of manifest.includedEventIds) {
    requireMatch(sourceIds.has(id) && !seen.has(id) && !exclusions.has(id)); seen.add(id);
  }
  for (const omission of manifest.omissions) {
    requireMatch(!seen.has(omission.eventId) && entries.some(entry => entry.update.source.eventId === omission.eventId && entry.update.source.eventSequence === omission.sequence)
      && omission.reason === (exclusions.has(omission.eventId) ? "userExcluded" : "sizeBudget"));
    seen.add(omission.eventId);
  }
  requireMatch(seen.size === sourceIds.size);
  // The rendered package must describe the same sanitized evidence as the inspected page.
  const envelope = JSON.parse(pkg.providerInput) as {
    schemaVersion: number; binding: typeof binding; omittedCount: number;
    evidence: { eventId: string; projectId: string; conversationId: string; sequence: number; sourceRevision: number; kind: string; title: string; detail: string; simulation: boolean }[];
  };
  requireMatch(envelope.schemaVersion === 2 && sameObject(envelope.binding, binding)
    && envelope.omittedCount === manifest.omissions.length && envelope.evidence.length === manifest.includedEventIds.length);
  const rendered = new Set<string>();
  for (const evidence of envelope.evidence) {
    const entry = entries.find(entry => entry.update.source.eventId === evidence.eventId);
    requireMatch(!!entry && manifest.includedEventIds.includes(evidence.eventId) && !rendered.has(evidence.eventId));
    if (!entry) throw new PreviewMismatch();
    requireMatch(evidence.projectId === recipient.projectId && evidence.conversationId === recipient.conversationId
      && evidence.sequence === entry.update.source.eventSequence && evidence.sourceRevision === entry.update.source.revision
      && evidence.kind === entry.update.evidenceKind && evidence.title === entry.update.title && evidence.simulation === false);
    const detail = JSON.parse(evidence.detail) as { updateId: string; recipientQueueSequence: number; source: object; author: object; instruction: boolean; detailScope: string; detailTruncated: boolean; detail: string };
    requireMatch(detail.updateId === entry.update.updateId && detail.recipientQueueSequence === entry.sequence
      && sameObject(detail.source, entry.update.source) && sameObject(detail.author, entry.update.author)
      && detail.instruction === false && detail.detailScope === entry.update.sourceDetailScope
      && detail.detailTruncated === entry.update.detailTruncated && detail.detail === entry.update.detail);
    rendered.add(evidence.eventId);
  }
}

function validateDetail(result: TeamEvidenceRead, recipient: InboxRecipient, teamRevision: number, candidate: RecipientInboxEntry) {
  requireMatch(result.previewOnly === true && result.executionAvailable === false && sameRecipient(result.recipient, recipient)
    && result.teamRevision === teamRevision && timestamp(result.capturedAt));
  validateEntry(result.entry, recipient);
  const update = result.entry.update;
  requireMatch(result.entry.sequence === candidate.sequence && update.updateId === candidate.update.updateId
    && sameObject(update.source, candidate.update.source) && sameObject(update.author, candidate.update.author)
    && update.sourceDetailScope === candidate.update.sourceDetailScope && update.title === candidate.update.title
    && update.evidenceKind === candidate.update.evidenceKind
    && result.detailAccess === (sibling(candidate) || update.sourceDetailScope === "integrationCheck" ? "normalized" : "full")
    && (update.sourceDetailScope !== "integrationCheck" || update.detail === candidate.update.detail));
}

/** Explicit, read-only inspection. Prepared turns retain their separately sealed context. */
export function TeamContextPreview({ api, selected, teamRevision }: {
  api: CoordinatorApi; selected: InboxRecipient; teamRevision: number;
}) {
  const sourceKey = JSON.stringify([teamRevision, ...recipientFields.map(key => selected[key])]);
  const [maxBytes, setMaxBytes] = useState(32_768);
  const [excluded, setExcluded] = useState<string[]>([]);
  const [saved, setSaved] = useState<{ api: CoordinatorApi; key: string; request: TeamContextPreviewRequest; result: Preview; afterSequence: number } | null>(null);
  const [detail, setDetail] = useState<TeamEvidenceRead | null>(null);
  const [busy, setBusy] = useState<"preview" | "detail" | null>(null);
  const [failure, setFailure] = useState(false);
  const serial = useRef(0), pending = useRef(false);
  const currentScope = useRef({ api, sourceKey }); currentScope.current = { api, sourceKey };
  const scoped = saved?.api === api && saved.key === sourceKey ? saved : null;
  const settingsMatch = scoped && scoped.request.maxBytes === maxBytes
    && JSON.stringify([...scoped.request.excludedEventIds].sort()) === JSON.stringify([...excluded].sort());
  const current = settingsMatch ? scoped.result : null;
  const resetPending = () => { serial.current += 1; pending.current = false; setBusy(null); setFailure(false); setDetail(null); };
  useEffect(() => {
    resetPending(); setSaved(null); setExcluded([]);
    return () => { serial.current += 1; };
  }, [api, sourceKey]);
  const isCurrent = (requestSerial: number) => requestSerial === serial.current
    && currentScope.current.api === api && currentScope.current.sourceKey === sourceKey;
  const compile = async (after = scoped?.request.after ?? null, afterSequence = scoped?.afterSequence ?? 0, exclusions = excluded) => {
    if (pending.current || api.transport !== "native") return;
    pending.current = true; const requestSerial = ++serial.current;
    setBusy("preview"); setFailure(false); setDetail(null);
    const request = { recipient: selected, expectedTeamRevision: teamRevision, after, limit: PAGE_SIZE, maxBytes, excludedEventIds: [...exclusions] };
    try {
      const result = await api.previewTeamContext(request);
      if (!isCurrent(requestSerial)) return;
      validatePreview(result, request, afterSequence);
      setSaved({ api, key: sourceKey, request, result, afterSequence }); setExcluded(exclusions);
    } catch { if (isCurrent(requestSerial)) { setFailure(true); setSaved(null); } }
    finally { if (isCurrent(requestSerial)) { pending.current = false; setBusy(null); } }
  };
  const readDetail = async (entry: RecipientInboxEntry) => {
    if (pending.current || api.transport !== "native") return;
    pending.current = true; const requestSerial = ++serial.current;
    setBusy("detail"); setDetail(null); setFailure(false);
    try {
      const result = await api.readTeamEvidence({ recipient: selected, expectedTeamRevision: teamRevision, sequence: entry.sequence, updateId: entry.update.updateId });
      if (!isCurrent(requestSerial)) return;
      validateDetail(result, selected, teamRevision, entry); setDetail(result);
    } catch { if (isCurrent(requestSerial)) setFailure(true); }
    finally { if (isCurrent(requestSerial)) { pending.current = false; setBusy(null); } }
  };
  return <section className="context-inspector production-context" aria-label="Production context preview">
    <h3>Preview shared context</h3>
    <p className="context-scope-label">Production evidence · Read-only preview · Not delivered</p>
    <p className="fine-print">Inspect the currently routed evidence for this recipient. Previewing and reading detail do not refresh ingestion, change delivery receipts or start a turn. A prepared turn keeps its own immutable input; this preview does not replace it.</p>
    {api.transport !== "native" && <p role="status">Production context inspection requires the native desktop app.</p>}
    <label>Preview byte limit <select aria-label="Production context byte limit" value={maxBytes} disabled={busy !== null} onChange={event => { resetPending(); setMaxBytes(Number(event.target.value)); }}>
      {[8192, 16384, 32768, 65536, 131072].map(bytes => <option key={bytes} value={bytes}>{bytes / 1024} KiB</option>)}
    </select></label>
    <button className="button secondary" disabled={busy !== null || api.transport !== "native"} onClick={() => void compile()}>{busy === "preview" ? "Compiling shared preview…" : "Compile shared context preview"}</button>
    {failure && <p role="alert">Shared context could not be verified for the selected recipient, plan, source or preview options. Refresh the plan and try again. Existing records are preserved.</p>}
    {scoped && <>
      <p className="fine-print">Captured <time dateTime={scoped.result.capturedAt}>{scoped.result.capturedAt}</time> · Team revision {scoped.result.teamRevision} · Source cursor {scoped.result.ingestion.sourceCursor} · Queue through {scoped.result.page.queuedThrough}</p>
      <p className="fine-print">This is a bounded page of routed history, not the next turn’s selection. {scoped.result.ingestion.hasMore ? "More committed source events await inbox refresh. " : ""}Native child activity is unavailable; agent reports describe declared, observed or validated evidence only.</p>
      {scoped.result.ingestion.rejectedEvents > 0 && <p className="fine-print">{scoped.result.ingestion.rejectedEvents} source events were rejected during the last ingestion pass.</p>}
      <p className="fine-print">Missing execution bindings: {scoped.result.missingBindings.join(", ")}. This preview grants no execution authority.</p>
      <fieldset disabled={busy !== null}>
        <legend>Evidence candidates in this page</legend>
        {scoped.result.page.entries.length === 0 && <p>No routed evidence in this page.</p>}
        {scoped.result.page.entries.map(entry => <div key={entry.update.updateId} className="context-evidence-item">
          <label><input type="checkbox" aria-label={`Include source event ${entry.update.source.eventSequence}`} checked={!excluded.includes(entry.update.source.eventId)} onChange={event => {
            resetPending(); setExcluded(ids => event.target.checked ? ids.filter(id => id !== entry.update.source.eventId) : [...ids, entry.update.source.eventId]);
          }} />{entry.update.title}</label>
          <p className="fine-print">{entry.update.evidenceKind} · Queue {entry.sequence} · Source event {entry.update.source.eventSequence} · <time dateTime={entry.update.source.recordedAt}>{entry.update.source.recordedAt}</time></p>
          {entry.update.sourceDetailScope === "integrationCheck" ? <CheckObservationDisplay entry={entry} /> : <p>{entry.update.detail}</p>}
          <button className="button secondary" onClick={() => void readDetail(entry)}>Inspect source event {entry.update.source.eventSequence}</button>
        </div>)}
      </fieldset>
      {!settingsMatch && <p role="status">Preview settings changed. Compile again to inspect the updated package.</p>}
      {current && <div className="context-result">
        <h4>Compiled candidate · not delivered</h4>
        <p>{current.package.manifest.actualBytes.toLocaleString()} / {current.package.manifest.maxBytes.toLocaleString()} bytes · {current.package.manifest.includedEventIds.length} included · {current.package.manifest.omissions.length} omitted</p>
        <p className="fine-print">Required objective, roster and constraints stay included. The byte limit is enforced; token count is provider dependent.</p>
        <details><summary>Preview manifest and omissions</summary>
          <code className="context-hash">{current.package.manifest.contentHash}</code>
          <p className="fine-print">Evidence watermark {current.package.manifest.binding.evidenceWatermark} · Source revision {current.package.manifest.binding.sourceRevision}</p>
          <ul>{current.package.manifest.omissions.map(item => <li key={item.eventId}>Source event {item.sequence}: {item.reason === "userExcluded" ? "excluded by you" : "byte limit"}</li>)}</ul>
          {current.package.manifest.omissions.length === 0 && <p>No candidate evidence omitted.</p>}
        </details>
        <label>Exact preview content<textarea aria-label="Production preview content" readOnly value={current.package.providerInput} rows={16} spellCheck={false} /></label>
      </div>}
      <button className="button secondary" disabled={busy !== null || !scoped.result.page.nextCursor} onClick={() => void compile(scoped.result.page.nextCursor, scoped.result.page.entries.at(-1)?.sequence ?? scoped.afterSequence, [])}>Preview next evidence page</button>
      {scoped.request.after !== null && <button className="button secondary" disabled={busy !== null} onClick={() => void compile(null, 0, [])}>Preview first evidence page</button>}
    </>}
    {scoped && detail && <section aria-label="Retrieved source detail">
      <h4>{detail.entry.update.sourceDetailScope === "integrationCheck" ? "Authenticated command observation summary" : detail.detailAccess === "full" ? "Authorized source detail" : "Shared activity only"}</h4>
      <p className="fine-print">Source event {detail.entry.update.source.eventSequence} · Queue {detail.entry.sequence} · Retrieved <time dateTime={detail.capturedAt}>{detail.capturedAt}</time>{detail.entry.update.detailTruncated ? " · Detail truncated" : ""}</p>
      <p className="fine-print">Evidence only. Source detail is scoped to the author and parent; sibling recipients receive a normalized activity notice.</p>
      {detail.entry.update.sourceDetailScope === "integrationCheck" ? <CheckObservationDisplay entry={detail.entry} /> : <pre>{detail.entry.update.detail}</pre>}
    </section>}
  </section>;
}
