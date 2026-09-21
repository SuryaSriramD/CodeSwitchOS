import type {
  CoordinatorApi, SetWorkerToolScope, WorkerToolScopeContext, WorkerToolScopeContextRequest,
  WorkerToolScopeHistoryPage, WorkerToolScopeLookup, WorkerToolScopeNativeOperation,
  WorkerToolScopeReceipt, WorkerToolScopeRules, WorkerToolScopeStatus,
} from "@codeswitchos/shared";
import {
  sameToolScopeReceipt, sameToolScopeValue, validateToolScopeContext, validateToolScopeHistory,
  validateToolScopeLookup, validateToolScopeReceipt, validateToolScopeRequest, validateToolScopeRules,
  validateToolScopeStatus,
} from "./worker-tool-scope-validation";

export type ToolScopeApi = Pick<CoordinatorApi, "transport" | "getWorkerToolScopeContext" | "setWorkerToolScope" |
  "getWorkerToolScopeReceipt" | "getWorkerToolScopeHistory" | "getWorkerToolScopeStatus">;
const copy = <T,>(value: T): T => structuredClone(value);

class PhysicalWaits {
  private waits = new Set<symbol>();
  get available() { return this.waits.size < 2; }
  take() { const token = Symbol(); this.waits.add(token); return token; }
  release(token: symbol) { this.waits.delete(token); }
}

/** At most two actual IPC waits; invalidation never frees a physical slot. */
export class ScopeReadLane<T> {
  value: T | null = null;
  error: string | null = null;
  fresh = false;
  private epoch = 0;
  private serial = 0;
  private accepted = 0;
  private pending = new Set<number>();
  constructor(private changed: () => void, private budget = new PhysicalWaits()) {}
  get busy() { return this.pending.size > 0; }
  get available() { return this.budget.available; }
  invalidate(clear = false) {
    this.epoch++;
    this.fresh = false;
    this.error = null;
    if (clear) this.value = null;
  }
  async read(fetch: () => Promise<unknown>, decode: (value: unknown) => T, accept?: (value: T) => void) {
    if (!this.available) return false;
    const epoch = this.epoch, ticket = ++this.serial, physical = this.budget.take();
    this.pending.add(ticket);
    this.fresh = false;
    this.changed();
    try {
      const raw = await fetch();
      if (epoch !== this.epoch || ticket < this.accepted) return false;
      const value = decode(raw);
      accept?.(value);
      this.value = value;
      this.accepted = ticket;
      this.fresh = true;
      this.error = null;
      return true;
    } catch {
      if (epoch === this.epoch && ticket >= this.accepted) {
        this.accepted = ticket;
        this.fresh = false;
        this.error = "This read could not be verified. Retained details are historical; retry explicitly.";
      }
      return false;
    } finally {
      this.pending.delete(ticket);
      this.budget.release(physical);
      this.changed();
    }
  }
}

export type ScopeMutation = {
  request: SetWorkerToolScope;
  projectName: string;
  conversationTitle: string;
  assignmentTitle: string;
  receipt: WorkerToolScopeReceipt | null;
  conflict: WorkerToolScopeReceipt | null;
  operation: WorkerToolScopeNativeOperation | null;
  minimumRevision: number;
  attempt: number;
  mutationPending: boolean;
  error: string | null;
  lookup: ScopeReadLane<WorkerToolScopeLookup>;
  status: ScopeReadLane<WorkerToolScopeStatus>;
};

export class WorkerToolScopeContextOwner {
  readonly context: ScopeReadLane<WorkerToolScopeContext>;
  readonly history: ScopeReadLane<WorkerToolScopeHistoryPage>;
  selectedProjectId: string | null = null;
  private navigationEpoch = 0;
  constructor(readonly owner: WorkerToolScopeOwner, public request: WorkerToolScopeContextRequest) {
    this.context = new ScopeReadLane(owner.changed);
    this.history = new ScopeReadLane(owner.changed);
  }
  select(projectId: string | null, jobRevision: number) {
    if (projectId === this.selectedProjectId && jobRevision === this.request.expectedJobRevision) return;
    this.selectedProjectId = projectId;
    this.navigationEpoch++;
    this.context.invalidate();
    this.history.invalidate();
    this.request = { jobId: this.request.jobId, expectedJobRevision: jobRevision };
    this.owner.changed();
  }
  get editingAvailable() {
    const v = this.context.value;
    return this.owner.api.transport === "native" && this.context.fresh &&
      !!v && v.identity.projectId === this.selectedProjectId && v.saveAvailable && !!v.binding && !this.owner.pending && this.owner.mutationAvailable;
  }
  get revocationAvailable() {
    return this.owner.api.transport === "native" && this.context.fresh &&
      !!this.context.value?.revokeAvailable && !this.owner.pending && this.owner.mutationAvailable;
  }
  get formIdentity() {
    const v = this.context.value;
    return JSON.stringify([this.selectedProjectId, this.request, v?.binding, v?.current?.digest]);
  }
  refresh() {
    if (this.owner.api.transport !== "native") return Promise.resolve(false);
    const request = copy(this.request), epoch = this.navigationEpoch;
    return this.context.read(() => this.owner.api.getWorkerToolScopeContext(request), raw => {
      if (epoch !== this.navigationEpoch) throw new Error("selection changed");
      const next = validateToolScopeContext(raw, request, this.context.value);
      const receipt = this.owner.floor.get(request.jobId);
      if (receipt && (!next.current || next.current.record.revision < receipt.record.revision ||
        next.current.record.revision === receipt.record.revision && !sameToolScopeReceipt(receipt, next.current))) throw new Error("old head");
      return next;
    });
  }
  historyPage(next = false) {
    const identity = this.context.value?.identity;
    if (this.owner.api.transport !== "native" || !identity) return Promise.resolve(false);
    const previous = next ? this.history.value : null;
    if (next && (!this.history.fresh || !previous?.nextCursor)) return Promise.resolve(false);
    const request = { jobId: identity.jobId, after: previous?.nextCursor ?? null, limit: 8 };
    return this.history.read(() => this.owner.api.getWorkerToolScopeHistory(request), raw => {
      const page = validateToolScopeHistory(raw, request, identity);
      const last = previous?.items.at(-1)?.record.revision ?? 0;
      if (page.items.some((item, index) => item.record.revision !== last + index + 1)) throw new Error("history order");
      return page;
    });
  }
  save(rules: WorkerToolScopeRules) {
    const context = this.context.value;
    if (!this.editingAvailable || !context?.binding) return Promise.resolve(false);
    return this.owner.begin(context, {
      commandId: crypto.randomUUID(), binding: copy(context.binding),
      expectedRevision: context.current?.record.revision ?? 0,
      operation: { kind: "set", rules: copy(validateToolScopeRules(rules)) },
    });
  }
  revoke() {
    const context = this.context.value;
    if (!this.revocationAvailable || !context?.current) return Promise.resolve(false);
    return this.owner.begin(context, {
      commandId: crypto.randomUUID(), binding: copy(context.current.record.request.binding),
      expectedRevision: context.current.record.revision, operation: { kind: "revoke" },
    });
  }
}

/** Retains User intent across navigation; none of this state is execution authority. */
export class WorkerToolScopeOwner {
  pending: ScopeMutation | null = null;
  readonly floor = new Map<string, WorkerToolScopeReceipt>();
  private contexts = new Map<string, WorkerToolScopeContextOwner>();
  private version = 0;
  private mutationWaits = new PhysicalWaits();
  private lookupWaits = new PhysicalWaits();
  private statusWaits = new PhysicalWaits();
  get mutationAvailable() { return this.mutationWaits.available; }
  private listeners = new Set<() => void>();
  constructor(readonly api: ToolScopeApi) {}
  snapshot = () => this.version;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };
  changed = () => { this.version++; this.listeners.forEach(listener => listener()); };
  forJob(jobId: string, jobRevision: number) {
    let context = this.contexts.get(jobId);
    if (!context) {
      context = new WorkerToolScopeContextOwner(this, { jobId, expectedJobRevision: jobRevision });
      this.contexts.set(jobId, context);
    }
    return context;
  }
  async begin(context: WorkerToolScopeContext, request: SetWorkerToolScope) {
    if (this.api.transport !== "native" || this.pending || !this.mutationAvailable) return false;
    validateToolScopeRequest(request);
    if (!sameToolScopeValue(request.binding.identity, context.identity)) return false;
    const pending: ScopeMutation = {
      request: copy(request), projectName: context.projectName, conversationTitle: context.conversationTitle, assignmentTitle: context.assignmentTitle,
      receipt: null, conflict: null, operation: null, minimumRevision: 0, attempt: 0, mutationPending: false, error: null,
      lookup: new ScopeReadLane(this.changed, this.lookupWaits), status: new ScopeReadLane(this.changed, this.statusWaits),
    };
    this.pending = pending;
    return this.submit(pending);
  }
  private accept(pending: ScopeMutation, receipt: WorkerToolScopeReceipt) {
    if (this.pending !== pending) return;
    if (pending.conflict) throw new Error("request was rejected");
    if (pending.receipt && !sameToolScopeReceipt(pending.receipt, receipt)) throw new Error("changed receipt");
    pending.receipt = receipt;
    pending.error = null;
    const jobId = pending.request.binding.identity.jobId;
    const previous = this.floor.get(jobId);
    if (!previous || previous.record.revision < receipt.record.revision) this.floor.set(jobId, receipt);
    const context = this.contexts.get(jobId);
    context?.context.invalidate();
    context?.history.invalidate();
  }
  private acceptConflict(pending: ScopeMutation, receipt: WorkerToolScopeReceipt) {
    if (this.pending !== pending) return;
    if (pending.receipt || pending.conflict && !sameToolScopeReceipt(pending.conflict, receipt)) throw new Error("changed conflict");
    pending.conflict = receipt;
    pending.error = null;
    const jobId = pending.request.binding.identity.jobId, previous = this.floor.get(jobId);
    if (!previous || previous.record.revision < receipt.record.revision) this.floor.set(jobId, receipt);
    this.contexts.get(jobId)?.context.invalidate();
    this.contexts.get(jobId)?.history.invalidate();
  }
  private async submit(pending: ScopeMutation) {
    if (this.pending !== pending || pending.mutationPending || pending.receipt || pending.conflict || !this.mutationAvailable) return false;
    const attempt = ++pending.attempt, physical = this.mutationWaits.take();
    pending.mutationPending = true;
    pending.error = null;
    pending.lookup.invalidate(true);
    pending.status.invalidate(true);
    this.changed();
    try {
      const receipt = validateToolScopeReceipt(await this.api.setWorkerToolScope(pending.request), pending.request);
      if (this.pending !== pending || pending.attempt !== attempt) return false;
      this.accept(pending, receipt);
      return true;
    } catch {
      if (this.pending === pending && pending.attempt === attempt && !pending.receipt && !pending.conflict)
        pending.error = "The save result is unknown. Keep this original request and look up its saved receipt.";
      return false;
    } finally {
      if (pending.attempt === attempt) pending.mutationPending = false;
      this.mutationWaits.release(physical);
      this.changed();
    }
  }
  lookup(pending: ScopeMutation) {
    if (this.pending !== pending) return Promise.resolve(false);
    return pending.lookup.read(() => this.api.getWorkerToolScopeReceipt(pending.request),
      raw => validateToolScopeLookup(raw, pending.request), result => {
        if (this.pending === pending && result.receipt) this.accept(pending, result.receipt);
        if (this.pending === pending && result.conflict) this.acceptConflict(pending, result.conflict);
      });
  }
  status(pending: ScopeMutation) {
    if (this.pending !== pending) return Promise.resolve(false);
    return pending.status.read(() => this.api.getWorkerToolScopeStatus(pending.request),
      raw => validateToolScopeStatus(raw, pending.request), result => {
        if (this.pending !== pending || !result.operation) return;
        const op = result.operation;
        if (op.receipt) this.accept(pending, op.receipt);
        if (op.conflict) this.acceptConflict(pending, op.conflict);
        if (op.revision < pending.minimumRevision || op.revision < (pending.operation?.revision ?? 0)) return;
        if (pending.operation?.revision === op.revision && !sameToolScopeValue(pending.operation, op)) throw new Error("changed status");
        pending.operation = op;
      });
  }
  canRetry(pending: ScopeMutation) {
    if (this.pending !== pending || pending.mutationPending || pending.receipt || pending.conflict || !this.mutationAvailable) return false;
    const op = pending.operation;
    if (op && op.revision >= pending.minimumRevision && !op.inFlight && op.verifiedAbsent) return true;
    // A missing retained operation is not cancellation. After a rejected IPC,
    // an explicit null lookup permits only the same idempotent request again.
    return pending.lookup.fresh && pending.lookup.value?.receipt === null &&
      pending.lookup.value.inFlight === false && pending.status.fresh && pending.status.value?.operation === null;
  }
  retry(pending: ScopeMutation) {
    if (!this.canRetry(pending)) return Promise.resolve(false);
    if (pending.operation) pending.minimumRevision = Math.max(pending.minimumRevision, pending.operation.revision + 1);
    if (!Number.isSafeInteger(pending.minimumRevision)) return Promise.resolve(false);
    return this.submit(pending);
  }
  canFinish(pending: ScopeMutation) {
    return this.pending === pending && (!!pending.receipt || !!pending.conflict || !pending.mutationPending && !!pending.operation &&
      pending.operation.revision >= pending.minimumRevision && pending.operation.verifiedAbsent && !pending.operation.inFlight);
  }
  finish(pending: ScopeMutation) {
    if (!this.canFinish(pending)) return false;
    pending.lookup.invalidate();
    pending.status.invalidate();
    pending.attempt++;
    this.pending = null;
    this.changed();
    return true;
  }
}
const owners = new WeakMap<ToolScopeApi, WorkerToolScopeOwner>();
export function workerToolScopeOwner(api: ToolScopeApi) {
  let owner = owners.get(api);
  if (!owner) { owner = new WorkerToolScopeOwner(api); owners.set(api, owner); }
  return owner;
}
