import type { LearningCandidateRef } from '@codeswitchos/shared';
import type { Evaluation } from './LearningEvaluation';

export type EvaluationCall = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;
export interface PreparationRequest { id: string; candidate: LearningCandidateRef; objective: string; provider: 'codex' | 'claude' }
export interface PreparationView {
  requestId: string; project: string; request: PreparationRequest;
  stopped: boolean; returned: boolean; joined: boolean; recoveryRequired: boolean; historyOnly: boolean;
  result: Evaluation | null; error: string | null;
}
export interface PreparationTask {
  owner: PreparationOwner; integrityFailed: boolean; stopAfterAdmission: boolean; request: PreparationRequest; view: PreparationView | null; error: string | null;
  submitting: boolean; polling: boolean; stopping: boolean; stopRequested: boolean;
}
const unavailable = 'The original preparation is unresolved. Inspect its status before preparing another comparison.';
const object = (value: unknown): Record<string, unknown> => {
  if (!value || typeof value !== 'object' || Array.isArray(value)) throw Error(unavailable);
  return value as Record<string, unknown>;
};
const text = (value: unknown, max: number): value is string => typeof value === 'string' && new TextEncoder().encode(value).length <= max;
const uuid = (value: unknown): value is string => typeof value === 'string' && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value) && value !== '00000000-0000-0000-0000-000000000000';
function candidate(value: unknown): LearningCandidateRef {
  const v = object(value);
  if (!text(v.projectId, 256) || !v.projectId || !text(v.proposalId, 256) || !v.proposalId || !Number.isSafeInteger(v.version) || Number(v.version) < 1 || !text(v.candidateDigest, 256) || !v.candidateDigest) throw Error(unavailable);
  return { projectId: v.projectId, proposalId: v.proposalId, version: Number(v.version), candidateDigest: v.candidateDigest };
}
const sameCandidate = (a: LearningCandidateRef, b: LearningCandidateRef) => a.projectId === b.projectId && a.proposalId === b.proposalId && a.version === b.version && a.candidateDigest === b.candidateDigest;
function request(value: unknown): PreparationRequest {
  const v = object(value);
  if (!uuid(v.id) || !text(v.objective, 16384) || !v.objective.trim() || !['codex', 'claude'].includes(String(v.provider))) throw Error(unavailable);
  return { id: v.id, candidate: candidate(v.candidate), objective: v.objective, provider: v.provider as 'codex' | 'claude' };
}
const sameRequest = (a: PreparationRequest, b: PreparationRequest) => a.id === b.id && sameCandidate(a.candidate, b.candidate) && a.objective === b.objective && a.provider === b.provider;
// Bound the complete native JSON before cloning it, including fields unused by
// this view. A native result has a fixed 1 MiB wire bound; an envelope also holds
// its original request. Traversal avoids serializing an unbounded object first.
function boundedJson(value: unknown, limit: number) {
  let bytes = 0, nodes = 0;
  const seen = new Set<object>();
  const charge = (n: number) => { bytes += n; if (bytes > limit) throw Error(unavailable); };
  const walk = (v: unknown, depth: number) => {
    if (++nodes > limit || depth > 64) throw Error(unavailable);
    if (v === null) { charge(4); return; }
    if (typeof v === 'boolean') { charge(v ? 4 : 5); return; }
    if (typeof v === 'number') { if (!Number.isFinite(v)) throw Error(unavailable); charge(String(v).length); return; }
    if (typeof v === 'string') {
      if (v.length > limit || new TextEncoder().encode(v).length > limit) throw Error(unavailable);
      charge(new TextEncoder().encode(JSON.stringify(v)).length); return;
    }
    if (!v || typeof v !== 'object' || seen.has(v)) throw Error(unavailable);
    seen.add(v); charge(2);
    if (Array.isArray(v)) {
      if (v.length > limit) throw Error(unavailable);
      for (let index = 0; index < v.length; index++) { if (index > 0) charge(1); walk(v[index], depth + 1); }
    } else {
      let first = true;
      for (const key in v) {
        if (!Object.prototype.hasOwnProperty.call(v, key)) continue;
        if (!first) charge(1); first = false;
        walk(key, depth + 1); charge(1); walk((v as Record<string, unknown>)[key], depth + 1);
      }
    }
    seen.delete(v);
  };
  walk(value, 0);
}
export function validatePreparation(value: unknown, expected?: PreparationRequest): PreparationView {
  boundedJson(value, 1024 * 1024 + 128 * 1024);
  const v = object(value), r = request(v.request);
  if (v.requestId !== r.id || v.project !== r.candidate.projectId || (expected && !sameRequest(r, expected))
    || ['stopped', 'returned', 'joined', 'recoveryRequired', 'historyOnly'].some(k => typeof v[k] !== 'boolean')
    || (v.joined && !v.returned) || (v.historyOnly && (!v.joined || v.result === null || v.error !== null)) || (v.error !== null && !text(v.error, 16384))
    || (!v.joined && v.result !== null) || (v.result !== null && v.error !== null)
    || (v.joined && (v.result === null) === (v.error === null))) throw Error(unavailable);
  if (v.result !== null) {
    boundedJson(v.result, 1024 * 1024);
    const result = object(v.result);
    if (result.id !== r.id || result.projectId !== r.candidate.projectId || !sameCandidate(candidate(result.candidate), r.candidate)
      || result.objective !== r.objective || result.provider !== r.provider || !text(result.title, 16384)
      || !text(result.phase, 128) || !text(result.message, 16384) || !text(result.reviewDigest, 256)
      || !text(result.baselineDigest, 256) || !text(result.frozenContextDigest, 256)
      || !text(result.baselineContext, 65536) || !text(result.candidateContext, 32768)
      || !Array.isArray(result.checks) || result.checks.length > 64 || !Array.isArray(result.arms) || result.arms.length !== 2) throw Error(unavailable);
    for (const check of result.checks) {
      const c = object(check);
      if (!text(c.title, 16384) || !text(c.program, 4096) || !text(c.relativeCwd, 4096) || !Array.isArray(c.args) || c.args.length > 128 || c.args.some(a => !text(a, 16384)) || !Number.isSafeInteger(c.timeoutMs) || Number(c.timeoutMs) < 1) throw Error(unavailable);
    }
    for (const [index, arm] of result.arms.entries()) {
      const a = object(arm);
      if (a.arm !== ['baseline', 'candidate'][index] || !text(a.runId, 256) || !text(a.phase, 128) || !text(a.output, 2 * 1024 * 1024) || !Array.isArray(a.checks) || a.checks.length > 64
        || (a.runtime !== null && !text(a.runtime, 16384)) || (a.model !== null && !text(a.model, 16384))
        || (a.outputDigest !== null && !text(a.outputDigest, 256)) || (a.conversationId != null && !text(a.conversationId, 256))) throw Error(unavailable);
      for (const item of a.checks) {
        const c = object(item);
        if (!text(c.checkId, 256) || !text(c.title, 16384) || typeof c.passed !== 'boolean' || (c.exitCode !== null && !Number.isSafeInteger(c.exitCode)) || !text(c.output, 2 * 1024 * 1024)) throw Error(unavailable);
      }
    }
  }
  return structuredClone(value) as PreparationView;
}
const owners = new WeakMap<EvaluationCall, PreparationOwner>();
let revision = 0, ownerSequence = 0;
const listeners = new Set<() => void>();
export function preparationOwner(call: EvaluationCall) {
  let owner = owners.get(call);
  if (!owner) { owner = new PreparationOwner(call); owners.set(call, owner); }
  return owner;
}
export class PreparationOwner {
  readonly sourceId = ++ownerSequence;
  readonly tasks = new Map<string, PreparationTask>();
  discovering = false;
  discovered = false;
  error: string | null = null;
  private predecessors = new Set<PreparationOwner>();
  constructor(private readonly call: EvaluationCall) {}
  subscribe = (listener: () => void) => { listeners.add(listener); return () => { listeners.delete(listener); }; };
  snapshot = () => revision;
  private changed() { revision++; listeners.forEach(fn => fn()); }
  retainPrevious(owner: PreparationOwner) {
    // Keep only sources that actually retain originals; flatten replacements so
    // repeated adapter changes do not create an unbounded chain of empty owners.
    for (const task of owner.allTasks()) if (task.owner !== this) this.predecessors.add(task.owner);
  }
  private allTasks() {
    const seen = new Set<PreparationOwner>(), pending: PreparationOwner[] = [this], tasks: PreparationTask[] = [];
    while (pending.length) { const owner = pending.pop()!; if (seen.has(owner)) continue; seen.add(owner); tasks.push(...owner.tasks.values()); pending.push(...owner.predecessors); }
    return tasks;
  }
  forProject(project: string) { return this.allTasks().filter(t => t.request.candidate.projectId === project); }
  get capacityReached() { return this.allTasks().length >= 8; }
  canStart(project: string) { return this.discovered && !this.discovering && !this.capacityReached && this.forProject(project).every(t => t.view?.joined && !t.view.recoveryRequired && t.view.result !== null && ['prepared', 'evaluated'].includes(t.view.result.phase) && !t.integrityFailed && !t.polling && !t.stopping); }
  async discover() {
    if (this.discovering) return;
    this.discovering = true; this.changed();
    try {
      const values = await this.call<unknown>('learning_evaluation_preparation_tasks');
      if (!Array.isArray(values) || values.length > 8) throw Error(unavailable);
      const views = values.map(v => validatePreparation(v));
      if (new Set(views.map(v => v.requestId)).size !== views.length || this.allTasks().length + views.filter(v => !this.tasks.has(v.requestId)).length > 8) throw Error(unavailable);
      for (const v of views) {
        const known = this.tasks.get(v.requestId);
        if (known && !sameRequest(known.request, v.request)) throw Error(unavailable);
      }
      for (const v of views) {
        let task = this.tasks.get(v.requestId);
        if (!task) { task = this.make(v.request); this.tasks.set(v.requestId, task); }
        this.accept(task, v);
      }
      // Missing originals remain retained; an empty catalogue is never proof
      // that a previously submitted request can be replaced.
      this.discovered = true; this.error = null;
    } catch { this.error = 'Preparation history is unavailable. Refresh it before starting another comparison.'; this.discovered = false; }
    finally { this.discovering = false; this.changed(); }
  }
  private make(r: PreparationRequest): PreparationTask { return { owner: this, integrityFailed: false, stopAfterAdmission: false, request: structuredClone(r), view: null, error: null, submitting: false, polling: false, stopping: false, stopRequested: false }; }
  start(input: Omit<PreparationRequest, 'id'>) {
    if (!this.canStart(input.candidate.projectId)) throw Error(unavailable);
    const r = request({ ...input, id: crypto.randomUUID() }), task = this.make(r);
    this.tasks.set(r.id, task); this.submit(task); return task;
  }
  private accept(task: PreparationTask, input: unknown) {
    try {
    const next = validatePreparation(input, task.request), old = task.view;
    if (old?.joined && !next.joined) return;
    if (old?.returned && !next.returned) return;
    if (old?.stopped && !next.stopped) return;
    if (old?.joined && (JSON.stringify(old.result) !== JSON.stringify(next.result) || old.error !== next.error || old.recoveryRequired !== next.recoveryRequired || old.historyOnly !== next.historyOnly)) throw Error(unavailable);
    task.view = next; if (next.joined) task.submitting = false; if (!task.integrityFailed) task.error = next.error; this.changed(); this.repeatQueuedStop(task);
    } catch (error) { task.integrityFailed = true; task.error = 'The original preparation returned conflicting or invalid evidence. It remains retained for recovery.'; this.changed(); throw error; }
  }
  private submit(task: PreparationTask) {
    if (task.submitting || task.polling || task.view?.joined || task.stopRequested || task.integrityFailed) return;
    task.submitting = true; this.changed();
    void Promise.resolve().then(() => this.call('submit_learning_evaluation_preparation', { request: structuredClone(task.request) }))
      .then(v => this.accept(task, v)).catch(() => { if (!task.view?.joined && !task.integrityFailed) task.error = unavailable; })
      .finally(() => { task.submitting = false; this.changed(); });
  }
  recover(id: string) { const task = this.tasks.get(id); if (task) this.submit(task); }
  async inspect(id: string) {
    const task = this.tasks.get(id); if (!task || task.polling) return;
    task.polling = true; this.changed();
    try { this.accept(task, await this.call('learning_evaluation_preparation_status', { requestId: id })); }
    catch { if (!task.view?.joined && !task.integrityFailed) task.error = unavailable; }
    finally { task.polling = false; this.changed(); }
  }
  private repeatQueuedStop(task: PreparationTask) {
    if (task.stopAfterAdmission && task.view && !task.stopping) {
      task.stopAfterAdmission = false;
      if (!task.view.stopped && !task.view.joined) this.stop(task.request.id);
    }
  }
  stop(id: string) {
    const task = this.tasks.get(id); if (!task || task.stopping || task.view?.joined) return;
    task.stopRequested = true; task.stopAfterAdmission ||= task.view === null; task.stopping = true; this.changed();
    void Promise.resolve().then(() => this.call('stop_learning_evaluation_preparation', { requestId: id })).catch(() => { if (!task.integrityFailed) task.error = 'Stop is unconfirmed. The original preparation remains retained.'; }).finally(() => { task.stopping = false; this.changed(); this.repeatQueuedStop(task); });
  }
}
