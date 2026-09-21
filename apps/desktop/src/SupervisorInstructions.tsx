import { useEffect, useMemo, useRef, useState } from "react";
import type { CoordinatorApi, InboxRecipient, InboxSourceReference, ProductionSelection, ProductionTeamPlan,
  SupervisorDecisionSource, SupervisorInstructionsBinding, SupervisorInstructionsPage, SupervisorInstructionsRequest } from "@codeswitchos/shared";

type Api = Pick<CoordinatorApi, "transport" | "getSupervisorInstructions">;
const PAGE_SIZE = 8;
const fields: (keyof InboxRecipient)[] = ["projectId", "conversationId", "teamId", "approvedPlanRevision", "approvedPlanHash", "role", "agentId", "generation", "assignmentId", "parentAgentId", "parentGeneration"];
const same = (a: InboxRecipient, b: InboxRecipient) => fields.every(key => a[key] === b[key]);
const integer = (n: number) => Number.isSafeInteger(n) && n >= 0;
const positive = (n: number) => integer(n) && n > 0;
const text = (value: unknown, max: number): value is string => typeof value === "string" && value.length > 0 && value.length <= max && !value.includes("\0") && new TextEncoder().encode(value).length <= max;
const uuid = (value: string) => typeof value === "string" && /^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$/.test(value) && value !== "00000000-0000-0000-0000-000000000000";
const digest = (value: string) => typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
const timestamp = (value: string) => text(value, 64) && Number.isFinite(Date.parse(value));
const sourceValid = (source: SupervisorDecisionSource) => uuid(source.runId) && uuid(source.actionId) && positive(source.runGeneration)
  && [source.contextReceiptCommandId, source.admissionCommandId, source.resultCommandId].every(value => text(value, 256));
const evidenceValid = (source: InboxSourceReference) => text(source.projectionKey, 512) && text(source.commandId, 256)
  && uuid(source.eventId) && text(source.eventKind, 128) && timestamp(source.recordedAt) && digest(source.eventDigest)
  && digest(source.projectionDigest) && positive(source.revision) && positive(source.eventSequence);

export function supervisorInstructionsBinding(selection: ProductionSelection, team: ProductionTeamPlan): SupervisorInstructionsBinding {
  const approved = team.approved!;
  const supervisor: InboxRecipient = { projectId: team.projectId, conversationId: team.conversationId, teamId: team.teamId,
    approvedPlanRevision: approved.revision, approvedPlanHash: approved.contentHash, role: "supervisor", agentId: team.supervisorId,
    generation: team.supervisorGeneration, assignmentId: null, parentAgentId: null, parentGeneration: null };
  return { selectionRevision: selection.revision, teamRevision: team.revision, supervisor,
    workers: approved.assignments.map(worker => ({ ...supervisor, role: "worker", agentId: worker.workerId, generation: worker.generation,
      assignmentId: worker.id, parentAgentId: supervisor.agentId, parentGeneration: supervisor.generation })) };
}
function validate(page: SupervisorInstructionsPage, request: SupervisorInstructionsRequest, binding: SupervisorInstructionsBinding, previous: SupervisorInstructionsPage | null) {
  const own = page.request, actual = page.binding, p = page.progress;
  if (page.readOnly !== true || page.executionAvailable !== false || !timestamp(page.capturedAt)
    || own.selection.expectedProjectId !== request.selection.expectedProjectId || own.selection.expectedTeamId !== request.selection.expectedTeamId
    || own.selection.expectedSelectionRevision !== request.selection.expectedSelectionRevision || own.expectedTeamRevision !== request.expectedTeamRevision
    || own.targetAssignmentId !== request.targetAssignmentId || own.after !== request.after || own.limit !== request.limit
    || actual.selectionRevision !== binding.selectionRevision || actual.teamRevision !== binding.teamRevision || !same(actual.supervisor, binding.supervisor)
    || actual.workers.length !== binding.workers.length || actual.workers.length > 2
    || new Set(actual.workers.map(w => w.assignmentId)).size !== actual.workers.length
    || actual.workers.some(w => !binding.workers.some(expected => same(expected, w)))
    || !integer(p.revision) || !integer(p.decidedThrough) || !integer(p.observedQueueBound) || p.decidedThrough > p.observedQueueBound || typeof p.hasMore !== "boolean"
    || (request.after !== null && (!previous || p.revision !== previous.progress.revision))
    || !integer(page.scannedRecords) || page.scannedRecords > 64 || page.decisions.length > PAGE_SIZE || page.instructions.length > PAGE_SIZE
    || (page.nextCursor !== null && (!text(page.nextCursor, 8192) || page.nextCursor === request.after))) throw new Error();
  if (request.targetAssignmentId === null) {
    if (page.proposedThrough !== null || page.instructions.length || page.scannedRecords < page.decisions.length
      || new Set(page.decisions.map(d => d.decisionId)).size !== page.decisions.length) throw new Error();
    for (const decision of page.decisions) {
      if (!uuid(decision.decisionId) || !text(decision.commandId, 256) || !sourceValid(decision.source) || !text(decision.note, 2048)
        || !timestamp(decision.recordedAt) || !["noChange", "proposeInstructions"].includes(decision.kind)
        || decision.evidence.length === 0 || decision.evidence.length > 16 || decision.proposedInstructionIds.length > 2
        || decision.proposedInstructionIds.some(id => !uuid(id)) || new Set(decision.proposedInstructionIds).size !== decision.proposedInstructionIds.length
        || (decision.kind === "noChange") !== (decision.proposedInstructionIds.length === 0)
        || decision.evidence.some((e, i) => !positive(e.sequence) || !text(e.updateId, 512) || !evidenceValid(e.source)
          || (i > 0 && e.sequence <= decision.evidence[i - 1].sequence))) throw new Error();
    }
  } else {
    const target = binding.workers.find(w => w.assignmentId === request.targetAssignmentId);
    if (!target || page.decisions.length || page.proposedThrough === null || !integer(page.proposedThrough)
      || page.scannedRecords !== page.instructions.length || new Set(page.instructions.map(i => i.record.instructionId)).size !== page.instructions.length
      || (request.after !== null && page.proposedThrough !== previous?.proposedThrough)) throw new Error();
    let sequence = request.after ? previous?.instructions.at(-1)?.record.sequence ?? -1 : 0;
    for (const item of page.instructions) {
      const record = item.record;
      if (!uuid(record.instructionId) || !uuid(record.decisionId) || record.sequence !== sequence + 1 || record.sequence > page.proposedThrough
        || !same(record.target, target) || record.state !== "proposedPendingAdmission" || record.deliveryStatus !== "notQueued" || record.executionAvailable !== false
        || !sourceValid(item.source) || !timestamp(item.decisionRecordedAt) || !text(record.guidance, 8192)
        || record.approvedScope.length === 0 || record.approvedScope.length > 16 || record.approvedScope.some(scope => !text(scope, 4096))) throw new Error();
      sequence = record.sequence;
    }
    if ((sequence < page.proposedThrough) !== (page.nextCursor !== null)) throw new Error();
  }
}

/** Escaped historical guidance only. Reading never reconciles or starts a turn. */
export function SupervisorInstructions({ api, selection, team }: { api: Api; selection: ProductionSelection; team: ProductionTeamPlan }) {
  const [target, setTarget] = useState<string | null>(null);
  const binding = useMemo(() => supervisorInstructionsBinding(selection, team), [selection, team]);
  const scope = useMemo(() => ({ api, binding, target, active: true }), [api, binding, target]);
  const current = useRef(scope); current.current = scope;
  const sequence = useRef(0); const reading = useRef(false);
  const [saved, setSaved] = useState<{ scope: typeof scope; page: SupervisorInstructionsPage } | null>(null);
  const [busy, setBusy] = useState(false); const [failure, setFailure] = useState(false);
  const page = saved?.scope === scope ? saved.page : null;
  useEffect(() => { scope.active = true; reading.current = false; setBusy(false); setFailure(false); return () => { scope.active = false; }; }, [scope]);
  async function read(after: string | null = null) {
    if (api.transport !== "native" || reading.current) return;
    const owner = scope, serial = ++sequence.current;
    const live = () => owner.active && current.current === owner && serial === sequence.current;
    const request: SupervisorInstructionsRequest = { selection: { expectedProjectId: selection.projectId,
      expectedTeamId: selection.teamId, expectedSelectionRevision: selection.revision }, expectedTeamRevision: team.revision,
      targetAssignmentId: target, after, limit: PAGE_SIZE };
    reading.current = true; setBusy(true); setFailure(false); setSaved(null);
    try {
      const result = await api.getSupervisorInstructions(request);
      if (!live()) return;
      validate(result, request, binding, after ? page : null);
      setSaved({ scope: owner, page: result });
    } catch { if (live()) setFailure(true); }
    finally { if (live()) { reading.current = false; setBusy(false); } }
  }
  return <section className="saved-binding" aria-label="Supervisor decisions and instruction proposals">
    <h3>Supervisor decisions and proposals</h3>
    <p className="fine-print">Read saved decisions and proposed guidance for this approved team. Reading does not queue instructions, admit a turn, deliver context or execute work.</p>
    <label>History view <select value={target ?? "decisions"} onChange={event => setTarget(event.target.value === "decisions" ? null : event.target.value)}>
      <option value="decisions">Supervisor decisions</option>
      {[...team.approved!.assignments].sort((a, b) => selection.slots.findIndex(s => s.assignmentId === a.id) - selection.slots.findIndex(s => s.assignmentId === b.id)).map((worker, index) => <option key={worker.id} value={worker.id}>Worker {index + 1}: {worker.title}</option>)}
    </select></label>
    <button className="button secondary" disabled={busy || api.transport !== "native"} onClick={() => void read()}>{busy ? "Reading supervisor history…" : "Refresh supervisor history"}</button>
    {api.transport !== "native" && <p role="status">Supervisor history is unavailable in browser preview.</p>}
    {failure && <p role="alert">Supervisor history could not be verified for this current team and assignment. Refresh the production plan and try again.</p>}
    {page && <>
      <p className="fine-print">Read at <time dateTime={page.capturedAt}>{page.capturedAt}</time>. Prior-source notes and guidance are untrusted text.</p>
      <h4>Recorded decision progress</h4>
      <p>Decided through {page.progress.decidedThrough} · Queue bound at that recorded progress: {page.progress.observedQueueBound} · Decision revision {page.progress.revision}</p>
      <p className="fine-print">This is a contiguous decision prefix. It is separate from delivery receipts, pending proposals and completed work. Later evidence may already have decisions beyond a gap.</p>
      {page.progress.hasMore && <p className="fine-print">Recorded decision bookkeeping has more coverage to examine. This read does not advance it.</p>}
      {target === null ? <>
        <h4>Decision records</h4>
        <p className="fine-print">This page inspected {page.scannedRecords} saved record keys. Decisions are ordered by record identity, not time.</p>
        {!page.decisions.length && <p>{page.nextCursor ? "No matching decisions in this page. More history remains." : "No matching decisions in this page."}</p>}
        <ol>{page.decisions.map(decision => <li key={decision.decisionId}>
          <strong>{decision.kind === "noChange" ? "No change proposed" : "Instructions proposed"}</strong>
          <p>{decision.note}</p><p className="fine-print">Decision <code>{decision.decisionId}</code> · Command <code>{decision.commandId}</code> · {decision.recordedAt}</p>
          <Source source={decision.source} />
          <details><summary>Original evidence and proposed instruction identities</summary>
            <ul>{decision.evidence.map(e => <li key={e.sequence}>Queue {e.sequence} · Update <code>{e.updateId}</code> · Source event <code>{e.source.eventId}</code> ({e.source.eventSequence}) · Source command <code>{e.source.commandId}</code></li>)}</ul>
            {decision.proposedInstructionIds.map(id => <p key={id}>Proposed instruction <code>{id}</code> · not queued · not executed</p>)}
          </details>
        </li>)}</ol>
      </> : <>
        <h4>Pending instruction proposals</h4>
        <p className="fine-print">Proposals recorded through {page.proposedThrough}. Each proposal requires separate future admission. Guidance grants no authority.</p>
        {!page.instructions.length && <p>No instruction proposals in this page.</p>}
        <ol>{page.instructions.map(({ record, source, decisionRecordedAt }) => <li key={record.instructionId}>
          <strong>Proposed · pending admission · not queued · not executed</strong><p>{record.guidance}</p>
          <p className="fine-print">Instruction <code>{record.instructionId}</code> · Sequence {record.sequence} · Decision <code>{record.decisionId}</code> · {decisionRecordedAt}</p>
          <Source source={source} /><details><summary>Approved scope referenced by proposal</summary><ul>{record.approvedScope.map(scope => <li key={scope}><code>{scope}</code></li>)}</ul></details>
        </li>)}</ol>
      </>}
      <button className="button secondary" disabled={busy || !page.nextCursor} onClick={() => { if (page.nextCursor) void read(page.nextCursor); }}>Next supervisor history page</button>
    </>}
  </section>;
}
function Source({ source }: { source: SupervisorDecisionSource }) {
  return <details><summary>Original review source</summary><dl>
    <dt>Run / generation</dt><dd><code>{source.runId}</code> / {source.runGeneration}</dd>
    <dt>Action</dt><dd><code>{source.actionId}</code></dd>
    <dt>Context receipt</dt><dd><code>{source.contextReceiptCommandId}</code></dd>
    <dt>Admission</dt><dd><code>{source.admissionCommandId}</code></dd>
    <dt>Result</dt><dd><code>{source.resultCommandId}</code></dd>
  </dl></details>;
}
