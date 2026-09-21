import type {
  CoordinatorApi, DependencyOverview, ProductionPlanView, SupervisorDispatchView,
  SupervisorTurnView, TeamInboxRecipients, WorkerInputTurnView, WorkerTurnView,
} from "@codeswitchos/shared";
import { validateSupervisorRequests, validateSupervisorTurns } from "./supervisor-dispatch-validation";
import {
  validateWorkspaceDependencies, validateWorkspaceInputs, validateWorkspacePlan,
  validateWorkspaceRecipients, validateWorkspaceWorkers, workspaceScopeKey,
} from "./native-team-workspace-validation";

export type WorkspaceApi = Pick<CoordinatorApi, "transport" | "getProductionPlan" | "getTeamInboxRecipients"
  | "getWorkerTurns" | "getWorkerInputRequests" | "getSupervisorRequests" | "getSupervisorTurns" | "getDependencyInputs">;
export type WorkspaceLaneName = "recipients" | "workers" | "inputs" | "supervisorRequests" | "supervisorTurns" | "dependencies";

/** At most two actual promises per lane. A late old reply cannot replace a newer sample. */
export class WorkspaceReadLane<T> {
  value: T | null = null;
  observedAt: string | null = null;
  error = false;
  stale = true;
  private issued = 0;
  private accepted = 0;
  private epoch = 0;
  private pending = new Set<number>();
  constructor(private notify: () => void) {}
  get pendingCount() { return this.pending.size; }
  get available() { return this.pending.size < 2; }
  invalidate() {
    this.epoch++;
    this.value = null; this.observedAt = null; this.error = false; this.stale = true;
    // Outstanding native reads still occupy their slots until they settle.
  }
  markStale() { this.stale = true; }
  async read(load: () => Promise<T>, accept: (value: T, previous: T | null) => T, current: () => boolean, after?: (value: T) => void) {
    if (!this.available || !current()) return;
    const id = ++this.issued, epoch = this.epoch;
    this.pending.add(id); this.stale = true; this.notify();
    try {
      const raw = await load();
      if (!current() || epoch !== this.epoch || id < this.accepted) return;
      const value = accept(raw, this.value);
      this.value = value; this.observedAt = new Date().toISOString();
      this.accepted = id; this.stale = false; this.error = false;
      after?.(value);
    } catch {
      if (current() && epoch === this.epoch && id >= this.accepted) { this.error = true; this.stale = true; }
    } finally { this.pending.delete(id); this.notify(); }
  }
}

export class NativeTeamWorkspaceOwner {
  private listeners = new Set<() => void>();
  private version = 0;
  private active = true;
  private scope = "";
  private scopeEpoch = 0;
  readonly plan = new WorkspaceReadLane<ProductionPlanView>(() => this.changed());
  readonly recipients = new WorkspaceReadLane<TeamInboxRecipients>(() => this.changed());
  readonly workers = new WorkspaceReadLane<WorkerTurnView[]>(() => this.changed());
  readonly inputs = new WorkspaceReadLane<WorkerInputTurnView[]>(() => this.changed());
  readonly supervisorRequests = new WorkspaceReadLane<SupervisorDispatchView[]>(() => this.changed());
  readonly supervisorTurns = new WorkspaceReadLane<SupervisorTurnView[]>(() => this.changed());
  readonly dependencies = new WorkspaceReadLane<DependencyOverview>(() => this.changed());
  readonly subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  readonly snapshot = () => this.version;
  constructor(readonly api: WorkspaceApi, readonly projectId: string, readonly projectRevision: number) {}
  private changed() { this.version++; if (this.active) for (const listener of this.listeners) listener(); }
  activate() { this.active = true; }
  dispose() {
    this.active = false; this.scopeEpoch++; this.plan.invalidate();
    for (const name of laneNames) this[name].invalidate();
  }
  private current = () => this.active && this.api.transport === "native";
  refresh() {
    if (!this.current() || !this.plan.available) return;
    for (const name of laneNames) this[name].markStale();
    void this.plan.read(() => this.api.getProductionPlan(), (v, p) => validateWorkspacePlan(v, this.projectId, p), this.current, p => {
      const scope = workspaceScopeKey(p);
      if (scope !== this.scope) {
        this.scope = scope; this.scopeEpoch++;
        for (const name of laneNames) this[name].invalidate();
      }
      if (p.team) for (const name of laneNames) this.refreshLane(name);
    });
  }
  refreshLane(name: WorkspaceLaneName) {
    const p = this.plan.value, epoch = this.scopeEpoch;
    if (!this.current() || !p?.team) return;
    const current = () => this.current() && epoch === this.scopeEpoch;
    switch (name) {
      case "recipients":
        if (p.team.status === "approved") void this.recipients.read(() => this.api.getTeamInboxRecipients(p.team!.teamId), v => validateWorkspaceRecipients(v, p), current);
        break;
      case "workers":
        void this.workers.read(() => this.api.getWorkerTurns(), validateWorkspaceWorkers, current); break;
      case "inputs":
        void this.inputs.read(() => this.api.getWorkerInputRequests(), validateWorkspaceInputs, current); break;
      case "supervisorRequests":
        void this.supervisorRequests.read(() => this.api.getSupervisorRequests(), validateSupervisorRequests, current); break;
      case "supervisorTurns":
        void this.supervisorTurns.read(() => this.api.getSupervisorTurns(), validateSupervisorTurns, current); break;
      case "dependencies":
        if (p.team.status === "approved") void this.dependencies.read(
          () => this.api.getDependencyInputs({ expectedProjectId: this.projectId }),
          (v, previous) => validateWorkspaceDependencies(v, p, this.projectRevision, previous), current);
    }
  }
}
export const laneNames: WorkspaceLaneName[] = ["recipients", "workers", "inputs", "supervisorRequests", "supervisorTurns", "dependencies"];
