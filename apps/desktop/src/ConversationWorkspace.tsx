import { useEffect, useMemo, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import { ArrowUp, ArrowUpRight, Bot, Check, ChevronDown, ChevronRight, Circle, Folder, GitBranch, MessageSquare, Network, Plus, RefreshCw, Square, Users, X } from "lucide-react";
import type { AppSnapshot, CoordinatorApi, EvidenceEvent, Provider, WorkerTurnView } from "@codeswitchos/shared";
import type { TeamContextTarget } from "./NativeTeamWorkspace";
import { NativeTeamWorkspaceOwner } from "./native-team-workspace-owner";
import { supervisorRequestMatchesPlan, supervisorTurnMatchesRequest, workerMatchesPlan, workspaceAssignments } from "./native-team-workspace-validation";
import "./ConversationWorkspace.css";

export type ConversationDraft = { objective: string; supervisor: Provider };
type Destination = "workspace" | "projects" | "plan" | "context" | "connections" | "worker-turns" | "approvals" | "project-diff" | "usage";
type Props = {
  api: CoordinatorApi;
  snapshot: AppSnapshot;
  busy: boolean;
  active?: boolean;
  newChat?: boolean;
  onReturnToConversation?: () => void;
  onAction: (operation: () => Promise<AppSnapshot>) => Promise<void>;
  onNavigate: (destination: Destination) => void;
  onOpenContext: (target: TeamContextTarget) => void;
  onOpenAgents?: () => void;
  onRefresh?: () => void;
  onDraftPlan?: (draft: ConversationDraft) => void;
};
const providerLabel = (provider: Provider) => provider === "claude" ? "Claude Code" : "Codex";
const workerPhase: Record<WorkerTurnView["phase"], string> = {
  waitingConfirmation: "Awaiting confirmation", confirming: "Recording confirmation", running: "Running",
  stopping: "Stop requested", finished: "Turn ended", expired: "Confirmation expired", reconciliationRequired: "Needs recovery",
};
const supervisorPhase = {
  waitingConfirmation: "Awaiting confirmation", confirming: "Recording confirmation", running: "Running",
  resultPending: "Saving result", reconciliationRequired: "Needs recovery",
};
const requestPhase = {
  eligibilityBlocked: "Execution unavailable", queued: "Request queued", preparing: "Preparing input",
  retained: "Request retained", reconciliationRequired: "Needs recovery",
};
const suggestions = [
  { title: "Build a feature", text: "Build a login flow with a backend API and frontend. Split the work between two agents and keep their API contract in sync." },
  { title: "Understand this project", text: "Explain this project's architecture and identify the next useful improvements." },
  { title: "Fix an issue", text: "Investigate an issue, propose a fix, and have another agent review the change and tests." },
];

/** Conversation presentation only. Native authority remains in the existing plan/turn owners. */
export function ConversationWorkspace({ api, snapshot, busy, active = true, newChat = false, onReturnToConversation, onAction, onNavigate, onOpenContext, onOpenAgents, onRefresh, onDraftPlan }: Props) {
  const native = api.transport === "native";
  const projectId = snapshot.project?.id ?? "";
  const owner = useMemo(() => new NativeTeamWorkspaceOwner(api, projectId, snapshot.revision), [api, projectId, snapshot.revision]);
  useSyncExternalStore(owner.subscribe, owner.snapshot, owner.snapshot);
  useEffect(() => {
    owner.activate();
    if (active && native && projectId) owner.refresh();
    return () => owner.dispose();
  }, [owner, native, projectId, active]);
  const [draft, setDraft] = useState("");
  const [supervisor, setSupervisor] = useState<Provider>("claude");
  const [pair, setPair] = useState("claude,codex");
  const [localError, setLocalError] = useState<string | null>(null);
  const [inspectorOpen, setInspectorOpen] = useState(false);
  const input = useRef<HTMLTextAreaElement>(null);
  const form = useRef<HTMLFormElement>(null);
  const sending = useRef(false);
  const submitted = useRef<{ objective: string; revision: number; previousTeam: string | null } | null>(null);
  const [sendingState, setSendingState] = useState(false);
  const plan = native ? owner.plan.value : null;
  const nativeTeam = plan?.team;
  const selection = plan?.selection;
  const draftScope = useRef<{ api: CoordinatorApi; conversation: string | null } | null>(null);
  const planUsable = !!plan && !owner.plan.stale && !owner.plan.error;
  useEffect(() => {
    if (!native || !planUsable) return;
    const conversation = selection?.conversationId ?? null;
    if (draftScope.current && (draftScope.current.api !== api || draftScope.current.conversation !== conversation)) setDraft("");
    draftScope.current = { api, conversation };
  }, [api, native, planUsable, selection?.conversationId]);
  const demoTeam = native ? null : snapshot.team;
  useEffect(() => {
    const request = submitted.current;
    if (!native && request && demoTeam && demoTeam.id !== request.previousTeam
      && demoTeam.objective === request.objective && snapshot.revision > request.revision) {
      setDraft("");
      submitted.current = null;
    }
  }, [native, demoTeam, snapshot.revision]);
  const objective = newChat ? null : native ? nativeTeam?.objective ?? selection?.objective : demoTeam?.objective;
  const teamId = native ? nativeTeam?.teamId : demoTeam?.id;
  const conversationId = native ? nativeTeam?.conversationId : demoTeam ? `simulation:${demoTeam.id}` : null;
  const events = snapshot.events.filter(event => teamId && conversationId && event.teamId === teamId
    && event.conversationId === conversationId && event.simulation === !native).sort((a, b) => a.sequence - b.sequence);
  const currentEvents = new Set(events.map(event => event.id));
  const deliveries = native ? [] : snapshot.deliveries.filter(delivery => currentEvents.has(delivery.sourceEventId));
  const assignments = plan ? workspaceAssignments(plan) : [];
  const workers = plan ? (owner.workers.value ?? []).filter(worker => workerMatchesPlan(worker, plan)) : [];
  const requests = plan ? (owner.supervisorRequests.value ?? []).filter(request => supervisorRequestMatchesPlan(request, plan)) : [];
  const recipientsReady = planUsable && !owner.recipients.stale && !owner.recipients.error;
  const recipientFor = (agentId: string) => recipientsReady ? owner.recipients.value?.recipients.find(recipient => recipient.agentId === agentId) : undefined;
  const composeAllowed = native ? planUsable && !!onDraftPlan
    : !demoTeam || demoTeam.status === "stopped" || demoTeam.status === "completed";
  const disabled = busy || sendingState || !composeAllowed;
  const draftStatus = native
    ? owner.plan.error ? "The selected conversation could not be read. Refresh to continue."
      : !planUsable ? "Reading your saved conversation…"
        : selection ? "New task draft · Review before saving a separate conversation. This is not a message to the current team."
          : "Draft only · Review it before saving. Live agent execution is not available yet."
    : newChat && !composeAllowed ? "Finish or discard the current preview before creating another."
      : composeAllowed ? "Preview · Fixed example assignments, no model calls or repository changes."
      : demoTeam?.status === "draft" ? "Review and confirm the plan above. Follow-up messages are not supported in this preview."
        : "Use the preview controls above. Follow-up messages are not supported in this preview.";

  const submit = async (event: FormEvent<HTMLFormElement>) => {
    event.preventDefault();
    const objective = draft.trim();
    if (disabled || sending.current || !objective) return;
    setLocalError(null);
    if (native) {
      onDraftPlan?.({ objective, supervisor });
      return;
    }
    sending.current = true;
    submitted.current = { objective, revision: snapshot.revision, previousTeam: demoTeam?.id ?? null };
    setSendingState(true);
    try {
      await onAction(() => api.proposeDemoPlan({ objective, supervisorProvider: supervisor,
        workerProviders: pair.split(",") as [Provider, Provider] }, snapshot.revision));
      // Clear only after a matching committed snapshot arrives; failures retain the prompt.
    } catch (error) {
      setLocalError(error instanceof Error ? error.message : "The preview request could not complete.");
    } finally { sending.current = false; setSendingState(false); }
  };
  const contextControl = (agentId: string, name: string) => {
    const recipient = recipientFor(agentId);
    return <button className="cw-text-button" disabled={!recipient || !nativeTeam}
      aria-label={`Inspect shared context for ${agentId}`} onClick={() => {
        if (recipient && nativeTeam) onOpenContext({ recipient, teamRevision: nativeTeam.revision });
      }}>Inspect {name.toLowerCase()} context <ChevronRight size={13} aria-hidden /></button>;
  };

  return <section className={`conversation-workspace ${inspectorOpen ? "cw-inspector-open" : "cw-inspector-closed"}`} aria-label="Project conversation">
    <div className="cw-conversation">
      <header className="cw-heading">
        <div><span className="cw-eyebrow">{snapshot.project?.name}</span><h2>{objective ? "Conversation" : "New task"}</h2></div>
        <div className="cw-heading-actions">
          {!onOpenAgents && <button className="cw-text-button" aria-label="Agent and context panel" aria-expanded={inspectorOpen}
            aria-controls="conversation-inspector" onClick={() => setInspectorOpen(value => !value)}><Users size={15} aria-hidden />Team</button>}
          <span className={`cw-mode ${native ? "" : "cw-mode-preview"}`}>{native ? "Local workspace" : "Preview"}</span>
          {native && <button className="cw-icon-button" aria-label="Refresh conversation" disabled={!owner.plan.available}
            onClick={() => { owner.refresh(); onRefresh?.(); }}><RefreshCw size={15} aria-hidden /></button>}
        </div>
      </header>
      <div className={`cw-transcript ${objective ? "" : "cw-transcript-empty"}`} aria-label="Conversation history">
        {!objective ? <div className="cw-welcome">
          <span className="cw-welcome-icon"><MessageSquare size={25} strokeWidth={1.6} aria-hidden /></span>
          <h3>What should we work on in <button className="cw-project-title" onClick={() => onNavigate("projects")}>{snapshot.project?.name}</button>?</h3>
          <p>Build, fix, or explore your project.</p>
          <div className="cw-suggestions">{suggestions.map(suggestion => <button type="button" key={suggestion.title}
            disabled={disabled} onClick={() => { setDraft(suggestion.text); input.current?.focus(); }}>
            <span>{suggestion.title}</span><ArrowUpRight size={14} aria-hidden />
          </button>)}</div>
          {native && owner.plan.error && <p className="cw-read-error" role="alert">Saved conversation unavailable. Refresh the conversation to try again.</p>}
        </div> : <>
          <article className="cw-user-message" aria-label="Saved task objective"><span className="cw-message-author">You <span>Saved objective</span></span><p>{objective}</p></article>
          {native && <div className="cw-system-note" role="status"><Circle size={13} aria-hidden /><p>
            {owner.plan.error || owner.plan.stale ? "Showing a previous observation. Refresh before continuing."
              : nativeTeam ? `Plan ${nativeTeam.status}. Live agent execution is not available in this build.`
                : "Your conversation was saved. Finish team registration in Plan review."}
          </p></div>}
          {demoTeam?.status === "draft" && <section className="cw-plan" aria-label="Preview assignment plan">
            <div className="cw-plan-heading"><Bot size={20} aria-hidden /><div><span className="cw-eyebrow">COORDINATOR · PREVIEW</span><h3>Review the assignment plan</h3></div></div>
            <p className="cw-supporting">These fixed example assignments demonstrate the workflow. No model analyzed your message.</p>
            <ol>{demoTeam.plan.assignments.map((assignment, index) => <li key={assignment.id}>
              <span className="cw-assignment-number">{index + 1}</span><div><h4>{assignment.title}</h4>
                <p>{demoTeam.workers.find(worker => worker.id === assignment.workerId)?.name ?? "Worker"}
                  {assignment.dependsOn.length > 0 && " · waits for the service contract"}</p>
                <details><summary>Scope and acceptance checks</summary><h5>Scope</h5><ul>{assignment.scope.map(item => <li key={item}>{item}</li>)}</ul>
                  <h5>Acceptance checks</h5><ul>{assignment.acceptanceChecks.map(item => <li key={item}>{item}</li>)}</ul></details>
              </div></li>)}</ol>
            <div className="cw-inline-actions"><button className="cw-button cw-button-primary" disabled={busy}
              onClick={() => void onAction(() => api.confirmPlan(snapshot.revision))}><Check size={15} aria-hidden />Confirm plan &amp; start simulation</button>
              <button className="cw-button cw-button-quiet" disabled={busy}
                onClick={() => void onAction(() => api.stopTeam(snapshot.revision))}>Discard draft</button></div>
          </section>}
          {events.length > 0 && <div className="cw-event-list" aria-label={native ? "Recorded conversation activity" : "Simulated conversation activity"}>
            {events.map(event => <ConversationEvent key={event.id} event={event} />)}
          </div>}
          {native && !events.length && <div className="cw-empty-reply"><Bot size={21} aria-hidden /><div><strong>No supervisor response recorded</strong>
            <p>Your objective is saved. The plan and agent controls remain available below.</p></div></div>}
          {native && <div className="cw-inline-actions"><button className="cw-button" onClick={() => onNavigate("plan")}>Open saved plan <ArrowUpRight size={14} aria-hidden /></button>
            <button className="cw-button cw-button-quiet" onClick={() => onNavigate("worker-turns")}>Agent controls</button></div>}
          {demoTeam?.plan.status === "approved" && <div className="cw-preview-controls" aria-label="Simulation controls">
            <div><strong>Simulation {demoTeam.status}</strong><span>Advance one recorded example step at a time.</span></div>
            <div className="cw-inline-actions"><button className="cw-button" disabled={busy || demoTeam.status !== "running"}
              onClick={() => void onAction(() => api.advanceSimulation(snapshot.revision))}>Advance simulation <ChevronRight size={14} aria-hidden /></button>
              <button className="cw-button cw-button-quiet" disabled={busy || ["stopped", "completed"].includes(demoTeam.status)}
                onClick={() => void onAction(() => api.stopTeam(snapshot.revision))}><Square size={12} aria-hidden />Stop all</button>
              <button className="cw-button cw-button-quiet" disabled={busy || !["running", "paused"].includes(demoTeam.status)}
                onClick={() => void onAction(() => api.restartSupervisor(snapshot.revision))}><RefreshCw size={12} aria-hidden />Recover supervisor</button></div>
          </div>}
        </>}
      </div>
      <div className="cw-composer-wrap">
        {localError && <p className="cw-read-error" role="alert">{localError}</p>}
        <div className="cw-project-strip">
          <button type="button" className="cw-composer-project" aria-label="Choose project" title={snapshot.project?.rootPath}
            onClick={() => onNavigate("projects")}><Folder size={15} aria-hidden /><span>{snapshot.project?.name ?? "Choose project"}</span><ChevronDown size={13} aria-hidden /></button>
          <span className="cw-location">Local</span>
        </div>
        <form ref={form} className="cw-composer" onSubmit={event => void submit(event)} aria-label="Task composer">
          <label className="cw-sr-only" htmlFor="conversation-objective">{native ? "Task draft" : "Message your supervisor"}</label>
          <textarea ref={input} id="conversation-objective" value={draft} disabled={disabled} maxLength={16384}
            onChange={event => setDraft(event.target.value)} rows={3} placeholder={composeAllowed ? native && selection ? "Draft a new task for a separate conversation…" : "Describe a task, ask a question, or plan a change…" : "Continue with the task controls above"}
            aria-describedby="conversation-composer-status" onKeyDown={event => {
              if (event.key === "Enter" && (event.metaKey || event.ctrlKey) && !event.nativeEvent.isComposing && event.keyCode !== 229) {
                event.preventDefault(); if (!disabled && draft.trim()) form.current?.requestSubmit();
              }
            }} />
          <div className="cw-composer-toolbar"><div className="cw-composer-options">
            <label><Bot size={14} aria-hidden /><span className="cw-sr-only">Supervisor</span><select value={supervisor} disabled={disabled}
              onChange={event => setSupervisor(event.target.value as Provider)}><option value="claude">Claude Code</option><option value="codex">Codex</option></select></label>
            {!native && <label><Users size={14} aria-hidden /><span className="cw-sr-only">Worker pair</span><select value={pair} disabled={disabled} onChange={event => setPair(event.target.value)}>
              <option value="claude,codex">Claude + Codex</option><option value="claude,claude">2 × Claude</option><option value="codex,codex">2 × Codex</option>
            </select></label>}
            {native && <span className="cw-draft-label">Unsent draft</span>}
          </div><button type="submit" className="cw-send" disabled={disabled || !draft.trim()} aria-label={native ? "Review draft" : "Draft simulated plan"}
            title={native ? "Review draft (⌘/Ctrl + Enter)" : "Draft simulated plan (⌘/Ctrl + Enter)"}><span>{native ? "Review draft" : "Preview"}</span><ArrowUp size={16} aria-hidden /></button></div>
        </form>
        <p id="conversation-composer-status" className="cw-composer-status">{draftStatus}</p>
        {newChat && !native && !composeAllowed && <div className="cw-return-current"><button className="cw-text-button" onClick={onReturnToConversation}>Return to current preview</button></div>}
      </div>
    </div>
    <aside id="conversation-inspector" className="cw-rail" hidden={!inspectorOpen} aria-label="Agent team and shared context">
      <button className="cw-icon-button cw-close-inspector" aria-label="Close agent panel" onClick={() => setInspectorOpen(false)}><X size={15} aria-hidden /></button>
      {newChat ? <section className="cw-rail-section"><div className="cw-rail-heading"><h3><Users size={15} aria-hidden />New conversation</h3></div>
        <p className="cw-context-note">No agents are assigned to this draft. Saved conversations keep their own team and shared context.</p>
      </section> : <>
      <section className="cw-rail-section"><div className="cw-rail-heading"><h3><Users size={15} aria-hidden />Your team</h3>
        <button className="cw-icon-button" aria-label="Open team details" onClick={() => onNavigate("workspace")}><ArrowUpRight size={14} aria-hidden /></button></div>
        {native ? <>
          <div className="cw-agent"><span className="cw-agent-avatar"><Bot size={18} aria-hidden /></span><div><strong>Supervisor</strong>
            <span>{providerLabel(nativeTeam?.supervisorProvider ?? selection?.supervisorProvider ?? supervisor)}</span>
            <p>{!nativeTeam ? "Not started" : !planUsable || owner.supervisorRequests.stale || owner.supervisorRequests.error ? "Activity unavailable"
              : !requests.length ? "No matching request observed" : `${requests.length} recorded request${requests.length === 1 ? "" : "s"}`}</p>
            {nativeTeam && contextControl(nativeTeam.supervisorId, "Supervisor")}
          </div></div>
          {planUsable && !owner.supervisorRequests.stale && !owner.supervisorRequests.error && requests.map(request => {
            const turn = !owner.supervisorTurns.stale && !owner.supervisorTurns.error && plan
              ? owner.supervisorTurns.value?.find(turn => supervisorTurnMatchesRequest(turn, request, plan)) : null;
            return <p className="cw-observation" key={request.requestId}>{requestPhase[request.phase]}{turn ? ` · ${supervisorPhase[turn.phase]}` : " · turn status unavailable"}
              {(request.stopRequested || turn?.stopRequested) && " · Stop requested"}</p>;
          })}
          {assignments.map((assignment, index) => {
            const matching = workers.filter(worker => worker.assignmentId === assignment.id && worker.assignmentGeneration === assignment.generation);
            return <div className="cw-agent" key={assignment.id}><span className="cw-agent-avatar cw-worker-avatar">{index + 1}</span><div><strong>{assignment.title}</strong><span>{providerLabel(assignment.provider)}</span>
              <p>{!planUsable || owner.workers.stale || owner.workers.error ? "Activity unavailable" : !matching.length ? "No matching turn observed" : matching.map(worker => workerPhase[worker.phase]).join(" · ")}</p>
              {contextControl(assignment.workerId, "Worker")}</div></div>;
          })}
          {!assignments.length && <p className="cw-context-note">No delegated assignments are saved for this conversation.</p>}
        </> : demoTeam ? [demoTeam.supervisor, ...demoTeam.workers].map(agent => <div className="cw-agent" key={agent.id}>
          <span className={`cw-agent-avatar ${agent.role === "worker" ? "cw-worker-avatar" : ""}`}><Bot size={17} aria-hidden /></span><div><strong>{agent.name}</strong><span>{providerLabel(agent.provider)} · {agent.status}</span><p>{agent.currentTask}</p>
            <small>Context through event {agent.contextWatermark}</small></div>
        </div>) : <><div className="cw-agent"><span className="cw-agent-avatar"><Bot size={18} aria-hidden /></span><div><strong>Supervisor</strong><span>{providerLabel(supervisor)}</span><p>Coordinates your team</p></div></div>
          <p className="cw-context-note">No agents are active. The preview uses example assignments after you review a draft.</p></>}
      </section>
      <section className="cw-rail-section"><div className="cw-rail-heading"><h3><Network size={15} aria-hidden />Shared context</h3></div>
        {deliveries.length ? <div className="cw-deliveries">{deliveries.slice(-4).map(delivery => <article key={delivery.id}>
          <span className="cw-delivery-status">{delivery.status}</span><p>{delivery.summary}</p>
          <small>{demoTeam?.workers.find(agent => agent.id === delivery.sourceAgentId)?.name ?? "Supervisor"} → {delivery.targetAgentId === demoTeam?.supervisor.id ? "Supervisor" : demoTeam?.workers.find(agent => agent.id === delivery.targetAgentId)?.name ?? "Worker"}</small>
        </article>)}</div> : <div className="cw-context-empty"><Network size={22} strokeWidth={1.4} aria-hidden /><p>{native ? "Inspect an agent's saved context to see the updates prepared for it." : "Peer updates will appear here as the preview progresses."}</p></div>}
        <button className="cw-text-button" onClick={() => onNavigate("context")}>Open shared context <ChevronRight size={13} aria-hidden /></button>
        <p className="cw-context-note">Queued, included, and acknowledged are separate states. Delivery does not prove understanding.</p>
      </section>
      <section className="cw-rail-section cw-rail-links"><button className="cw-text-button" onClick={() => onNavigate("project-diff")}><GitBranch size={14} aria-hidden />Review changes<ChevronRight size={13} aria-hidden /></button>
        <button className="cw-text-button" onClick={() => onNavigate("plan")}><Plus size={14} aria-hidden />{native ? "Plans and conversations" : "Production plan details"}<ChevronRight size={13} aria-hidden /></button>
      </section>
      </>}
    </aside>
  </section>;
}

function ConversationEvent({ event }: { event: EvidenceEvent }) {
  return <article className={`cw-event cw-event-${event.kind}`}><span className="cw-event-marker"><Bot size={15} aria-hidden /></span><div>
    <div className="cw-event-meta"><strong>{event.actorName}</strong><span>{event.simulation ? "Simulated activity" : "Recorded activity"}</span>
      <time dateTime={event.timestamp}>{new Date(event.timestamp).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</time></div>
    <h4>{event.title}</h4><p>{event.detail}</p>
  </div></article>;
}
