import type { LearningReviewApi, ReviewJob, ReviewMetadataOperation, ReviewMetadataRequest, ReviewMetadataResult, ReviewMetadataView, ReviewQueue, ReviewSettings } from "@codeswitchos/shared";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
const unavailable = "The original review-control reply is unavailable. Inspect or recover this same request.";
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && v !== "00000000-0000-0000-0000-000000000000";
const integer = (v: unknown, min = 0): v is number => Number.isSafeInteger(v) && (v as number) >= min;
const digest = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const strings = (v: unknown): v is string[] => Array.isArray(v) && v.length <= 128 && v.every(s => typeof s === "string" && s.length <= 16384);
const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);
function object(v: unknown): Record<string, unknown> {
  if (!v || typeof v !== "object" || Array.isArray(v)) throw new Error(unavailable);
  return v as Record<string, unknown>;
}
function settings(value: unknown, project: string): ReviewSettings {
  const v = object(value);
  if (v.format !== 1 || v.project !== project || !integer(v.revision, 1) || typeof v.enabled !== "boolean" || (v.revision === 1) !== (v.originalRequest === null)) throw new Error(unavailable);
  if (v.originalRequest !== null) {
    const r = object(v.originalRequest), scope = object(r.scope);
    if (!uuid(r.commandId) || r.enabled !== v.enabled || !integer(r.expectedRevision, 1) || r.expectedRevision + 1 !== v.revision || scope.expectedProjectId !== project || !integer(scope.expectedProjectRevision)) throw new Error(unavailable);
  }
  return value as ReviewSettings;
}
function job(value: unknown, project: string): ReviewJob {
  const v = object(value), e = object(v.evidence), pin = object(e.pin);
  if (v.format !== 1 || v.project !== project || !uuid(v.original) || !integer(v.revision, 1) || !integer(v.sequence) || !integer(v.lifecycleGeneration) || !integer(v.settingsRevision, 1) || !integer(v.queuedAtMs) || !digest(v.evidenceDigest)
    || v.executionAvailable !== false || v.deadlineSeconds !== 120 || !integer(v.attempts) || v.attempts > 1 || typeof v.phase !== "string" || !["queued", "cancelled", "attemptReserved", "submissionUnknown", "proposalAvailable", "rejected", "expired"].includes(v.phase)
    || !digest(e.sourceDigest) || !digest(e.redactedDigest) || typeof e.redactedContext !== "string" || new TextEncoder().encode(e.redactedContext).length > 16384 || !strings(e.omissions) || typeof pin.kind !== "string") throw new Error(unavailable);
  return value as ReviewJob;
}
function result(value: unknown, operation: ReviewMetadataOperation, project: string): ReviewMetadataResult {
  const v = object(value);
  if (v.kind !== operation.kind) throw new Error(unavailable);
  if (operation.kind === "history") {
    const q = object(v.value), r = operation.request;
    if (q.project !== project || !integer(q.after) || !integer(q.upperBound) || q.after > q.upperBound || q.after < r.after || q.after > r.after + r.limit || (r.upperBound !== null && q.upperBound !== r.upperBound)
      || typeof q.hasMore !== "boolean" || q.hasMore !== (q.after < q.upperBound) || q.executionAvailable !== false || !strings(q.omissions)
      || (q.quotaRemaining !== null && (!integer(q.quotaRemaining) || q.quotaRemaining > 3)) || !Array.isArray(q.jobs) || q.jobs.length !== q.after - r.after) throw new Error(unavailable);
    if (q.settings === null) {
      if (q.jobs.length || q.quotaRemaining !== null || q.hasMore || !q.omissions.length) throw new Error(unavailable);
    } else settings(q.settings, project);
    q.jobs.forEach((j, i) => { if (job(j, project).sequence !== r.after + i) throw new Error(unavailable); });
  } else if (operation.kind === "settings") {
    const s = settings(v.value, project);
    if (!same(s.originalRequest, operation.request)) throw new Error(unavailable);
  } else {
    const j = job(v.value, project), r = operation.request;
    if (j.original !== r.original || j.revision !== r.expectedRevision + 1 || j.phase !== "cancelled" || j.attempts !== 0) throw new Error(unavailable);
  }
  return value as ReviewMetadataResult;
}
export function validateReviewView(value: unknown, request: ReviewMetadataRequest, project: string): ReviewMetadataView {
  const v = object(value), keys = ["requestId", "project", "stopped", "returned", "joined", "recoveryRequired", "result", "error", "publication"];
  if (Object.keys(v).length !== keys.length || keys.some(k => !Object.hasOwn(v, k)) || v.requestId !== request.requestId || v.project !== project
    || ["stopped", "returned", "joined", "recoveryRequired"].some(k => typeof v[k] !== "boolean") || (v.joined && !v.returned) || (v.recoveryRequired && !v.returned)
    || (v.error !== null && (typeof v.error !== "string" || v.error.length > 16384)) || (v.publication !== null && !uuid(v.publication))
    || (!v.joined && (v.result !== null || v.error !== null || v.publication !== null)) || (v.joined && (v.publication === null || (v.result === null) === (v.error === null)))) throw new Error(unavailable);
  if (v.result !== null) result(v.result, request.operation, project);
  return structuredClone(value) as ReviewMetadataView;
}
export interface ReviewTask {
  project: LearningProject; request: ReviewMetadataRequest; view: ReviewMetadataView | null; error: string | null;
  submitting: boolean; polling: boolean; observing: boolean; stopping: boolean; acknowledging: boolean; acknowledged: boolean;
}
const owners = new WeakMap<LearningApiOwner, ReviewOwner>();
export function reviewOwner(api: LearningApiOwner): ReviewOwner {
  let owner = owners.get(api);
  if (!owner) { owner = new ReviewOwner(api); owners.set(api, owner); }
  return owner;
}
export class ReviewOwner {
  private listeners = new Set<() => void>();
  private revision = 0;
  task: ReviewTask | null = null;
  page: { project: LearningProject; value: ReviewQueue } | null = null;
  constructor(readonly api: LearningApiOwner) {}
  subscribe = (listener: () => void) => { this.listeners.add(listener); return () => { this.listeners.delete(listener); }; };
  snapshot = () => this.revision;
  private changed() { this.revision++; this.listeners.forEach(fn => fn()); }
  get available() { return this.api.transport === "native" && [this.api.submitLearningReviewMetadata, this.api.getLearningReviewMetadataStatus, this.api.stopLearningReviewMetadata, this.api.acknowledgeLearningReviewMetadata].every(fn => typeof fn === "function"); }
  get canStart() { return this.available && (!this.task || (this.task.acknowledged && !this.task.submitting && !this.task.polling && !this.task.observing && !this.task.stopping)); }
  start(project: LearningProject, operation: ReviewMetadataOperation) {
    if (!this.canStart) return;
    const expected = operation.kind === "settings" ? operation.request.scope.expectedProjectId : operation.request.project;
    if (expected !== project.id) return;
    const task: ReviewTask = { project: { ...project }, request: { requestId: crypto.randomUUID(), operation: structuredClone(operation) }, view: null, error: null, submitting: false, polling: false, observing: false, stopping: false, acknowledging: false, acknowledged: false };
    this.task = task;
    this.submitOriginal(task);
  }
  history(project: LearningProject, after = 0, upperBound: number | null = null) { this.start(project, { kind: "history", request: { project: project.id, after, upperBound, limit: 64 } }); }
  toggle(project: LearningProject, current: ReviewSettings) {
    if (current.project !== project.id) return;
    this.start(project, { kind: "settings", request: { scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, commandId: crypto.randomUUID(), expectedRevision: current.revision, enabled: !current.enabled } });
  }
  cancel(project: LearningProject, current: ReviewJob) {
    if (current.project !== project.id || current.phase !== "queued" || current.attempts !== 0) return;
    this.start(project, { kind: "cancel", request: { project: project.id, original: current.original, expectedRevision: current.revision, commandId: crypto.randomUUID() } });
  }
  private accept(task: ReviewTask, value: unknown) {
    const view = validateReviewView(value, task.request, task.project.id);
    if (this.task !== task || task.acknowledged) return;
    if (task.view?.joined && !view.joined) return;
    if (task.view?.joined && (!same(task.view.result, view.result) || task.view.error !== view.error || task.view.publication !== view.publication)) throw new Error(unavailable);
    if (task.view?.stopped && !view.stopped) return;
    task.view = view; task.error = view.error;
    if (view.result?.kind === "history") this.page = { project: { ...task.project }, value: view.result.value };
    if (this.page?.project.id === task.project.id && this.page.project.revision === task.project.revision) {
      if (view.result?.kind === "settings" && view.result.value.revision >= (this.page.value.settings?.revision ?? 0)) this.page.value = { ...this.page.value, settings: view.result.value };
      if (view.result?.kind === "cancel") { const job = view.result.value; this.page.value = { ...this.page.value, jobs: this.page.value.jobs.map(j => j.original === job.original && job.revision >= j.revision ? job : j) }; }
    }
    this.changed();
    if (view.joined && !view.recoveryRequired) this.acknowledge(task);
  }
  private submitOriginal(task: ReviewTask) {
    if (task.submitting || task.acknowledged || !this.available) return;
    task.submitting = true; task.error = null; this.changed();
    void this.api.submitLearningReviewMetadata!(structuredClone(task.request)).then(v => this.accept(task, v)).catch(() => { if (this.task === task && !task.view?.joined) task.error = unavailable; }).finally(() => { task.submitting = false; this.changed(); this.observeOriginal(task); });
  }
  recoverOriginal() { if (this.task && !this.task.view?.joined && !this.task.polling && !this.task.observing) this.submitOriginal(this.task); }
  // Polling only observes the retained native request. Neither a missing reply
  // nor this bounded observer can issue another metadata write or inference.
  private observeOriginal(task: ReviewTask) {
    if (this.task !== task || task.observing || task.acknowledged || task.view?.joined) return;
    task.observing = true; this.changed();
    const deadline = setTimeout(() => {
      if (this.task === task && task.observing && !task.view?.joined) {
        task.observing = false;
        task.error = "This request is still unresolved. Inspect its original status or request Stop.";
        this.changed();
      }
    }, 10_000);
    void (async () => {
      try {
        for (let observed = 0; observed < 40 && this.task === task && task.observing && !task.view?.joined && !task.acknowledged; observed++) {
          if (!await this.inspectOriginal(task)) break;
          if (task.observing && !task.view?.joined && !task.acknowledged) await new Promise(resolve => setTimeout(resolve, 250));
        }
      } finally {
        clearTimeout(deadline);
        task.observing = false;
        if (this.task === task && !task.view?.joined && !task.error) task.error = "This request is still unresolved. Inspect its original status or request Stop.";
        this.changed();
      }
    })();
  }
  inspect() { if (this.task) void this.inspectOriginal(this.task); }
  private async inspectOriginal(task: ReviewTask): Promise<boolean> {
    if (this.task !== task || task.polling || task.acknowledged) return false;
    task.polling = true; this.changed();
    try {
      this.accept(task, await this.api.getLearningReviewMetadataStatus!(task.request.requestId));
      return true;
    } catch {
      if (this.task === task) task.error = unavailable;
      return false;
    } finally { task.polling = false; this.changed(); }
  }
  stop() {
    const task = this.task; if (!task || task.stopping || task.acknowledged) return;
    task.stopping = true; this.changed();
    void this.api.stopLearningReviewMetadata!(task.request.requestId).catch(() => { if (this.task === task) task.error = "Stop could not be confirmed. Inspect the original request."; }).finally(() => { task.stopping = false; this.changed(); });
  }
  close() { if (this.task) this.acknowledge(this.task); }
  private acknowledge(task: ReviewTask) {
    const view = task.view;
    if (this.task !== task || !view?.joined || !view.publication || view.recoveryRequired || task.acknowledging || task.acknowledged) return;
    task.acknowledging = true; this.changed();
    void this.api.acknowledgeLearningReviewMetadata!(task.request.requestId, view.publication).then(() => { if (this.task === task) task.acknowledged = true; }).catch(() => { if (this.task === task) task.error = "The result is retained. Its native acknowledgment could not be confirmed."; }).finally(() => { task.acknowledging = false; this.changed(); });
  }
}
export type ReviewTransport = LearningReviewApi;
