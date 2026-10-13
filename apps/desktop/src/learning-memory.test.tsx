import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { LearningCandidateRef, MemoryControl, MemoryMetadataRequest, MemoryMetadataView } from "@codeswitchos/shared";
import type { LearningApiOwner } from "./learning-owner";
import { MemoryOwner, validateMemoryView } from "./learning-memory-owner";
import { createLearningMemoryApi } from "./learning-memory-api";
import { LearningMemoryControls } from "./LearningMemoryControls";
import { LearningEvaluation } from "./features/learning/LearningEvaluation";
const id = (n: number) => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const project = { id: id(1), revision: 4, name: "Original project" };
const candidate: LearningCandidateRef = { projectId: project.id, proposalId: id(2), version: 1, candidateDigest: "a".repeat(64) };
const scope = { expectedProjectId: project.id, expectedProjectRevision: project.revision };
const request = (): MemoryMetadataRequest => ({ requestId: id(3), operation: { kind: "inspect", scope, candidate } });
const pending = (r: MemoryMetadataRequest): MemoryMetadataView => ({ requestId: r.requestId, project: project.id, stopped: false, returned: false, joined: false, recoveryRequired: false, result: null, error: null, publication: null });
const record = (original = id(9)): MemoryControl => ({ format: 1, revision: 1, original, project: project.id, proposal: candidate.proposalId, candidate, stage: { commandId: 'learning-command:original', eventId: id(8), eventSequence: 2, revision: 1 }, metadata: { hash: candidate.candidateDigest, size: 16 }, resources: [{ hash: candidate.candidateDigest, size: 16 }], selectionRevision: 3, selectionDigest: 'b'.repeat(64), lifecycleGeneration: 0, lifecycleRevision: 0, operation: { kind: 'disable' }, state: { status: 'disabled', pinned: false, supersededBy: null }, previousDigest: null, guards: [{ key: 'execution.authority.v1', expectedRevision: 2 }] });
const done = (r: MemoryMetadataRequest): MemoryMetadataView => ({ ...pending(r), returned: true, joined: true, publication: id(4), result: { kind: "view", value: { project: project.id, proposal: candidate.proposalId, record: null, selectionRevision: 3, unavailable: true, inferenceAvailable: false, omissions: ["No control is enabled by absence."] } } });
function deferred<T>() { let resolve!: (v: T) => void; let reject!: (e: Error) => void; const promise = new Promise<T>((ok, fail) => { resolve = ok; reject = fail; }); return { promise, resolve, reject }; }
function api() { return { transport: "native", submitLearningMemoryMetadata: vi.fn(async (r: MemoryMetadataRequest) => done(r)), getLearningMemoryMetadataStatus: vi.fn(), listLearningMemoryMetadata: vi.fn(async () => []), stopLearningMemoryMetadata: vi.fn(async () => undefined), acknowledgeLearningMemoryMetadata: vi.fn(async () => undefined) } as unknown as LearningApiOwner; }
afterEach(() => { cleanup(); vi.useRealTimers(); });
describe("memory original ownership", () => {
 it("automatically observes a pending original and acknowledges only joined publication", async () => {
  const a = api(), reply = deferred<MemoryMetadataView>(); let original!: MemoryMetadataRequest;
  a.submitLearningMemoryMetadata = vi.fn(async r => { original = r; return pending(r); });
  a.getLearningMemoryMetadataStatus = vi.fn(() => reply.promise);
  const owner = new MemoryOwner(a), completion = owner.warm(project, candidate);
  await waitFor(() => expect(a.getLearningMemoryMetadataStatus).toHaveBeenCalledWith(original.requestId));
  expect(owner.canStart).toBe(false); expect(a.acknowledgeLearningMemoryMetadata).not.toHaveBeenCalled();
  reply.resolve(done(original)); await completion;
  expect(owner.canStart).toBe(true); expect(owner.inspected?.value.selectionRevision).toBe(3);
  expect(a.submitLearningMemoryMetadata).toHaveBeenCalledTimes(1);
  expect(a.acknowledgeLearningMemoryMetadata).toHaveBeenCalledWith(original.requestId, id(4));
 });
 it("recovers a lost submit reply by status without another write", async () => {
  const a = api(); let original!: MemoryMetadataRequest;
  a.submitLearningMemoryMetadata = vi.fn(async r => { original = r; throw Error("lost reply"); });
  a.getLearningMemoryMetadataStatus = vi.fn(async () => done(original));
  const owner = new MemoryOwner(a); await owner.warm(project, candidate);
  expect(a.submitLearningMemoryMetadata).toHaveBeenCalledTimes(1); expect(owner.task?.acknowledged).toBe(true);
 });
 it("Stop stays independent while original status is blocked", async () => {
  const a = api(), reply = deferred<MemoryMetadataView>(); let original!: MemoryMetadataRequest;
  a.submitLearningMemoryMetadata = vi.fn(async r => { original = r; return pending(r); }); a.getLearningMemoryMetadataStatus = vi.fn(() => reply.promise);
  const owner = new MemoryOwner(a), completion = owner.warm(project, candidate).catch(e => e);
  await waitFor(() => expect(a.getLearningMemoryMetadataStatus).toHaveBeenCalled()); owner.stop();
  expect(a.stopLearningMemoryMetadata).toHaveBeenCalledWith(original.requestId); expect(owner.canStart).toBe(false);
  reply.resolve({ ...done(original), stopped: true }); expect(await completion).toBeInstanceOf(Error);
  expect(a.submitLearningMemoryMetadata).toHaveBeenCalledTimes(1);
 });
 it("keeps a wrong-project result unresolved without acknowledgment", async () => {
  const a = api(); a.submitLearningMemoryMetadata = vi.fn(async r => ({ ...done(r), project: id(99) })); a.getLearningMemoryMetadataStatus = vi.fn(async () => { throw Error("original retained"); });
  const owner = new MemoryOwner(a); owner.start(project, request().operation);
  await waitFor(() => expect(owner.task?.error).toBeTruthy());
  expect(owner.inspected).toBeNull(); expect(owner.canStart).toBe(false); expect(a.acknowledgeLearningMemoryMetadata).not.toHaveBeenCalled();
 });
 it("does not adopt a replacement native transport's original result", async () => {
  const a = api(), reply = deferred<MemoryMetadataView>(); let original!: MemoryMetadataRequest;
  a.submitLearningMemoryMetadata = vi.fn(async r => { original = r; return pending(r); });
  const originalStatus = vi.fn(() => reply.promise); a.getLearningMemoryMetadataStatus = originalStatus;
  const owner = new MemoryOwner(a); owner.start(project, request().operation);
  await waitFor(() => expect(originalStatus).toHaveBeenCalled());
  a.getLearningMemoryMetadataStatus = vi.fn(async () => done(original));
  reply.resolve(done(original));
  await waitFor(() => expect(owner.task?.error).toBeTruthy());
  expect(owner.inspected).toBeNull(); expect(a.acknowledgeLearningMemoryMetadata).not.toHaveBeenCalled();
  owner.stop(); expect(a.stopLearningMemoryMetadata).toHaveBeenCalledWith(original.requestId);
 });
 it("never uses an acknowledged inspection with a replacement native source", async () => {
  const a = api(), owner = new MemoryOwner(a); await owner.warm(project, candidate);
  expect(owner.currentInspection(project, candidate)?.selectionRevision).toBe(3);
  const replacement = vi.fn(async (r: MemoryMetadataRequest) => done(r)); a.submitLearningMemoryMetadata = replacement;
  expect(owner.currentInspection(project, candidate)).toBeNull();
  await expect(owner.change(project, candidate, { kind: "disable" })).rejects.toThrow('Inspect');
  expect(replacement).not.toHaveBeenCalled();
 });
 it("retains joined result while acknowledgment is blocked", async () => {
  const a = api(), acknowledgment = deferred<void>(); a.acknowledgeLearningMemoryMetadata = vi.fn(() => acknowledgment.promise);
  const owner = new MemoryOwner(a), completion = owner.warm(project, candidate);
  await waitFor(() => expect(owner.task?.view?.joined).toBe(true));
  expect(owner.inspected?.value.project).toBe(project.id); expect(owner.canStart).toBe(false);
  acknowledgment.resolve(); await completion; expect(owner.canStart).toBe(true);
 });
 it("rejects altered control, revision and resource identities", () => {
  const r = request(); const valid = done(r); if (valid.result?.kind !== 'view') throw Error(); valid.result.value.record = record(); valid.result.value.unavailable = false;
  expect(validateMemoryView(valid, r).result).toEqual(valid.result);
  for (const mutation of [(v: MemoryControl) => { v.candidate.projectId = id(44); }, (v: MemoryControl) => { v.revision = 0; }, (v: MemoryControl) => { v.resources.push(v.resources[0]); }, (v: MemoryControl) => { v.state.pinned = true; }]) {
   const changed = structuredClone(valid); if (changed.result?.kind !== 'view' || !changed.result.value.record) throw Error(); mutation(changed.result.value.record);
   expect(() => validateMemoryView(changed, r)).toThrow();
  }
 });
 it("does not display a retained result as another project's memory", async () => {
  const a = api(); const mounted = render(<LearningMemoryControls api={a} project={project} candidate={candidate}/>);
  fireEvent.click(screen.getByRole('button', { name: 'Inspect memory controls' }));
  await screen.findByText('No authenticated control is available. Choose an explicit change to establish one.');
  mounted.rerender(<LearningMemoryControls api={a} project={{ ...project, id: id(90) }} candidate={{ ...candidate, projectId: id(90) }}/>);
  expect(screen.queryByRole('button', { name: 'Enable reviewed memory' })).toBeNull();
 });
 it("warms exact native sources before the evaluation preparation call", async () => {
  const warm = deferred<void>(); const beforePrepare = vi.fn(() => warm.promise);
  const call = vi.fn(async (command: string) => { if (command === 'get_learning_evaluations') return { evaluations: [], active: { revision: 1, selected: null, canRollback: false } }; if (command === 'learning_evaluation_preparation_tasks') return []; throw Error('intent held'); });
  render(<LearningEvaluation projectId={project.id} candidate={candidate} call={call as never} beforePrepare={beforePrepare}/>);
  fireEvent.change(screen.getByLabelText('Evaluation task'), { target: { value: 'Test exact memory' } }); await waitFor(() => expect(screen.getByRole('button', { name: 'Prepare comparison' })).not.toBeDisabled()); fireEvent.click(screen.getByRole('button', { name: 'Prepare comparison' }));
  expect(beforePrepare).toHaveBeenCalledTimes(1); expect(call.mock.calls.some(([c]) => c === 'submit_learning_evaluation_preparation')).toBe(false);
  await act(async () => { warm.resolve(); });
  await waitFor(() => expect(call.mock.calls.some(([c]) => c === 'submit_learning_evaluation_preparation')).toBe(true));
 });
 it("maps native commands exactly and has no browser inference fallback", async () => {
  const invoke = vi.fn(async (_command: string, _args?: Record<string, unknown>) => undefined), bridge = createLearningMemoryApi(invoke as never), r = request();
  await bridge.submitLearningMemoryMetadata(r); await bridge.getLearningMemoryMetadataStatus(r.requestId); await bridge.stopLearningMemoryMetadata(r.requestId); await bridge.acknowledgeLearningMemoryMetadata(r.requestId, id(4));
  expect(invoke.mock.calls.map(c => c[0])).toEqual(['submit_learning_memory_metadata', 'learning_memory_metadata_status', 'stop_learning_memory_metadata', 'acknowledge_learning_memory_metadata']);
  await expect(createLearningMemoryApi(null).submitLearningMemoryMetadata(r)).rejects.toThrow('native');
 });
});
