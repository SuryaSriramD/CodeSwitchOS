import type { LearningMemoryApi, LearningCandidateRef, MemoryControl, MemoryHistory, MemoryMetadataOperation, MemoryMetadataRequest, MemoryMetadataView, MemoryOperation, MemoryView } from "@codeswitchos/shared";
import type { LearningApiOwner, LearningProject } from "./learning-owner";
import { learningRef, sameLearning } from "./learning-validation";
const unavailable = "The original memory-control result is unavailable. Inspect the same request before another change.";
const uuid = (v: unknown): v is string => typeof v === "string" && /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/.test(v) && !/^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(v);
const number = (v: unknown, min = 0): v is number => Number.isSafeInteger(v) && (v as number) >= min;
const hash = (v: unknown) => typeof v === "string" && /^[0-9a-f]{64}$/.test(v);
const object = (v: unknown): Record<string, unknown> => { if (!v || typeof v !== "object" || Array.isArray(v)) throw Error(unavailable); return v as Record<string, unknown>; };
const keys = (v: Record<string, unknown>, expected: string[]) => { if (Object.keys(v).length !== expected.length || expected.some(k => !Object.hasOwn(v, k))) throw Error(unavailable); };
function operation(v: unknown) { const x = object(v); if (x.kind === "rollback") { keys(x, ["kind", "revision"]); if (!number(x.revision, 1)) throw Error(unavailable); } else if (x.kind === "supersede") { keys(x, ["kind", "replacement"]); learningRef(x.replacement); } else { keys(x, ["kind"]); if (!["enable", "disable", "pin", "unpin", "reject", "expire", "delete"].includes(String(x.kind))) throw Error(unavailable); } }
function control(value: unknown, candidate: LearningCandidateRef): MemoryControl {
 const v = object(value), c = learningRef(v.candidate), state = object(v.state), stage = object(v.stage), metadata = object(v.metadata);
 keys(v, ["format", "revision", "original", "project", "proposal", "candidate", "stage", "metadata", "resources", "selectionRevision", "selectionDigest", "lifecycleGeneration", "lifecycleRevision", "operation", "state", "previousDigest", "guards"]);
 keys(state, ["status", "pinned", "supersededBy"]); keys(stage, ["commandId", "eventId", "eventSequence", "revision"]); keys(metadata, ["hash", "size"]);
 if (v.format !== 1 || !number(v.revision, 1) || !uuid(v.original) || v.project !== candidate.projectId || v.proposal !== candidate.proposalId || c.projectId !== candidate.projectId || c.proposalId !== candidate.proposalId
   || !number(v.selectionRevision, 1) || !hash(v.selectionDigest) || !number(v.lifecycleGeneration) || !number(v.lifecycleRevision) || !["enabled", "disabled", "rejected", "expired", "deleted", "superseded"].includes(String(state.status)) || typeof state.pinned !== "boolean"
   || typeof stage.commandId !== "string" || stage.commandId.length > 256 || !uuid(stage.eventId) || !number(stage.eventSequence, 1) || !number(stage.revision, 1) || !hash(metadata.hash) || !number(metadata.size)
   || (v.previousDigest !== null && !hash(v.previousDigest)) || (v.revision === 1) !== (v.previousDigest === null) || !Array.isArray(v.resources) || v.resources.length > 35 || !Array.isArray(v.guards) || v.guards.length > 16) throw Error(unavailable);
 if (state.supersededBy !== null) { const replacement = learningRef(state.supersededBy); if (replacement.projectId !== c.projectId || state.status !== "superseded") throw Error(unavailable); }
 else if (state.status === "superseded") throw Error(unavailable);
 if (state.pinned && state.status !== "enabled") throw Error(unavailable);
 let previous = "";
 for (const item of v.resources) { const resource = object(item); keys(resource, ["hash", "size"]); if (!hash(resource.hash) || !number(resource.size) || String(resource.hash) <= previous) throw Error(unavailable); previous = String(resource.hash); }
 previous = "";
 for (const item of v.guards) { const guard = object(item); keys(guard, ["key", "expectedRevision"]); if (typeof guard.key !== "string" || guard.key.length > 512 || guard.key <= previous || !number(guard.expectedRevision)) throw Error(unavailable); previous = guard.key; }
 operation(v.operation);
 return value as MemoryControl;
}
export function validateMemoryView(value: unknown, request: MemoryMetadataRequest): MemoryMetadataView {
 const v = object(value), op = request.operation, c = op.kind === "change" ? op.request.candidate : op.candidate;
 keys(v, ["requestId", "project", "stopped", "returned", "joined", "recoveryRequired", "result", "error", "publication"]);
 if (v.requestId !== request.requestId || v.project !== c.projectId || ["stopped", "returned", "joined", "recoveryRequired"].some(k => typeof v[k] !== "boolean") || (v.joined && !v.returned) || (v.recoveryRequired && !v.returned)
  || (v.error !== null && (typeof v.error !== "string" || v.error.length > 16384)) || (v.publication !== null && !uuid(v.publication)) || (!v.joined && (v.result !== null || v.error !== null || v.publication !== null)) || (v.joined && (!v.publication || (v.result === null) === (v.error === null)))) throw Error(unavailable);
 if (v.result !== null) {
  const result = object(v.result), data = object(result.value); keys(result, ["kind", "value"]);
  if (data.project !== c.projectId || data.proposal !== c.proposalId) throw Error(unavailable);
  if (op.kind === "history") {
   keys(data, ["project", "proposal", "currentRevision", "nextBefore", "records", "historicalDataOnly"]);
   if (result.kind !== "history" || !number(data.currentRevision, 1) || data.historicalDataOnly !== true || !Array.isArray(data.records) || data.records.length > op.limit || (data.nextBefore !== null && !number(data.nextBefore, 1))) throw Error(unavailable);
   const upper = op.before ?? data.currentRevision + 1;
   if (upper > data.currentRevision + 1 || data.records.length !== Math.min(upper - 1, op.limit)) throw Error(unavailable);
   data.records.forEach((r, i) => { if (control(r, c).revision !== upper - i - 1) throw Error(unavailable); });
   const remaining = upper - data.records.length - 1;
   if (data.nextBefore !== (remaining > 0 ? remaining + 1 : null)) throw Error(unavailable);
  } else {
   keys(data, ["project", "proposal", "record", "selectionRevision", "unavailable", "inferenceAvailable", "omissions"]);
   if (result.kind !== "view" || data.unavailable !== (data.record === null) || data.inferenceAvailable !== false || !Array.isArray(data.omissions) || data.omissions.length > 32 || data.omissions.some(x => typeof x !== "string" || x.length > 16384) || (op.kind === "inspect" ? !number(data.selectionRevision, 1) : data.selectionRevision !== null)) throw Error(unavailable);
   const saved = data.record === null ? null : control(data.record, c);
   if (op.kind === "change" && (!saved || saved.original !== op.request.original || saved.revision !== op.request.expectedRevision + 1 || saved.selectionRevision !== op.request.expectedSelectionRevision || !sameLearning(saved.candidate, c) || !sameLearning(saved.operation, op.request.operation))) throw Error(unavailable);
   if (op.kind === "original" && saved && saved.original !== op.original) throw Error(unavailable);
  }
 }
 return structuredClone(value) as MemoryMetadataView;
}
export interface MemoryTask { port: LearningMemoryApi; source: unknown[]; project: LearningProject; request: MemoryMetadataRequest; view: MemoryMetadataView | null; error: string | null; submitting: boolean; polling: boolean; observing: boolean; stopping: boolean; stopRequested: boolean; acknowledging: boolean; acknowledged: boolean }
const source = (api: LearningApiOwner) => [api.transport, api.submitLearningMemoryMetadata, api.getLearningMemoryMetadataStatus, api.listLearningMemoryMetadata, api.stopLearningMemoryMetadata, api.acknowledgeLearningMemoryMetadata];
const owners = new WeakMap<LearningApiOwner, MemoryOwner>();
export function memoryOwner(api: LearningApiOwner) { let owner = owners.get(api); if (!owner) { owner = new MemoryOwner(api); owners.set(api, owner); } return owner; }
export class MemoryOwner {
 private listeners = new Set<() => void>(); private revision = 0;
 task: MemoryTask | null = null;
 inspected: { source: unknown[]; project: LearningProject; candidate: LearningCandidateRef; value: MemoryView } | null = null;
 history: { source: unknown[]; project: LearningProject; candidate: LearningCandidateRef; value: MemoryHistory } | null = null;
 lastChange: MemoryControl | null = null;
 constructor(readonly api: LearningApiOwner) {}
 subscribe = (fn: () => void) => { this.listeners.add(fn); return () => { this.listeners.delete(fn); }; };
 snapshot = () => this.revision;
 private changed() { this.revision++; this.listeners.forEach(f => f()); }
 private sameSource(selected: unknown[]) { const current = source(this.api); return current.length === selected.length && current.every((v, i) => v === selected[i]); }
 currentInspection(project: LearningProject, candidate: LearningCandidateRef) { const value = this.inspected; return value && this.sameSource(value.source) && sameLearning(value.project, project) && sameLearning(value.candidate, candidate) ? value.value : null; }
 currentHistory(project: LearningProject, candidate: LearningCandidateRef) { const value = this.history; return value && this.sameSource(value.source) && sameLearning(value.project, project) && sameLearning(value.candidate, candidate) ? value.value : null; }
 get available() { return this.api.transport === "native" && [this.api.submitLearningMemoryMetadata, this.api.getLearningMemoryMetadataStatus, this.api.stopLearningMemoryMetadata, this.api.acknowledgeLearningMemoryMetadata].every(f => typeof f === "function"); }
 get canStart() { const t = this.task; return this.available && (!t || (t.acknowledged && !t.submitting && !t.polling && !t.observing && !t.stopping)); }
 start(project: LearningProject, op: MemoryMetadataOperation): MemoryTask {
  const scope = op.kind === "change" ? op.request.scope : op.scope;
  if (!this.canStart || scope.expectedProjectId !== project.id || scope.expectedProjectRevision !== project.revision) throw Error(unavailable);
  const task: MemoryTask = { port: { submitLearningMemoryMetadata: this.api.submitLearningMemoryMetadata!, getLearningMemoryMetadataStatus: this.api.getLearningMemoryMetadataStatus!, listLearningMemoryMetadata: this.api.listLearningMemoryMetadata!, stopLearningMemoryMetadata: this.api.stopLearningMemoryMetadata!, acknowledgeLearningMemoryMetadata: this.api.acknowledgeLearningMemoryMetadata! }, source: source(this.api), project: { ...project }, request: { requestId: crypto.randomUUID(), operation: structuredClone(op) }, view: null, error: null, submitting: false, polling: false, observing: false, stopping: false, stopRequested: false, acknowledging: false, acknowledged: false };
  this.task = task; this.submit(task); return task;
 }
 private accept(task: MemoryTask, input: unknown) {
  if (source(this.api).some((value, i) => value !== task.source[i])) { this.inspected = null; this.history = null; throw Error("Native source changed. The original memory request remains retained."); }
  const next = validateMemoryView(input, task.request);
  if (this.task !== task || task.acknowledged) return;
  if (task.view?.joined && !next.joined) return;
  if (task.view?.joined && (!sameLearning(task.view.result, next.result) || task.view.error !== next.error || task.view.publication !== next.publication || task.view.recoveryRequired !== next.recoveryRequired)) throw Error(unavailable);
  if (task.view?.stopped && !next.stopped) return;
  task.view = next; task.error = next.error;
  const op = task.request.operation, c = op.kind === "change" ? op.request.candidate : op.candidate;
  if (next.result?.kind === "view" && op.kind === "inspect") this.inspected = { source: [...task.source], project: task.project, candidate: c, value: next.result.value };
  if (next.result?.kind === "history") this.history = { source: [...task.source], project: task.project, candidate: c, value: next.result.value };
  if (next.result?.kind === "view" && op.kind === "change") { this.lastChange = next.result.value.record; this.inspected = null; }
  this.changed(); if (next.joined && !next.recoveryRequired) this.ack(task);
 }
 private submit(task: MemoryTask) {
  if (task.submitting || task.acknowledged || !this.available) return;
  task.submitting = true; this.changed();
  void task.port.submitLearningMemoryMetadata(structuredClone(task.request)).then(v => this.accept(task, v)).catch(() => { if (!task.view?.joined) task.error = unavailable; }).finally(() => { task.submitting = false; this.changed(); this.observe(task); });
 }
 recoverOriginal() { const task = this.task; if (task && !task.view?.joined && !task.polling && !task.observing) this.submit(task); }
 private observe(task: MemoryTask) {
  if (this.task !== task || task.observing || task.acknowledged || task.view?.joined) return;
  task.observing = true; this.changed();
  const timer = setTimeout(() => { if (!task.view?.joined) { task.observing = false; task.error = "This original request is still unresolved. Inspect its status or request Stop."; this.changed(); } }, 10_000);
  void (async () => { try { for (let i = 0; i < 40 && this.task === task && task.observing && !task.view?.joined; i++) { if (!await this.poll(task)) break; if (!task.view?.joined && task.observing) await new Promise(r => setTimeout(r, 250)); } } finally { clearTimeout(timer); task.observing = false; this.changed(); } })();
 }
 inspectOriginal() { if (this.task) void this.poll(this.task); }
 private async poll(task: MemoryTask) { if (this.task !== task || task.polling || task.acknowledged) return false; task.polling = true; this.changed(); try { this.accept(task, await task.port.getLearningMemoryMetadataStatus(task.request.requestId)); return true; } catch { task.error = unavailable; return false; } finally { task.polling = false; this.changed(); } }
 stop() { const task = this.task; if (!task || task.stopping || task.acknowledged) return; task.stopRequested = true; task.stopping = true; this.changed(); void task.port.stopLearningMemoryMetadata(task.request.requestId).catch(() => { task.error = "Stop could not be confirmed; the original request remains retained."; }).finally(() => { task.stopping = false; this.changed(); }); }
 acknowledge() { if (this.task) this.ack(this.task); }
 private ack(task: MemoryTask) { const v = task.view; if (!v?.joined || !v.publication || v.recoveryRequired || task.acknowledging || task.acknowledged) return; task.acknowledging = true; this.changed(); void task.port.acknowledgeLearningMemoryMetadata(task.request.requestId, v.publication).then(() => { task.acknowledged = true; }).catch(() => { task.error = "Result retained; native acknowledgment is unresolved."; }).finally(() => { task.acknowledging = false; this.changed(); }); }
 private async finished(task: MemoryTask): Promise<MemoryMetadataView> {
  return new Promise((resolve, reject) => {
   let unsubscribe = () => {};
   const timer = setTimeout(() => { unsubscribe(); reject(Error(unavailable)); }, 12_000);
   const inspect = () => { if (this.task !== task) { clearTimeout(timer); unsubscribe(); reject(Error(unavailable)); } else if (task.acknowledged && !task.submitting && !task.polling && !task.observing) { clearTimeout(timer); unsubscribe(); if (task.error || task.stopRequested || !task.view?.result || !this.sameSource(task.source)) reject(Error(task.error ?? "Inspection stopped.")); else resolve(task.view); } };
   unsubscribe = this.subscribe(inspect); inspect();
  });
 }
 async warm(project: LearningProject, candidate: LearningCandidateRef) {
  const task = this.start(project, { kind: "inspect", scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, candidate });
  await this.finished(task);
 }
 async change(project: LearningProject, candidate: LearningCandidateRef, operation: MemoryOperation) {
  const read = this.inspected;
  if (!read || !this.sameSource(read.source) || !sameLearning(read.project, project) || !sameLearning(read.candidate, candidate) || read.value.selectionRevision === null) throw Error("Inspect this memory's current version before changing it.");
  const task = this.start(project, { kind: "change", request: { original: crypto.randomUUID(), scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, candidate, expectedRevision: read.value.record?.revision ?? 0, expectedSelectionRevision: read.value.selectionRevision, operation } });
  await this.finished(task);
  // An acknowledged change is historical. Refresh through a distinct read-only original.
  await this.warm(project, candidate);
 }
 loadHistory(project: LearningProject, candidate: LearningCandidateRef, before: number | null = null) { return this.start(project, { kind: "history", scope: { expectedProjectId: project.id, expectedProjectRevision: project.revision }, candidate, before, limit: 20 }); }
}
