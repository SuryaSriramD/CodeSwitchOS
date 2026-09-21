import { useEffect, useRef, useState } from "react";
import type { CoordinatorApi, InboxRecipient, ProductionAssignment, RecipientInboxPage, TeamInboxIngestionView } from "@codeswitchos/shared";

import { TeamContextPreview, checkObservationSummary, CheckObservationDisplay } from "./TeamContextPreview";
import { InboxSyncStatus } from "./InboxSyncStatus";

const PAGE_SIZE = 16;
const recipientFields: (keyof InboxRecipient)[] = ["projectId", "conversationId", "teamId", "approvedPlanRevision", "approvedPlanHash", "role", "agentId", "generation", "assignmentId", "parentAgentId", "parentGeneration"];
const sameRecipient = (a: InboxRecipient, b: InboxRecipient) => recipientFields.every(key => a[key] === b[key]);
const recipientKey = (recipient: InboxRecipient) => JSON.stringify(recipientFields.map(key => recipient[key]));
const count = (value: number) => Number.isSafeInteger(value) && value >= 0;
const positive = (value: number) => count(value) && value > 0;
class InboxMismatch extends Error {}
const sourceIssues = new Map([
  ["missingSourceIdentity", "A source event is missing its original identity."],
  ["invalidSourceIdentity", "A source event has an invalid identity."],
  ["staleHierarchy", "A source event belongs to an earlier hierarchy or plan."],
  ["invalidSource", "A source event could not be authenticated."],
]);
const receiptFields = ["queuedThrough", "includedThrough", "providerAcceptedThrough", "acknowledgedThrough"] as const;
type ReceiptHead = Pick<RecipientInboxPage, "revision" | typeof receiptFields[number]>;

/** Durable shared evidence only. Refresh routes committed facts; it never sends model input. */
export function TeamInbox({ api, teamId, projectId, teamRevision, workerAssignments = [] }: {
  api: CoordinatorApi; teamId: string; projectId: string; teamRevision: number;
  workerAssignments?: Pick<ProductionAssignment, "id" | "workerId" | "title">[];
}) {
  const [recipients, setRecipients] = useState<InboxRecipient[]>([]);
  const [selected, setSelected] = useState<InboxRecipient | null>(null);
  const [page, setPage] = useState<RecipientInboxPage | null>(null);
  const [ingestion, setIngestion] = useState<TeamInboxIngestionView | null>(null);
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<"mismatch" | "read" | null>(null);
  const epoch = useRef(0);
  const pending = useRef(false);
  const heads = useRef(new Map<string, ReceiptHead>());
  useEffect(() => {
    epoch.current += 1; pending.current = false;
    heads.current.clear();
    setRecipients([]); setSelected(null); setPage(null); setIngestion(null); setBusy(false); setFailure(null);
    return () => { epoch.current += 1; };
  }, [api, teamId, projectId, teamRevision]);

  const validRecipient = (recipient: InboxRecipient) => recipient.teamId === teamId && recipient.projectId === projectId
    && !!recipient.conversationId && !!recipient.agentId && !!recipient.approvedPlanHash
    && positive(recipient.approvedPlanRevision) && positive(recipient.generation)
    && (recipient.role === "supervisor"
      ? recipient.assignmentId === null && recipient.parentAgentId === null && recipient.parentGeneration === null
      : recipient.role === "worker" && !!recipient.assignmentId && !!recipient.parentAgentId
        && recipient.parentGeneration !== null && positive(recipient.parentGeneration));
  const read = async (recipient: InboxRecipient, after: string | null, roster = recipients) => {
    const result = await api.getTeamInbox({ recipient, after, limit: PAGE_SIZE });
    const previous = heads.current.get(recipientKey(recipient));
    if (result.executionAvailable !== false || typeof result.currentAuthority !== "boolean"
      || !validRecipient(result.recipient) || !sameRecipient(result.recipient, recipient)
      || !count(result.revision) || !receiptFields.every(field => count(result[field])) || !count(result.pendingCount)
      || result.includedThrough > result.queuedThrough || result.providerAcceptedThrough > result.includedThrough
      || result.acknowledgedThrough > result.includedThrough || result.pendingCount !== result.queuedThrough - result.includedThrough
      || result.entries.length > PAGE_SIZE || (result.nextCursor !== null && (!result.nextCursor || result.nextCursor.length > 1024 || result.nextCursor === after))
      || (previous && (result.revision < previous.revision || receiptFields.some(field => result[field] < previous[field]))))
      throw new InboxMismatch();
    let sequence = after && page && sameRecipient(page.recipient, recipient) ? page.entries.at(-1)?.sequence ?? 0 : 0;
    const updateIds = new Set<string>();
    for (const entry of result.entries) {
      const update = entry.update;
      if (!positive(entry.sequence) || entry.sequence <= sequence || entry.sequence > result.queuedThrough
        || !sameRecipient(entry.recipient, recipient) || !update.updateId || updateIds.has(update.updateId)
        || update.instruction !== false || update.simulation !== false || update.projectId !== projectId
        || update.teamId !== teamId || update.conversationId !== recipient.conversationId
        || update.approvedPlanRevision !== recipient.approvedPlanRevision || update.approvedPlanHash !== recipient.approvedPlanHash
        || !positive(update.source.eventSequence) || !positive(update.source.revision)
        || !update.source.eventId || !update.source.commandId || !update.source.projectionKey
        || !update.source.eventDigest || !update.source.projectionDigest) throw new InboxMismatch();
      if (update.sourceDetailScope === "userApprovedPlan") {
        if (update.author.type !== "user") throw new InboxMismatch();
      } else if (update.sourceDetailScope === "requiredDependency") {
        if (update.author.type !== "user" || update.source.eventKind !== "artifactDependencyChanged") throw new InboxMismatch();
      } else if (update.sourceDetailScope === "integrationCheck") {
        if (checkObservationSummary(entry) === null) throw new InboxMismatch();
      } else if (update.sourceDetailScope === "authorAndParent" && update.author.type === "worker") {
        const author = update.author;
        if (!author.agentId || !author.assignmentId || !author.parentAgentId
          || !positive(author.generation) || !positive(author.parentGeneration)
          || !roster.some(member => member.role === "worker" && member.agentId === author.agentId
            && member.assignmentId === author.assignmentId && member.generation === author.generation
            && member.parentAgentId === author.parentAgentId && member.parentGeneration === author.parentGeneration)
          || (recipient.role === "supervisor"
            ? recipient.agentId !== author.parentAgentId || recipient.generation !== author.parentGeneration
            : recipient.parentAgentId !== author.parentAgentId
              || recipient.parentGeneration !== author.parentGeneration)) throw new InboxMismatch();
      } else throw new InboxMismatch();
      sequence = entry.sequence; updateIds.add(update.updateId);
    }
    return result;
  };
  const acceptPage = (next: RecipientInboxPage | null) => {
    if (next) heads.current.set(recipientKey(next.recipient), next);
    setPage(next);
  };
  const perform = async (operation: (current: number) => Promise<void>) => {
    if (pending.current) return;
    pending.current = true; setBusy(true); setFailure(null);
    const current = epoch.current;
    try { await operation(current); }
    catch (error) { if (current === epoch.current) setFailure(error instanceof InboxMismatch ? "mismatch" : "read"); }
    finally { if (current === epoch.current) { pending.current = false; setBusy(false); } }
  };
  const refresh = () => perform(async (current) => {
    const result = await api.reconcileTeamInbox({ teamId, maxEvents: 16 });
    if (current !== epoch.current) return;
    if (result.teamId !== teamId || result.projectId !== projectId || result.executionAvailable !== false) throw new InboxMismatch();
    setIngestion(result);
    const roster = await api.getTeamInboxRecipients(teamId);
    if (current !== epoch.current) return;
    const supervisor = roster.recipients.find(r => r.role === "supervisor");
    if (roster.teamId !== teamId || roster.teamRevision !== teamRevision || roster.recipients.length > 3
      || new Set(roster.recipients.map(r => r.agentId)).size !== roster.recipients.length
      || roster.recipients.filter(r => r.role === "supervisor").length > 1
      || roster.recipients.some(r => !validRecipient(r) || (supervisor && (r.conversationId !== supervisor.conversationId
        || r.approvedPlanRevision !== supervisor.approvedPlanRevision || r.approvedPlanHash !== supervisor.approvedPlanHash))
        || (r.role === "worker" && (!supervisor || r.parentAgentId !== supervisor.agentId || r.parentGeneration !== supervisor.generation)))) throw new InboxMismatch();
    const recipient = roster.recipients.find((r) => r.agentId === selected?.agentId) ?? roster.recipients[0] ?? null;
    const next = recipient ? await read(recipient, null, roster.recipients) : null;
    if (current !== epoch.current) return;
    setRecipients(roster.recipients); setSelected(recipient); acceptPage(next);
  });
  const open = (recipient: InboxRecipient, after: string | null = null) => perform(async (current) => {
    const next = await read(recipient, after);
    if (current !== epoch.current) return;
    setSelected(recipient); acceptPage(next);
  });

  return <section className="saved-binding" aria-label="Shared work inboxes">
    <h3>Shared work context</h3>
    <InboxSyncStatus api={api} />
    <p className="fine-print">Review the durable evidence queued for each agent. Refresh processes up to 16 committed project events. Reading this view does not deliver context, run an agent or issue an instruction.</p>
    <button className="button secondary" disabled={busy} onClick={() => void refresh()}>
      {busy ? "Loading shared evidence…" : ingestion?.hasMore ? "Continue refreshing shared evidence" : "Refresh shared evidence"}
    </button>
    {failure && <p role="alert">Shared evidence could not be verified. {failure === "mismatch" ? "The response does not match the selected recipient, plan or saved receipt range. " : ""}Refresh the plan and try again. Existing records are preserved.</p>}
    {ingestion && <p className="fine-print">Source events inspected: {ingestion.inspectedEvents} · Updates routed: {ingestion.routedUpdates} · Rejected: {ingestion.rejectedEvents}{ingestion.hasMore ? " · More events await refresh" : ""}</p>}
    {ingestion?.lastIssue && <p className="fine-print">A source event requires review: {sourceIssues.get(ingestion.lastIssue.code) ?? "Its evidence could not be verified."} (event {ingestion.lastIssue.eventSequence}).</p>}
    {recipients.length > 0 && <label>Agent inbox
      <select disabled={busy} value={selected?.agentId ?? ""} onChange={(event) => {
        const recipient = recipients.find((r) => r.agentId === event.target.value);
        if (recipient) void open(recipient);
      }}>
        {recipients.map((recipient) => {
          // Recipient order follows UUIDs. Desktop worker numbers belong to the
          // saved assignment slots, whose order is supplied by the plan view.
          const slot = workerAssignments.findIndex(assignment => assignment.id === recipient.assignmentId && assignment.workerId === recipient.agentId);
          const label = recipient.role === "supervisor" ? "Supervisor"
            : slot < 0 ? "Worker" : `Worker ${slot + 1}: ${workerAssignments[slot].title}`;
          return <option key={recipient.agentId} value={recipient.agentId}>{label} · {recipient.agentId.slice(0, 8)}</option>;
        })}
      </select>
    </label>}
    {page && <div>
      <p><strong>{page.currentAuthority ? "Current assignment evidence" : "Historical assignment evidence"}</strong> · {page.pendingCount} queued updates beyond the contiguous included prefix</p>
      <p className="fine-print">Queued through {page.queuedThrough} · Included through {page.includedThrough} · Provider accepted through {page.providerAcceptedThrough} · Acknowledged through {page.acknowledgedThrough}</p>
      <p className="fine-print">These are recorded contiguous queue ranges, not counts from this page. A gap can leave a later update’s receipt outside the range. Inclusion, provider acceptance and explicit acknowledgment are separate facts; none proves understanding or successful work.</p>
      <p className="fine-print">The backlog can include later updates already delivered out of order. This summary does not identify which individual updates remain undelivered.</p>
      {page.acknowledgedThrough === 0 && <p className="fine-print">No contiguous explicit acknowledgment is recorded. Unsupported acknowledgment remains unknown.</p>}
      {!page.currentAuthority && <p className="fine-print">These receipts belong to a historical assignment. They do not restore an agent or authorize another turn.</p>}
      {page.entries.length === 0 && <p>No updates in this page.</p>}
      <ol>{page.entries.map((entry) => <li key={entry.update.updateId}>
        <strong>{entry.update.title}</strong> <span className="fine-print">{entry.update.evidenceKind} · Queue {entry.sequence} · Source event {entry.update.source.eventSequence}</span>
        {entry.update.sourceDetailScope === "integrationCheck" ? <CheckObservationDisplay entry={entry} /> : <p>{entry.update.sourceDetailScope === "authorAndParent" && entry.update.author.type === "worker"
          && page.recipient.role === "worker" && page.recipient.agentId !== entry.update.author.agentId
          ? "Shared worker activity was recorded. Source details are available only to its author and parent."
          : entry.update.detail}</p>}
        {entry.update.sourceDetailScope === "requiredDependency" && <p className="fine-print">Dependency update recorded. Refreshing an existing workspace to the selected version is not yet available.</p>}
        <p className="fine-print"><time dateTime={entry.update.source.recordedAt}>{entry.update.source.recordedAt}</time> · Evidence only{entry.update.detailTruncated ? " · Details truncated" : ""}</p>
      </li>)}</ol>
      {page.currentAuthority && selected && <TeamContextPreview api={api} selected={selected} teamRevision={teamRevision} />}
      <button className="button secondary" disabled={busy || !page.nextCursor || !selected} onClick={() => { if (selected && page.nextCursor) void open(selected, page.nextCursor); }}>Next inbox page</button>
    </div>}
  </section>;
}
