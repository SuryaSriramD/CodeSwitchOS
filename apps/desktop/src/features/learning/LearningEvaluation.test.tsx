import { render, screen, fireEvent, waitFor, act } from '@testing-library/react';
import { describe, it, expect, vi } from 'vitest';
import { LearningEvaluation, type Evaluation } from './LearningEvaluation';
import type { PreparationRequest, PreparationView } from './evaluation-preparation-owner';
const candidate = { projectId: 'project-1', proposalId: 'proposal-1', version: 1, candidateDigest: 'candidate-digest' };
const active = { revision: 4, selected: null, canRollback: false };
const prepared: Evaluation = { id: 'evaluation-1', projectId: 'project-1', candidate, title: 'A useful instruction', objective: 'Verify output', provider: 'codex', reviewDigest: 'exact-review', baselineDigest: 'immutable-baseline', frozenContextDigest: 'frozen', baselineContext: 'Shared frozen instructions', candidateContext: 'Only the candidate gets this instruction', checks: [{ title: 'Output check', program: '/bin/sh', args: ['-c', 'test -f result.txt'], relativeCwd: '.', timeoutMs: 5000 }], arms: (['baseline', 'candidate'] as const).map(arm => ({ arm, phase: 'prepared', runId: `run-${arm}`, runtime: null, model: null, output: '', outputDigest: null, checks: [] })), phase: 'prepared', message: 'Review exact inputs' };
const request = (): PreparationRequest => ({ id: crypto.randomUUID(), candidate, objective: prepared.objective, provider: 'codex' });
function pending(r: PreparationRequest): PreparationView { return { requestId: r.id, project: r.candidate.projectId, request: r, stopped: false, returned: false, joined: false, recoveryRequired: false, historyOnly: false, result: null, error: null }; }
function done(r: PreparationRequest, historyOnly = false): PreparationView { return { ...pending(r), returned: true, joined: true, historyOnly, result: { ...prepared, id: r.id, candidate: r.candidate, projectId: r.candidate.projectId, objective: r.objective, provider: r.provider } }; }
function deferred<T>() { let resolve!: (v: T) => void; const promise = new Promise<T>(r => { resolve = r; }); return { promise, resolve }; }
async function start() { fireEvent.change(screen.getByLabelText('Evaluation task'), { target: { value: 'Verify output' } }); await waitFor(() => expect(screen.getByRole('button', { name: 'Prepare comparison' })).not.toBeDisabled()); fireEvent.click(screen.getByRole('button', { name: 'Prepare comparison' })); }
describe('explicit learning evaluation', () => {
  it('separates retained preparation, reviewed execution, actual checks, promotion and rollback', async () => {
    let views: Evaluation[] = [], original!: PreparationRequest;
    const call = vi.fn(async (command: string, args?: Record<string, unknown>) => {
      if (command === 'learning_evaluation_preparation_tasks') return [];
      if (command === 'get_learning_evaluations') return { evaluations: views, active };
      if (command === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; const v = done(original); views = [v.result!]; return v; }
      if (command === 'run_learning_evaluation') { expect(args!.request).toEqual({ projectId: candidate.projectId, id: original.id, expectedDigest: 'exact-review' }); views = [{ ...views[0], phase: 'awaitingChecks', arms: prepared.arms.map(a => ({ ...a, phase: 'completed', runtime: 'provider-1', model: 'same-model', output: 'actual provider response' })) }]; return { evaluations: views, active }; }
      if (command === 'run_learning_evaluation_checks') { views = [{ ...views[0], phase: 'evaluated', message: 'Actual comparison evidence' }]; return { evaluations: views, active }; }
      if (command === 'promote_learning_evaluation') return { revision: 5, selected: { evaluationId: original.id, candidate, context: prepared.candidateContext }, canRollback: true };
      if (command === 'rollback_learning_evaluation') { expect(args!.request).toEqual({ projectId: 'project-1', expectedRevision: 5 }); return { revision: 6, selected: null, canRollback: false }; }
      throw Error(command);
    });
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await start();
    await screen.findByText('Review exact inputs'); expect(screen.getByText('Run paired evaluation')).toBeDisabled(); expect(call.mock.calls.some(([c]) => c === 'run_learning_evaluation')).toBe(false);
    fireEvent.click(screen.getByLabelText('I reviewed the candidate, baseline, task, provider and two-run scope.')); fireEvent.click(screen.getByText('Run paired evaluation'));
    fireEvent.click(await screen.findByText('Run reviewed checks on both outputs')); await screen.findByText('Actual comparison evidence');
    expect(screen.getByText('Promote reviewed candidate')).toBeDisabled(); expect(call.mock.calls.some(([c]) => c === 'promote_learning_evaluation')).toBe(false);
    fireEvent.click(screen.getByLabelText('I reviewed both outputs and choose this exact candidate for future project turns.')); fireEvent.click(screen.getByText('Promote reviewed candidate'));
    await waitFor(() => expect(screen.getByText('Roll back previous selection')).not.toBeDisabled()); fireEvent.click(screen.getByText('Roll back previous selection')); await waitFor(() => expect(screen.getByText('Roll back previous selection')).toBeDisabled());
    expect(call.mock.calls.some(([c]) => c === 'prepare_learning_evaluation')).toBe(false);
  });
  it('rejects crossed-project catalogue replies and never offers promotion for inconclusive runs', async () => {
    let reads = 0;
    const call = vi.fn(async (command: string) => command === 'learning_evaluation_preparation_tasks' ? [] : { evaluations: [++reads === 1 ? { ...prepared, projectId: 'foreign' } : { ...prepared, phase: 'inconclusive', message: 'Model not observed' }], active });
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); expect(await screen.findByRole('alert')).toHaveTextContent('does not match this project'); fireEvent.click(screen.getByText('Refresh evaluations')); await screen.findByRole('option', { name: /inconclusive/ }); fireEvent.change(screen.getByLabelText('Saved learning evaluation'), { target: { value: 'evaluation-1' } }); expect(screen.queryByText('Promote reviewed candidate')).not.toBeInTheDocument();
  });
  it('retains a late preparation for its original project without presenting it after navigation', async () => {
    const reply = deferred<PreparationView>(); let original!: PreparationRequest;
    const call = vi.fn((command: string, args?: Record<string, unknown>) => {
      if (command === 'learning_evaluation_preparation_tasks') return Promise.resolve([]);
      if (command === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; return reply.promise; }
      return Promise.resolve({ evaluations: [], active });
    });
    const ui = render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await start(); await waitFor(() => expect(original).toBeDefined());
    ui.rerender(<LearningEvaluation projectId="project-2" candidate={{ ...candidate, projectId: 'project-2' }} call={call as never}/>);
    await act(async () => { reply.resolve(done(original)); }); expect(screen.queryByText('Review exact inputs')).not.toBeInTheDocument(); expect(screen.getByLabelText('Evaluation task')).toHaveValue('');
    ui.rerender(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await screen.findByText('Review exact inputs');
    expect(call.mock.calls.filter(([c]) => c === 'submit_learning_evaluation_preparation')).toHaveLength(1);
  });
  it('opens only broker-receipt conversations with their exact project and conversation IDs', async () => {
    const detail = vi.fn(); const listener = (event: Event) => detail((event as CustomEvent).detail); window.addEventListener('codeswitch-open-conversation', listener);
    try {
      const call = vi.fn(async (command: string) => command === 'learning_evaluation_preparation_tasks' ? [] : { evaluations: [{ ...prepared, phase: 'running', arms: [{ ...prepared.arms[0], phase: 'running', conversationId: 'actual-broker-conversation' }, { ...prepared.arms[1], phase: 'prepared', conversationId: null }] }], active });
      render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await screen.findByRole('option', { name: /running/ }); fireEvent.change(screen.getByLabelText('Saved learning evaluation'), { target: { value: 'evaluation-1' } }); fireEvent.click(screen.getByRole('button', { name: 'Open baseline conversation' })); expect(detail).toHaveBeenCalledWith({ projectId: 'project-1', conversationId: 'actual-broker-conversation' }); expect(screen.queryByRole('button', { name: 'Open candidate conversation' })).not.toBeInTheDocument();
    } finally { window.removeEventListener('codeswitch-open-conversation', listener); }
  });
  it('polls the same original independently of a permanently pending submit reply', async () => {
    let original!: PreparationRequest;
    const call = vi.fn((command: string, args?: Record<string, unknown>) => {
      if (command === 'learning_evaluation_preparation_tasks') return Promise.resolve([]);
      if (command === 'get_learning_evaluations') return Promise.resolve({ evaluations: [], active });
      if (command === 'submit_learning_evaluation_preparation') { original = args!.request as PreparationRequest; return new Promise(() => {}); }
      if (command === 'learning_evaluation_preparation_status') { expect(args).toEqual({ requestId: original.id }); return Promise.resolve(done(original)); }
      throw Error(command);
    });
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await start(); await screen.findByText('Review exact inputs', {}, { timeout: 3000 });
    expect(call.mock.calls.filter(([c]) => c === 'submit_learning_evaluation_preparation')).toHaveLength(1);
  });
  it('keeps predecessor status and Stop ports through source replacement and remount', async () => {
    const original = request(); const first = vi.fn(async (command: string, args?: Record<string, unknown>) => {
      if (command === 'learning_evaluation_preparation_tasks') return [pending(original)];
      if (command === 'get_learning_evaluations') return { evaluations: [], active };
      expect(args).toEqual({ requestId: original.id }); if (command === 'learning_evaluation_preparation_status') return pending(original); if (command === 'stop_learning_evaluation_preparation') return; throw Error(command);
    });
    const second = vi.fn(async (command: string) => command === 'learning_evaluation_preparation_tasks' ? [] : { evaluations: [], active });
    const ui = render(<LearningEvaluation projectId="project-1" candidate={candidate} call={first as never}/>); await screen.findByText(`Request: ${original.id}`);
    ui.rerender(<LearningEvaluation projectId="project-1" candidate={candidate} call={second as never}/>); await screen.findByText(/previous connection/); ui.unmount();
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={second as never}/>); await screen.findByText(`Request: ${original.id}`);
    fireEvent.click(screen.getByText('Inspect original preparation')); await waitFor(() => expect(first).toHaveBeenCalledWith('learning_evaluation_preparation_status', { requestId: original.id })); fireEvent.click(screen.getByText('Stop preparation')); await waitFor(() => expect(first).toHaveBeenCalledWith('stop_learning_evaluation_preparation', { requestId: original.id }));
    expect(second.mock.calls.every(([c]) => c === 'get_learning_evaluations' || c === 'learning_evaluation_preparation_tasks')).toBe(true);
    fireEvent.change(screen.getByLabelText('Evaluation task'), { target: { value: 'Another task' } }); expect(screen.getByText('Prepare comparison')).toBeDisabled();
  });
  it('keeps actual preparation completion over an older preparing catalogue and preserves later running history', async () => {
    const original = request(), initial = deferred<unknown>(); let reads = 0;
    const call = vi.fn(async (command: string) => {
      if (command === 'learning_evaluation_preparation_tasks') return [done(original)];
      if (command === 'get_learning_evaluations') return ++reads === 1 ? initial.promise : { evaluations: [{ ...done(original).result!, phase: 'running', message: 'Later running receipt' }], active };
      throw Error(command);
    });
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await screen.findByText('Review exact inputs');
    await act(async () => { initial.resolve({ evaluations: [{ ...done(original).result!, phase: 'preparing', message: 'Old preparation intent' }], active }); });
    expect(screen.getByText('Run paired evaluation')).toBeDisabled(); expect(screen.queryByText('Old preparation intent')).toBeNull();
    fireEvent.click(screen.getByText('Refresh evaluations')); await screen.findByText('Later running receipt'); expect(screen.queryByText('Run paired evaluation')).toBeNull();
  });
  it('shows history-only provenance separately and requires the independent saved-catalogue route for execution controls', async () => {
    const original = request(); let exposeCatalogue = false;
    const call = vi.fn(async (command: string) => command === 'learning_evaluation_preparation_tasks' ? [done(original, true)] : { evaluations: exposeCatalogue ? [done(original).result!] : [], active });
    render(<LearningEvaluation projectId="project-1" candidate={candidate} call={call as never}/>); await screen.findByText('Authenticated historical evaluation snapshot');
    expect(screen.queryByRole('option', { name: /A useful instruction/ })).toBeNull(); expect(screen.queryByText('Run paired evaluation')).toBeNull();
    exposeCatalogue = true; fireEvent.click(screen.getByText('Refresh evaluations')); await screen.findByRole('option', { name: /A useful instruction/ }); fireEvent.change(screen.getByLabelText('Saved learning evaluation'), { target: { value: original.id } });
    expect(screen.getByText('Run paired evaluation')).toBeDisabled(); expect(call.mock.calls.some(([c]) => c === 'submit_learning_evaluation_preparation' || c === 'run_learning_evaluation')).toBe(false);
  });
});
