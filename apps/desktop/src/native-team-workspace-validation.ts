import type {
  DependencyOverview, InboxRecipient, ProductionAssignment, ProductionPlanView,
  SupervisorDispatchView, SupervisorTurnView, TeamInboxRecipients,
  WorkerInputTurnView, WorkerTurnView,
} from "@codeswitchos/shared";
import { validateDependencyOverview } from "./dependency-inputs-validation";
import { sameSupervisorValue } from "./supervisor-dispatch-validation";
import { validateInputStopViews, validateWorkerInputTurns } from "./worker-input-validation";

const fail = () => { throw new Error("The selected team observation could not be verified."); };
function require(value: unknown): asserts value { if (!value) fail(); }
const uuid = (v: unknown) => typeof v === "string" && /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const count = (v: unknown, min = 0) => typeof v === "number" && Number.isSafeInteger(v) && v >= min;
const hash = (v: unknown) => typeof v === "string" && /^[a-f0-9]{64}$/.test(v);
const text = (v: unknown) => typeof v === "string" && !v.includes("\0");
const list = (v: unknown, max: number) => Array.isArray(v) && v.length <= max;
function bounded(value: unknown, bytes: number) {
  require(value !== null && typeof value === "object" && new TextEncoder().encode(JSON.stringify(value)).length <= bytes);
}
function assignments(value: ProductionAssignment[]) {
  require(list(value, 2) && value.length > 0 && new Set(value.map(a => a.id)).size === value.length
    && new Set(value.map(a => a.workerId)).size === value.length);
  for (const a of value) {
    require(uuid(a.id) && uuid(a.workerId) && count(a.generation, 1) && ["codex", "claude"].includes(a.provider)
      && text(a.title) && list(a.scope, 256) && a.scope.every(text)
      && list(a.deliverables, 256) && a.deliverables.every(text)
      && list(a.acceptanceChecks, 256) && a.acceptanceChecks.every(text)
      && list(a.dependsOn, 1) && a.dependsOn.every(id => id !== a.id && value.some(other => other.id === id)));
  }
  require(!value.some(a => a.dependsOn.some(id => value.find(b => b.id === id)?.dependsOn.includes(a.id))));
}

/** Validate fields displayed or used for joins. Rust alone authenticates records. */
export function validateWorkspacePlan(value: ProductionPlanView, projectId: string, previous?: ProductionPlanView | null) {
  // Team records allow 1 MiB; the selection duplicates objective and slot metadata.
  bounded(value, 2 * 1024 * 1024);
  require(value.projectId === projectId && uuid(projectId) && value.executionEligible === false && text(value.executionDetail));
  const s = value.selection, t = value.team;
  if (s === null) { require(t === null && !previous?.selection); return value; }
  require(s && [s.projectId, s.conversationId, s.teamId, s.supervisorId].every(uuid)
    && s.projectId === projectId && count(s.revision, 1) && hash(s.registrationDigest)
    && text(s.objective) && typeof s.redacted === "boolean" && ["codex", "claude"].includes(s.supervisorProvider)
    && list(s.slots, 2) && s.slots.length > 0 && s.slots.every(slot => uuid(slot.assignmentId) && uuid(slot.workerId))
    && new Set(s.slots.map(slot => slot.assignmentId)).size === s.slots.length
    && new Set(s.slots.map(slot => slot.workerId)).size === s.slots.length);
  if (previous?.selection) {
    require(s.revision >= previous.selection.revision);
    if (s.revision === previous.selection.revision) require(sameSupervisorValue(s, previous.selection));
  }
  // A durable reservation can exist before plan registration completes.
  if (t === null) return value;
  require(t.projectId === projectId && t.teamId === s.teamId && t.conversationId === s.conversationId
    && uuid(t.supervisorId) && count(t.supervisorGeneration, 1) && count(t.revision, 1)
    && count(t.objectiveRevision, 1) && count(t.draftRevision) && text(t.objective)
    && ["codex", "claude"].includes(t.supervisorProvider)
    && ["empty", "draft", "approved", "stopped"].includes(t.status));
  for (const p of [t.draft, t.approved]) if (p !== null) {
    require(p && count(p.revision, 1) && hash(p.contentHash)); assignments(p.assignments);
    require(p.assignments.every(a => s.slots.some(slot => slot.assignmentId === a.id && slot.workerId === a.workerId)));
  }
  require(t.status !== "approved" || t.approved !== null);
  const prior = previous?.team;
  if (prior?.teamId === t.teamId) {
    require(t.revision >= prior.revision);
    if (t.revision === prior.revision) require(sameSupervisorValue(t, prior));
  }
  return value;
}
export const workspaceScopeKey = (p: ProductionPlanView) => JSON.stringify([p.projectId, p.selection, p.team]);
export const workspaceAssignments = (p: ProductionPlanView) => p.team?.approved?.assignments ?? p.team?.draft?.assignments ?? [];
export const recipientKey = (r: InboxRecipient) => JSON.stringify([
  r.projectId, r.conversationId, r.teamId, r.approvedPlanRevision, r.approvedPlanHash,
  r.role, r.agentId, r.generation, r.assignmentId, r.parentAgentId, r.parentGeneration,
]);
export function validateWorkspaceRecipients(value: TeamInboxRecipients, plan: ProductionPlanView) {
  bounded(value, 16384);
  const t = plan.team, approved = t?.approved;
  require(t?.status === "approved" && approved && value.teamId === t.teamId && value.teamRevision === t.revision
    && list(value.recipients, 3) && value.recipients.length === approved.assignments.length + 1
    && new Set(value.recipients.map(r => r.agentId)).size === value.recipients.length);
  let supervisors = 0;
  for (const r of value.recipients) {
    require(r.projectId === plan.projectId && r.conversationId === t.conversationId && r.teamId === t.teamId
      && r.approvedPlanRevision === approved.revision && r.approvedPlanHash === approved.contentHash);
    if (r.role === "supervisor") {
      supervisors++;
      require(r.agentId === t.supervisorId && r.generation === t.supervisorGeneration
        && r.assignmentId === null && r.parentAgentId === null && r.parentGeneration === null);
    } else {
      const a = approved.assignments.find(a => a.id === r.assignmentId);
      require(r.role === "worker" && a && r.agentId === a.workerId && r.generation === a.generation
        && r.parentAgentId === t.supervisorId && r.parentGeneration === t.supervisorGeneration);
    }
  }
  require(supervisors === 1);
  return value;
}
export function workerMatchesPlan(v: WorkerTurnView, p: ProductionPlanView) {
  const t = p.team, approved = t?.approved;
  return t?.status === "approved" && approved && v.projectId === p.projectId && v.teamId === t.teamId
    && v.approvedPlanRevision === approved.revision && v.approvedPlanHash === approved.contentHash
    && approved.assignments.some(a => a.id === v.assignmentId && a.generation === v.assignmentGeneration);
}
const workerIdentity = (v: WorkerTurnView) => [v.dispatchId, v.projectId, v.teamId, v.assignmentId, v.assignmentGeneration,
  v.approvedPlanRevision, v.approvedPlanHash, v.runId, v.actionId, v.workspaceId];
export function validateWorkspaceWorkers(value: WorkerTurnView[], previous?: WorkerTurnView[] | null) {
  bounded(value, 32 * 1024 * 1024);
  validateInputStopViews(value);
  for (const v of value) {
    require([v.teamId, v.assignmentId, v.workspaceId].every(uuid) && count(v.assignmentGeneration, 1)
      && count(v.approvedPlanRevision, 1) && hash(v.approvedPlanHash)
      && ["waitingConfirmation", "confirming", "running", "stopping", "finished", "expired", "reconciliationRequired"].includes(v.phase));
    const prior = previous?.find(p => p.dispatchId === v.dispatchId);
    if (prior) require(v.revision >= prior.revision && sameSupervisorValue(workerIdentity(v), workerIdentity(prior)));
  }
  return value;
}
export function validateWorkspaceInputs(value: WorkerInputTurnView[], previous?: WorkerInputTurnView[] | null) {
  validateWorkerInputTurns(value);
  for (const v of value) {
    const p = previous?.find(p => p.dispatchId === v.dispatchId);
    if (p) require(v.revision >= p.revision && v.projectId === p.projectId && v.runId === p.runId && v.actionId === p.actionId);
  }
  return value;
}
export function inputMatchesWorker(input: WorkerInputTurnView, worker: WorkerTurnView) {
  return input.dispatchId === worker.dispatchId && input.projectId === worker.projectId
    && input.runId === worker.runId && input.actionId === worker.actionId;
}
export function supervisorRequestMatchesPlan(v: SupervisorDispatchView, p: ProductionPlanView) {
  const r = v.request, s = p.selection, t = p.team;
  return !!s && !!t && r.selection.expectedProjectId === p.projectId && r.selection.expectedTeamId === t.teamId
    && r.selection.expectedSelectionRevision === s.revision && r.expectedTeamRevision === t.revision;
}
export function supervisorTurnMatchesRequest(v: SupervisorTurnView, r: SupervisorDispatchView, p: ProductionPlanView) {
  return supervisorRequestMatchesPlan(r, p) && v.request.requestId === r.requestId
    && v.request.projectId === p.projectId && v.request.teamId === p.team?.teamId
    && v.request.supervisorId === p.team?.supervisorId && sameSupervisorValue(v.request.purpose, r.request.purpose);
}
export function validateWorkspaceDependencies(value: DependencyOverview, plan: ProductionPlanView, projectRevision: number, previous?: DependencyOverview | null) {
  const v = validateDependencyOverview(value, plan.projectId!, previous ?? undefined), t = plan.team, s = plan.selection;
  require(t?.status === "approved" && t.approved && s && v.projectRevision === projectRevision);
  for (const e of v.edges) {
    const scope = e.scope, producer = t.approved.assignments.find(a => a.id === scope.producerAssignmentId);
    const consumer = t.approved.assignments.find(a => a.id === scope.consumerAssignmentId);
    require(scope.selection.expectedTeamId === t.teamId && scope.selection.expectedSelectionRevision === s.revision
      && scope.expectedTeamRevision === t.revision && scope.approvedPlanRevision === t.approved.revision
      && scope.approvedPlanHash === t.approved.contentHash && producer && consumer
      && producer.generation === scope.producerAssignmentGeneration && consumer.generation === scope.consumerAssignmentGeneration
      && consumer.dependsOn.includes(producer.id) && e.producerTitle === producer.title && e.consumerTitle === consumer.title);
  }
  require(v.edges.length === t.approved.assignments.reduce((n, a) => n + a.dependsOn.length, 0));
  return v;
}
