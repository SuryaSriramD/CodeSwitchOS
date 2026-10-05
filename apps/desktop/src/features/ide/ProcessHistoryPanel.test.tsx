import { useSyncExternalStore } from 'react';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, expect, it, vi } from 'vitest';
import type { NativeProcessHistory, NativeProcessPage, WorkingCopyBinding } from '@codeswitchos/shared';
import type { IdeApi } from './api';
import { IdeWorkspace } from './workspace';
import { ProcessHistoryPanel } from './ProcessHistoryPanel';
import { taskHistory } from './process-evidence.fixtures';

afterEach(cleanup);
const binding = { projectId: 'one', workingCopyId: 'original', rootGeneration: 'root' };
function record(copy: WorkingCopyBinding = binding, program = 'npm', phase: NativeProcessHistory['phase'] = 'leaderExited') {
  return taskHistory({ requestId: 'original-request', sessionId: 'tools', binding: copy, expectedProjectId: copy.projectId,
    expectedProjectRevision: 1, taskId: 'test', version: 'reviewed' }, program, ['test'], phase);
}
function page(history: NativeProcessHistory, sequence = 1, through = sequence): NativeProcessPage {
  return { batches: [{ format: 1, receipt: { ...history.receipt, projectSequence: sequence }, intent: history.intent, observation: null }],
    nextRevision: sequence, throughRevision: through, hasMore: sequence < through, executionAvailable: false };
}
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>(done => { resolve = done; });
  return { promise, resolve };
}
function fixture(history = record()) {
  const api = { available: true, terminalHistory: vi.fn(async () => history), terminalEvidencePage: vi.fn(async () => page(history)),
    startTask: vi.fn(), startTerminal: vi.fn() };
  const workspace = new IdeWorkspace(api as unknown as IdeApi); workspace.bind(binding.projectId, 1, binding);
  function Panel() { useSyncExternalStore(workspace.subscribe, workspace.snapshot, workspace.snapshot); return <ProcessHistoryPanel history={workspace.processHistory} />; }
  const view = render(<Panel />);
  const toggle = () => userEvent.click(screen.getByText('Retained process history'));
  return { api, workspace, view, toggle };
}

it('loads one bounded first page on expansion and retains outcome coverage without launching', async () => {
  const f = fixture();
  f.api.terminalEvidencePage.mockResolvedValueOnce(page(record(), 1, 2)).mockResolvedValueOnce(page(record(), 2, 2));
  expect(f.api.terminalEvidencePage).not.toHaveBeenCalled();
  expect(screen.getByText('Process history has not been loaded.')).toBeInTheDocument();
  expect(screen.queryByText(/No process records found/)).not.toBeInTheDocument();
  await f.toggle();
  await screen.findByText('Named task · Leader exited');
  expect(f.api.terminalEvidencePage).toHaveBeenCalledExactlyOnceWith({ projectId: 'one', afterRevision: null, throughRevision: null, limit: 16 });
  expect(screen.getByText(/Leader exit: 7/)).toHaveTextContent('Duration: 1.00 s');
  expect(screen.getByText(/Read-only records/)).toHaveTextContent('A leader exit does not prove descendant cleanup');
  expect(screen.getByText(/Request original-request/)).toHaveTextContent('Run run-one');
  await f.toggle(); await f.toggle();
  expect(f.api.terminalEvidencePage).toHaveBeenCalledOnce();
  await userEvent.click(screen.getByRole('button', { name: 'Load more process history' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Load more process history' })).not.toBeInTheDocument());
  expect(f.api.terminalEvidencePage).toHaveBeenLastCalledWith({ projectId: 'one', afterRevision: 1, throughRevision: 2, limit: 16 });
  expect(f.api.startTask).not.toHaveBeenCalled(); expect(f.api.startTerminal).not.toHaveBeenCalled();
});

it('does not restart a pending initial read on repeated toggles and keeps explicit refresh available', async () => {
  const pending = deferred<NativeProcessPage>(), fresh = record(binding, 'fresh', 'spawnObserved');
  const f = fixture(fresh);
  f.api.terminalEvidencePage.mockReturnValueOnce(pending.promise);
  await f.toggle(); await screen.findByText('Reading history…');
  await f.toggle(); await f.toggle();
  expect(f.api.terminalEvidencePage).toHaveBeenCalledOnce();
  const refresh = screen.getByRole('button', { name: 'Refresh process history' }); expect(refresh).toBeEnabled();
  await userEvent.click(refresh);
  await screen.findByText('Named task · Spawn observed');
  expect(screen.queryByText('Named task · Running')).not.toBeInTheDocument();
  await act(async () => pending.resolve(page(record(binding, 'stale'))));
  expect(screen.getByText(/"fresh"/)).toBeInTheDocument(); expect(screen.queryByText(/"stale"/)).not.toBeInTheDocument();
  expect(f.api.terminalEvidencePage).toHaveBeenCalledTimes(2);
  expect(f.api.startTask).not.toHaveBeenCalled(); expect(f.api.startTerminal).not.toHaveBeenCalled();
});

it('reports empty history only after the initial native read completes', async () => {
  const pending = deferred<NativeProcessPage>(), f = fixture(); f.api.terminalEvidencePage.mockReturnValue(pending.promise);
  await f.toggle(); await screen.findByText('Reading history…');
  expect(screen.queryByText(/No process records found/)).not.toBeInTheDocument();
  await act(async () => pending.resolve({ batches: [], nextRevision: null, throughRevision: null, hasMore: false, executionAvailable: false }));
  expect(screen.getByText('No process records found in the loaded pages for this working copy.')).toBeInTheDocument();
  expect(f.api.terminalHistory).not.toHaveBeenCalled();
});

it('retains failed initial access without automatic retries and allows explicit recovery', async () => {
  const f = fixture(); f.api.terminalEvidencePage.mockRejectedValueOnce(Error('History access denied'));
  await f.toggle(); await screen.findByRole('alert');
  expect(screen.getByRole('alert')).toHaveTextContent('History access denied');
  await f.toggle(); await f.toggle(); expect(f.api.terminalEvidencePage).toHaveBeenCalledOnce();
  await userEvent.click(screen.getByRole('button', { name: 'Refresh process history' }));
  await screen.findByText('Named task · Leader exited');
  expect(f.api.terminalEvidencePage).toHaveBeenCalledTimes(2); expect(screen.queryByRole('alert')).not.toBeInTheDocument();
});

it('loads a newly selected copy while expanded and rejects the old copy exact-read reply', async () => {
  const pending = deferred<NativeProcessHistory>(), f = fixture();
  f.api.terminalHistory.mockReturnValueOnce(pending.promise);
  await f.toggle(); await waitFor(() => expect(f.api.terminalHistory).toHaveBeenCalledOnce());
  const next = { ...binding, workingCopyId: 'peer', rootGeneration: 'peer-root' }, fresh = record(next, 'new-copy');
  f.api.terminalEvidencePage.mockResolvedValue(page(fresh)); f.api.terminalHistory.mockResolvedValue(fresh);
  await act(async () => f.workspace.bind('one', 1, next));
  await screen.findByText(/"new-copy"/);
  await act(async () => pending.resolve(record(binding, 'old-copy')));
  expect(screen.getByText(/"new-copy"/)).toBeInTheDocument(); expect(screen.queryByText(/"old-copy"/)).not.toBeInTheDocument();
  expect(f.api.terminalEvidencePage).toHaveBeenCalledTimes(2);
  expect(f.api.startTask).not.toHaveBeenCalled(); expect(f.api.startTerminal).not.toHaveBeenCalled();
});
