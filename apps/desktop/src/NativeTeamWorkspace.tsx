import { useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import type { CoordinatorApi, InboxRecipient, ProductionAssignment, WorkerTurnView } from "@codeswitchos/shared";
import { unavailableInputReason } from "./worker-input-validation";
import { TeamContextPreview } from "./TeamContextPreview";
import { NativeTeamWorkspaceOwner, type WorkspaceReadLane, type WorkspaceLaneName } from "./native-team-workspace-owner";
import {
  inputMatchesWorker, recipientKey, supervisorRequestMatchesPlan, supervisorTurnMatchesRequest,
  workerMatchesPlan, workspaceAssignments,
} from "./native-team-workspace-validation";

export type TeamWorkspaceDestination = "plan" | "worker-turns" | "approvals" | "managed-workspaces";
export type TeamContextTarget = { recipient: InboxRecipient; teamRevision: number };
type Props = {
  api: CoordinatorApi;
  projectId: string | null;
  projectRevision: number;
  mode?: "workspace" | "context";
  target?: TeamContextTarget | null;
  onNavigate: (destination: TeamWorkspaceDestination) => void;
  onOpenContext: (target: TeamContextTarget) => void;
};
const phaseText: Record<WorkerTurnView["phase"], string> = {
  waitingConfirmation: "Awaiting your turn confirmation", confirming: "Confirmation being recorded", running: "Turn running",
  stopping: "Stop requested", finished: "Turn owner ended", expired: "Confirmation expired", reconciliationRequired: "Turn needs recovery",
};
const inputText = {
  awaitingUser: "awaiting User input", intentRecorded: "answer saved", queued: "answer queued",
  written: "answer write recorded", resolved: "request resolved", invalidated: "request invalidated", unknown: "outcome unknown",
};
const requestText = {
  eligibilityBlocked: "Runtime eligibility blocked", queued: "Request queued", preparing: "Input being prepared",
  retained: "Original request retained", reconciliationRequired: "Request needs recovery",
};
const supervisorText = {
  waitingConfirmation: "Awaiting your turn confirmation", confirming: "Confirmation being recorded", running: "Turn running",
  resultPending: "Result awaiting persistence", reconciliationRequired: "Turn needs recovery",
};
function ReadStatus<T>({ lane, label, refresh, disabled = false }: { lane: WorkspaceReadLane<T>; label: string; refresh: () => void; disabled?: boolean }) {
  return <div className="read-status fine-print">
    <p>{label}: {lane.error ? "unavailable; any retained observation is stale" : lane.value === null ? "not yet observed" : lane.stale ? "previous observation; refresh pending" : "observed"}.
      {lane.observedAt && <> Read at <time dateTime={lane.observedAt}>{lane.observedAt}</time>.</>}
      {lane.pendingCount > 0 && <> {lane.pendingCount} read{lane.pendingCount > 1 ? "s" : ""} awaiting a reply.</>}
    </p>
    <button className="button secondary" disabled={disabled || !lane.available} onClick={refresh}>
      {lane.pendingCount > 0 ? `Retry ${label.toLowerCase()}` : `Refresh ${label.toLowerCase()}`}
    </button>
  </div>;
}

export function NativeTeamWorkspace(props: Props) {
  // A changed API/project/revision discards page cursors and fences old promises.
  const owner = useMemo(() => new NativeTeamWorkspaceOwner(props.api, props.projectId ?? "", props.projectRevision), [props.api, props.projectId, props.projectRevision]);
  useSyncExternalStore(owner.subscribe, owner.snapshot);
  useEffect(() => { owner.activate(); if (props.projectId) owner.refresh(); return () => owner.dispose(); }, [owner, props.projectId]);
  return <NativeTeamWorkspaceView key={`${props.projectId}:${props.projectRevision}`} {...props} owner={owner} />;
}
function NativeTeamWorkspaceView({ api, projectId, mode = "workspace", target, onNavigate, onOpenContext, owner }: Props & { owner: NativeTeamWorkspaceOwner }) {
  const [choice, setChoice] = useState<InboxRecipient | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  useEffect(() => { if (mode === "context" && target) heading.current?.focus(); }, [mode, target]);
  const plan = owner.plan.value, team = plan?.team, selection = plan?.selection;
  const assignments = plan ? workspaceAssignments(plan) : [];
  const usable = !!plan && !owner.plan.error && !owner.plan.stale;
  const recipients = owner.recipients.value?.recipients ?? [];
  const exactTarget = target && team && target.teamRevision === team.revision
    ? recipients.find(r => recipientKey(r) === recipientKey(target.recipient)) : null;
  const selected = target ? exactTarget : choice && recipients.find(r => recipientKey(r) === recipientKey(choice));
  const contextUsable = usable && !owner.recipients.stale && !owner.recipients.error && selected;
  const workers = plan ? (owner.workers.value ?? []).filter(v => workerMatchesPlan(v, plan)) : [];
  const supervisorRequests = plan ? (owner.supervisorRequests.value ?? []).filter(r => supervisorRequestMatchesPlan(r, plan)) : [];
  const refreshLane = (name: WorkspaceLaneName) => () => owner.refreshLane(name);
  const contextButton = (agentId: string) => {
    const recipient = recipients.find(r => r.agentId === agentId);
    return <button className="button secondary" disabled={!usable || owner.recipients.stale || owner.recipients.error || !recipient}
      onClick={() => { if (recipient && team) onOpenContext({ recipient, teamRevision: team.revision }); }}
      aria-label={`Inspect shared context for ${agentId}`}>Inspect shared context</button>;
  };
  if (api.transport !== "native") return <p>Native team observations require the desktop app.</p>;
  return <section className="production-plan-content native-workspace" aria-label={mode === "context" ? "Selected conversation context" : "Selected conversation workspace"}>
    <header className="workspace-section-heading">
      <div>
        <h2 ref={heading} tabIndex={-1}>{mode === "context" ? "Production shared context" : "Selected conversation team"}</h2>
        <p>{mode === "context" ? "Review the project updates available to a selected agent." : "Inspect saved assignments and the activity observed for this conversation."}</p>
      </div>
    </header>
    <p className="fine-print">Reads may occur at different times; they do not start work or grant permission.</p>
    {!projectId ? <p>Register or open a local project to inspect its team.</p> : <>
      <ReadStatus lane={owner.plan} label="Selected plan" refresh={() => owner.refresh()} />
      {!selection && !owner.plan.stale && <p>No conversation is selected for this project. Create or select one in Plan review.</p>}
      {selection && <details className="record-details">
        <summary>Selected conversation identity</summary>
        <dl>
          <div><dt>Conversation</dt><dd><code>{selection.conversationId}</code></dd></div>
          <div><dt>Selection revision</dt><dd>{selection.revision}</dd></div>
        </dl>
      </details>}
      {selection && !team && <p>The conversation reservation is saved; team registration is incomplete. Use Plan review to recover it.</p>}
      <button className="button secondary" onClick={() => onNavigate("plan")}>Open plan and supervisor requests</button>
      {team && plan && <>
        <div className="workspace-objective">
          <span className="mini-label">CONVERSATION OBJECTIVE</span>
          <h3>{team.objective}</h3>
          <p>Saved plan: <strong>{team.status}</strong>. Approval applies to assignment metadata; observed completion and validation remain separate.</p>
        </div>
        {!usable && <p role="status">Showing the previously read team. Refresh the selected plan before opening its context.</p>}
        {team.status === "approved" && <ReadStatus lane={owner.recipients} label="Recipient identities" refresh={refreshLane("recipients")} disabled={!plan} />}
        {mode === "context" ? <>
          {target && !exactTarget && <p role="status">The original recipient is not verified for this selected conversation and plan. Return to Workspace and choose a current recipient.</p>}
          {!target && <label className="workspace-recipient-field">Production context recipient<select value={selected?.agentId ?? ""} disabled={!usable || owner.recipients.stale || owner.recipients.error}
            onChange={event => setChoice(recipients.find(r => r.agentId === event.target.value) ?? null)}>
            <option value="">Choose an exact recipient</option>
            {recipients.map(r => <option key={r.agentId} value={r.agentId}>{r.role === "supervisor" ? "Supervisor" : assignments.find(a => a.id === r.assignmentId)?.title ?? "Worker"} · {r.agentId}</option>)}
          </select></label>}
          {contextUsable && <>
            <p>Acknowledgment records delivery, never understanding.</p>
            <details className="record-details">
              <summary>Selected recipient identity</summary>
              <dl>
                <div><dt>Recipient</dt><dd><code>{contextUsable.agentId}</code></dd></div>
                <div><dt>Generation</dt><dd>{contextUsable.generation}</dd></div>
              </dl>
            </details>
            <TeamContextPreview key={recipientKey(contextUsable)} api={api} selected={contextUsable} teamRevision={team.revision} />
          </>}
          {team.status !== "approved" && <p>Current recipient evidence is available after a saved plan is approved. Historical records do not create current recipients.</p>}
        </> : <>
          <section className="workspace-roster" aria-label="Native agent roster">
            <div className="workspace-read-statuses">
              <ReadStatus lane={owner.supervisorRequests} label="Supervisor requests" refresh={refreshLane("supervisorRequests")} disabled={!plan} />
              <ReadStatus lane={owner.supervisorTurns} label="Supervisor turns" refresh={refreshLane("supervisorTurns")} disabled={!plan} />
              <ReadStatus lane={owner.workers} label="Worker activity" refresh={refreshLane("workers")} disabled={!plan} />
              <ReadStatus lane={owner.inputs} label="Worker questions" refresh={refreshLane("inputs")} disabled={!plan} />
            </div>
            <div className="workspace-agent-list">
              <article className="saved-binding workspace-agent">
                <h4>Supervisor · {team.supervisorProvider}</h4>
                <p>Declared objective: {team.objective}</p>
                <details className="record-details"><summary>Supervisor identity</summary><p>Agent <code>{team.supervisorId}</code> · generation {team.supervisorGeneration}.</p></details>
                {!supervisorRequests.length && <p>No original supervisor request matching this exact selection and team revision was observed. This does not establish that earlier work ended.</p>}
                {supervisorRequests.map(request => {
                  const turn = owner.supervisorTurns.value?.find(turn => supervisorTurnMatchesRequest(turn, request, plan));
                  return <p key={request.requestId}>Observed: {requestText[request.phase]}{turn ? ` · ${supervisorText[turn.phase]}` : " · matching turn status unavailable"}.
                    {request.stopRequested || turn?.stopRequested ? " Stop was requested; stopped effects are not proven." : ""}
                    <br />Original request <code>{request.requestId}</code>.</p>;
                })}
                {contextButton(team.supervisorId)}
              </article>
              {assignments.map(a => <article className="saved-binding workspace-agent" key={`${a.id}:${a.generation}`} aria-label={`Worker ${a.title}`}>
                <h4>{a.title} · {a.provider}</h4>
                <p>Declared assignment · {team.status === "approved" ? "approved plan" : "saved plan metadata"}.</p>
                <details className="record-details"><summary>Worker identity</summary><p>Agent <code>{a.workerId}</code> · generation {a.generation}.</p></details>
                <p>Declared scope: {a.scope.join(", ") || "none recorded"}.</p>
                <p>Declared dependencies: {a.dependsOn.map(id => assignments.find(other => other.id === id)?.title ?? id).join(", ") || "none"}.</p>
                <WorkerObservations assignment={a} workers={workers} owner={owner} />
                {contextButton(a.workerId)}
              </article>)}
            </div>
            {!assignments.length && <p>No saved worker assignments are available yet.</p>}
          </section>
          <p>Native children and unrecorded activity are unknown. An ended turn owner does not prove successful work, stopped effects, or a released writer.</p>
          <div className="workspace-action-links">
            <button className="button secondary" onClick={() => onNavigate("worker-turns")}>Open worker turns and recovery</button>
            <button className="button secondary" onClick={() => onNavigate("approvals")}>Open tool requests and worker questions</button>
          </div>
          {team.status === "approved" && <section className="workspace-dependencies" aria-label="Dependency observations">
            <header className="workspace-section-heading"><h3>Dependency inputs</h3></header>
            <ReadStatus lane={owner.dependencies} label="Dependency inputs" refresh={refreshLane("dependencies")} disabled={!plan} />
            {owner.dependencies.value?.edges.length === 0 && <p>The sampled approved plan has no assignment dependencies.</p>}
            {owner.dependencies.value?.edges.map(edge => <article key={`${edge.scope.producerAssignmentId}:${edge.scope.consumerAssignmentId}`}>
              <h4>{edge.producerTitle} → {edge.consumerTitle}</h4>
              <p>Selected output: {edge.status.receipt ? `${edge.status.receipt.record.state}, version ${edge.status.receipt.record.selection.artifact.revision}` : "none recorded"}.
                {edge.status.receipt && !edge.status.selectedInputCurrent && " The selected input was not current at this read."}</p>
              {edge.status.receipt && <p>Selected snapshot <code>{edge.status.receipt.record.selection.artifact.snapshotId}</code>.</p>}
              <p>Recorded consumption: {edge.consumption ? edge.consumption.phase : "none observed"}.
                {edge.consumption?.actualSnapshotId && <> Consumed snapshot <code>{edge.consumption.actualSnapshotId}</code>.</>}</p>
              <p>Choosing an output does not install it. A newer selection does not update an existing worker repository.</p>
            </article>)}
            <button className="button secondary" onClick={() => onNavigate("managed-workspaces")}>Open dependency input controls</button>
          </section>}
          <p>Declared reports describe intent. Observations record what a source reported or the core saw. Validation requires its own evidence; a turn ending or command exiting zero does not validate the assignment.</p>
        </>}
      </>}
    </>}
  </section>;
}
function WorkerObservations({ assignment, workers, owner }: { assignment: ProductionAssignment; workers: WorkerTurnView[]; owner: NativeTeamWorkspaceOwner }) {
  const matching = workers.filter(v => v.assignmentId === assignment.id && v.assignmentGeneration === assignment.generation);
  return <>
    {!matching.length && <p>No matching worker turn was observed in this sample. Activity is unknown, not finished.</p>}
    {matching.map(worker => <div key={worker.dispatchId}>
      <p>Observed: {phaseText[worker.phase]}{!worker.live ? " · live owner unavailable" : ""}. Dispatch <code>{worker.dispatchId}</code>.</p>
      {(owner.inputs.value ?? []).filter(input => inputMatchesWorker(input, worker)).map(input => <div key={input.dispatchId}>
        {input.requests.map(request => <p key={request.inputId}>Observed worker question: {inputText[request.phase]}.
          {unavailableInputReason(request) ? " Question content is unavailable or unsupported; do not submit an answer here." : request.answerAvailable ? " Review the original question in Tool requests." : " No answer is currently available from this observation."}
          {" "}Request <code>{request.inputId}</code>.</p>)}
      </div>)}
    </div>)}
  </>;
}
