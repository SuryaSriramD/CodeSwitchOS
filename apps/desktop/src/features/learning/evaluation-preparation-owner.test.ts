import { describe, expect, it, vi } from 'vitest';
import { PreparationOwner, validatePreparation, type EvaluationCall, type PreparationRequest, type PreparationView } from './evaluation-preparation-owner';
import type { Evaluation } from './LearningEvaluation';
const id = (n: number) => `00000000-0000-4000-8000-${n.toString().padStart(12, '0')}`;
const candidate = { projectId: id(1), proposalId: id(2), version: 1, candidateDigest: 'a'.repeat(64) };
const input = { candidate, objective: 'Verify the original output', provider: 'codex' as const };
function pending(request: PreparationRequest): PreparationView { return { requestId: request.id, project: candidate.projectId, request, stopped: false, returned: false, joined: false, recoveryRequired: false, historyOnly: false, result: null, error: null }; }
function done(request: PreparationRequest): PreparationView {
  const result: Evaluation = { id: request.id, projectId: candidate.projectId, candidate, objective: request.objective, provider: request.provider, title: 'Fixture', phase: 'prepared', message: 'Review exact inputs', reviewDigest: 'b'.repeat(64), baselineDigest: 'c'.repeat(64), frozenContextDigest: 'd'.repeat(64), baselineContext: 'Original', candidateContext: 'Candidate', checks: [], arms: (['baseline', 'candidate'] as const).map((arm, index) => ({ arm, runId: id(10 + index), phase: 'prepared', runtime: null, model: null, output: '', outputDigest: null, checks: [] })) };
  return { ...pending(request), returned: true, joined: true, result };
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
const tick = () => new Promise<void>(resolve => setTimeout(resolve, 0));
describe('retained evaluation preparation', () => {
  it('keeps a lost submission reply on the same original and recovers using status without resubmission', async () => {
    let original!: PreparationRequest;
    const call = vi.fn(async (name: string, args?: Record<string, unknown>) => {
      if (name === 'learning_evaluation_preparation_tasks') return [];
      if (name === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; throw Error('lost reply'); }
      if (name === 'learning_evaluation_preparation_status') { expect(args).toEqual({ requestId: original.id }); return done(original); }
      throw Error(name);
    });
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    const task = owner.start(input); await tick();
    expect(owner.canStart(candidate.projectId)).toBe(false);
    expect(() => owner.start(input)).toThrow();
    await owner.inspect(task.request.id);
    expect(task.view?.result?.id).toBe(original.id);
    expect(call.mock.calls.filter(([name]) => name === 'submit_learning_evaluation_preparation')).toHaveLength(1);
  });
  it('discovers originals across renderer remount and never treats missing catalogue entries as permission to replace them', async () => {
    const original = { ...input, id: id(20) }; let catalogue = [pending(original)];
    const call = vi.fn(async () => catalogue);
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    expect(owner.forProject(candidate.projectId)[0].request).toEqual(original);
    expect(owner.canStart(candidate.projectId)).toBe(false);
    catalogue = []; await owner.discover();
    expect(owner.tasks.has(original.id)).toBe(true);
    expect(owner.canStart(candidate.projectId)).toBe(false);
    expect(call.mock.calls).toHaveLength(2);
  });
  it('preserves the original negative Stop port during a pending submission and does not infer settlement', async () => {
    const reply = deferred<PreparationView>(); let original!: PreparationRequest;
    const call = vi.fn(async (name: string, args?: Record<string, unknown>) => {
      if (name === 'learning_evaluation_preparation_tasks') return [];
      if (name === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; return reply.promise; }
      if (name === 'stop_learning_evaluation_preparation') { expect(args).toEqual({ requestId: original.id }); return; }
      throw Error(name);
    });
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    const task = owner.start(input); owner.stop(task.request.id); await tick();
    expect(task.stopRequested).toBe(true); expect(owner.canStart(candidate.projectId)).toBe(false);
    reply.resolve({ ...pending(original), stopped: true }); await tick();
    expect(task.view?.stopped).toBe(true); expect(task.view?.joined).toBe(false);
    expect(owner.canStart(candidate.projectId)).toBe(false);
  });
  it('rejects foreign originals, changed payloads, pre-join output and an empty claimed terminal result', () => {
    const r = { ...input, id: id(21) }, v = done(r);
    for (const bad of [ { ...v, requestId: id(22) }, { ...v, project: id(23) }, { ...v, request: { ...r, objective: 'Changed' } }, { ...v, joined: false }, { ...v, result: null }, { ...v, result: { ...v.result, id: id(24) } } ]) expect(() => validatePreparation(bad, r)).toThrow();
  });
  it('keeps a joined result when an older pending status arrives and rejects a changed terminal body', async () => {
    const r = { ...input, id: id(25) }; let status = pending(r);
    const call = vi.fn(async (name: string) => name === 'learning_evaluation_preparation_tasks' ? [done(r)] : status);
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    const original = owner.tasks.get(r.id)!.view!;
    await owner.inspect(r.id); expect(owner.tasks.get(r.id)!.view).toEqual(original);
    status = { ...done(r), result: { ...done(r).result!, candidateContext: 'Replaced' } };
    await owner.inspect(r.id); expect(owner.tasks.get(r.id)!.view).toEqual(original);
  });
  it('keeps original ports separate when the invocation source changes', async () => {
    const first = vi.fn(async () => [pending({ ...input, id: id(26) })]);
    const second = vi.fn(async () => []);
    const a = new PreparationOwner(first as EvaluationCall), b = new PreparationOwner(second as EvaluationCall);
    await a.discover(); await b.discover(); b.retainPrevious(a); b.forProject(candidate.projectId)[0].owner.stop(id(26)); await tick();
    expect(second).toHaveBeenCalledTimes(1);
    expect(first).toHaveBeenLastCalledWith('stop_learning_evaluation_preparation', { requestId: id(26) });
    expect(a.canStart(candidate.projectId)).toBe(false); expect(b.canStart(candidate.projectId)).toBe(false);
  });

  it('observes completed status while the original submit promise never returns', async () => {
    let original!: PreparationRequest;
    const call = vi.fn((name: string, args?: Record<string, unknown>) => {
      if (name === 'learning_evaluation_preparation_tasks') return Promise.resolve([]);
      if (name === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; return new Promise(() => {}); }
      if (name === 'learning_evaluation_preparation_status') return Promise.resolve(done(original));
      throw Error(name);
    });
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    const task = owner.start(input); await tick();
    expect(task.submitting).toBe(true); await owner.inspect(task.request.id);
    expect(task.view?.joined).toBe(true); expect(owner.canStart(candidate.projectId)).toBe(true);
    expect(call.mock.calls.filter(([name]) => name === 'submit_learning_evaluation_preparation')).toHaveLength(1);
  });
  it('replays only the requested negative Stop once after the same original admission is observed', async () => {
    const submit = deferred<PreparationView>(), firstStop = deferred<unknown>(); let original!: PreparationRequest, stops = 0;
    const call = vi.fn((name: string, args?: Record<string, unknown>) => {
      if (name === 'learning_evaluation_preparation_tasks') return Promise.resolve([]);
      if (name === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; return submit.promise; }
      if (name === 'stop_learning_evaluation_preparation') { expect(args).toEqual({ requestId: original.id }); return ++stops === 1 ? firstStop.promise : Promise.resolve(); }
      if (name === 'learning_evaluation_preparation_status') return Promise.resolve(pending(original));
      throw Error(name);
    });
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover();
    const task = owner.start(input); owner.stop(task.request.id); await tick();
    await owner.inspect(task.request.id); expect(stops).toBe(1);
    firstStop.resolve(undefined); await tick(); await tick(); expect(stops).toBe(2);
    submit.resolve(pending(original)); await tick(); await owner.inspect(task.request.id); expect(stops).toBe(2);
    owner.recover(task.request.id); await tick();
    expect(call.mock.calls.filter(([name]) => name === 'submit_learning_evaluation_preparation')).toHaveLength(1);
  });
  it('retains bounded originals when disjoint catalogue replies would exceed eight', async () => {
    let views = Array.from({ length: 8 }, (_, i) => pending({ ...input, id: id(100 + i) }));
    const owner = new PreparationOwner((async () => views) as EvaluationCall); await owner.discover();
    views = [pending({ ...input, id: id(200) })]; await owner.discover();
    expect(owner.tasks.size).toBe(8); expect(owner.tasks.has(id(200))).toBe(false); expect(owner.discovered).toBe(false);
    const replacement = new PreparationOwner((async () => views) as EvaluationCall); replacement.retainPrevious(owner); await replacement.discover();
    expect(replacement.tasks.size).toBe(0); expect(replacement.forProject(candidate.projectId)).toHaveLength(8); expect(replacement.canStart(candidate.projectId)).toBe(false);
  });
  it('keeps the exact terminal body but blocks new work after conflicting or malformed evidence', async () => {
    const r = { ...input, id: id(210) }; let status: unknown = { ...done(r), historyOnly: true };
    const owner = new PreparationOwner((async (name: string) => name === 'learning_evaluation_preparation_tasks' ? [done(r)] : status) as EvaluationCall);
    await owner.discover(); const task = owner.tasks.get(r.id)!;
    await owner.inspect(r.id); expect(task.integrityFailed).toBe(true); expect(task.view?.historyOnly).toBe(false); expect(owner.canStart(candidate.projectId)).toBe(false);
    status = done(r); await owner.inspect(r.id); expect(task.integrityFailed).toBe(true); expect(owner.canStart(candidate.projectId)).toBe(false);
  });
  it('retains status and Stop recovery when a source port throws synchronously', async () => {
    let original!: PreparationRequest;
    const call = vi.fn((name: string, args?: Record<string, unknown>) => {
      if (name === 'learning_evaluation_preparation_tasks') return Promise.resolve([]);
      if (name === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; throw Error('synchronous source loss'); }
      if (name === 'stop_learning_evaluation_preparation') throw Error('synchronous negative reply loss');
      if (name === 'learning_evaluation_preparation_status') return Promise.resolve({ ...pending(original), stopped: true });
      throw Error(name);
    });
    const owner = new PreparationOwner(call as EvaluationCall); await owner.discover(); const task = owner.start(input); await tick();
    expect(task.submitting).toBe(false); owner.stop(task.request.id); await tick(); expect(task.stopping).toBe(false);
    await owner.inspect(task.request.id); expect(task.view?.stopped).toBe(true); expect(task.view?.joined).toBe(false); expect(owner.canStart(candidate.projectId)).toBe(false);
  });
  it('requires exact historical provenance and caps the complete native result before retention', () => {
    const r = { ...input, id: id(220) }, historical = { ...done(r), historyOnly: true };
    expect(validatePreparation(historical, r).historyOnly).toBe(true);
    const { historyOnly: _omitted, ...missing } = done(r);
    expect(() => validatePreparation(missing, r)).toThrow();
    expect(() => validatePreparation({ ...pending(r), historyOnly: true }, r)).toThrow();
    expect(() => validatePreparation({ ...historical, result: { ...historical.result, extraRetainedBytes: 'x'.repeat(1024 * 1024) } }, r)).toThrow();
  });

  it('accepts an exact native 1 MiB result and rejects one byte beyond it', () => {
    const r = { ...input, id: id(230) }, v = done(r);
    const result = { ...v.result!, reservedMetadata: { nullValue: null, flag: true, flags: [false, true, null] }, padding: '' };
    const size = new TextEncoder().encode(JSON.stringify(result)).length;
    result.padding = 'x'.repeat(1024 * 1024 - size);
    expect(new TextEncoder().encode(JSON.stringify(result)).length).toBe(1024 * 1024);
    expect(() => validatePreparation({ ...v, result }, r)).not.toThrow();
    result.padding += 'x'; expect(() => validatePreparation({ ...v, result }, r)).toThrow();
  });
  it('keeps new preparations disabled while a historical original is running or awaiting checks', async () => {
    for (const phase of ['running', 'awaitingChecks', 'recoveryRequired', 'inconclusive']) {
      const r = { ...input, id: crypto.randomUUID() }, v = done(r);
      const owner = new PreparationOwner((async () => [{ ...v, historyOnly: true, result: { ...v.result!, phase } }]) as EvaluationCall);
      await owner.discover(); expect(owner.canStart(candidate.projectId)).toBe(false);
    }
  });
});
