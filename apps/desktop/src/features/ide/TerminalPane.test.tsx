import { act, cleanup, render } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
const calls = vi.hoisted(() => ({
  create: vi.fn(), dispose: vi.fn(), inputDispose: vi.fn(), resolved: 'light',
  listener: undefined as undefined | (() => void), unsubscribe: vi.fn(),
  propose: vi.fn(), observers: [] as (() => void)[], frames: [] as FrameRequestCallback[],
}));
vi.mock('@xterm/xterm', () => ({ Terminal: class {
  options: Record<string, unknown>;
  rows = 24; cols = 80;
  resize = vi.fn((cols: number, rows: number) => { this.cols = cols; this.rows = rows; });
  constructor(options: Record<string, unknown>) { this.options = options; calls.create(this); }
  loadAddon() {} open() {} write() {} reset() {}
  onData() { return { dispose: calls.inputDispose }; }
  dispose() { calls.dispose(); }
} }));
vi.mock('@xterm/addon-fit', () => ({ FitAddon: class { proposeDimensions() { return calls.propose(); } } }));
vi.mock('../../appearance', () => ({
  getAppearanceSnapshot: () => ({ preference: 'system', resolved: calls.resolved }),
  subscribeAppearance: (listener: () => void) => { calls.listener = listener; return calls.unsubscribe; },
}));
import TerminalPane from './TerminalPane';
import { terminalTheme } from './terminal-theme';
beforeEach(() => {
  vi.clearAllMocks(); calls.propose.mockReset(); calls.observers = []; calls.frames = []; calls.resolved = 'light';
  vi.stubGlobal('ResizeObserver', class { constructor(callback: () => void) { calls.observers.push(callback); } observe() {} disconnect() {} });
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { calls.frames.push(callback); return calls.frames.length; });
  vi.stubGlobal('cancelAnimationFrame', vi.fn());
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); });
function fixture(visible = true) {
  const workspace = { api: {
    readTerminal: vi.fn(async () => ({ projectId: 'project', sessionId: 'session', phase: 'exited', nextSequence: 0, output: '' })),
    resizeTerminal: vi.fn().mockResolvedValue(undefined),
  }, updateTerminal: vi.fn(), reportTerminalError: vi.fn() };
  const session = { projectId: 'project', sessionId: 'session', phase: 'exited', nextSequence: 0, output: 'retained output', rootPath: '/project' };
  const props = { workspace: workspace as never, session: session as never, visible };
  const view = render(<TerminalPane {...props} />);
  const host = view.getByLabelText('Terminal in /project');
  const measure = (width: number, height: number) => {
    Object.defineProperty(host, 'clientWidth', { configurable: true, value: width });
    Object.defineProperty(host, 'clientHeight', { configurable: true, value: height });
  };
  const observe = async () => { await act(async () => { calls.observers.at(-1)?.(); }); };
  const frames = async () => { await act(async () => { for (const callback of calls.frames.splice(0)) callback(0); }); };
  return { workspace, session, props, view, host, measure, observe, frames, terminal: calls.create.mock.calls[0][0] };
}
describe('terminal appearance', () => {
  it('updates colors in place without recreating the terminal or replaying its output', async () => {
    const { view, terminal } = fixture(false);
    expect(terminal.options.theme.background).toBe('#ffffff');
    await act(async () => { calls.resolved = 'dark'; calls.listener?.(); });
    expect(calls.create).toHaveBeenCalledOnce(); expect(calls.dispose).not.toHaveBeenCalled();
    expect(terminal.options.theme.background).toBe('#181818');
    view.unmount(); expect(calls.unsubscribe).toHaveBeenCalledOnce(); expect(calls.dispose).toHaveBeenCalledOnce();
  });
  it('provides distinct readable ANSI palettes for both appearances', () => {
    expect(terminalTheme('light').foreground).toBe('#27272b');
    expect(terminalTheme('dark').foreground).toBe('#ededf0');
    expect(terminalTheme('light').red).not.toBe(terminalTheme('dark').red);
  });
});
describe('native terminal fit bounds', () => {
  it('does not apply one-row or narrow loading measurements, then fits the usable viewport', async () => {
    const f = fixture(); f.measure(400, 130);
    for (const size of [{ rows: 1, cols: 60 }, { rows: 10, cols: 2 }, { rows: 0, cols: 0 }]) {
      calls.propose.mockReturnValue(size); await f.observe();
    }
    expect(f.terminal.resize).not.toHaveBeenCalled(); expect(f.workspace.api.resizeTerminal).not.toHaveBeenCalled();
    expect(f.workspace.reportTerminalError).not.toHaveBeenCalled();
    calls.propose.mockReturnValue({ rows: 9, cols: 54 }); await f.observe(); await f.frames();
    expect(f.terminal.resize).toHaveBeenCalledExactlyOnceWith(54, 9);
    expect(f.workspace.api.resizeTerminal).toHaveBeenCalledExactlyOnceWith({ projectId: 'project', sessionId: 'session', rows: 9, cols: 54 });
  });
  it('skips hidden and zero-area panes, refitting on visibility without recreating the terminal', async () => {
    const f = fixture(false); f.measure(500, 180); calls.propose.mockReturnValue({ rows: 12, cols: 70 });
    await f.observe(); expect(calls.propose).not.toHaveBeenCalled();
    f.view.rerender(<TerminalPane {...f.props} visible />); f.measure(0, 180); await f.frames();
    expect(calls.propose).not.toHaveBeenCalled();
    f.measure(500, 180); await f.observe();
    expect(f.workspace.api.resizeTerminal).toHaveBeenCalledOnce(); expect(calls.create).toHaveBeenCalledOnce();
    f.view.rerender(<TerminalPane {...f.props} visible={false} />); calls.propose.mockReturnValue({ rows: 15, cols: 70 });
    await f.observe(); expect(f.workspace.api.resizeTerminal).toHaveBeenCalledOnce();
  });
  it('waits for valid font metrics and uses the same capped grid in xterm and native PTY', async () => {
    const f = fixture(); f.measure(12000, 12000);
    for (const size of [undefined, { rows: NaN, cols: 80 }, { rows: 20, cols: Infinity }, { rows: 3.5, cols: 20 }]) {
      calls.propose.mockReturnValue(size); await f.observe();
    }
    expect(f.workspace.api.resizeTerminal).not.toHaveBeenCalled();
    calls.propose.mockReturnValue({ rows: 1000, cols: 1400 }); await f.observe();
    expect(f.terminal.resize).toHaveBeenCalledExactlyOnceWith(500, 300);
    expect(f.workspace.api.resizeTerminal).toHaveBeenCalledExactlyOnceWith({ projectId: 'project', sessionId: 'session', rows: 300, cols: 500 });
  });
  it('retains genuine resize failures and permits a later measured retry of the same size', async () => {
    const f = fixture(); f.measure(400, 130); calls.propose.mockReturnValue({ rows: 9, cols: 54 });
    const error = Error('Original terminal ownership changed'); f.workspace.api.resizeTerminal.mockRejectedValueOnce(error);
    await f.observe(); expect(f.workspace.reportTerminalError).toHaveBeenCalledExactlyOnceWith(error);
    await f.observe(); expect(f.workspace.api.resizeTerminal).toHaveBeenCalledTimes(2);
    // A success does not erase an independent owner error.
    expect(f.workspace.reportTerminalError).toHaveBeenCalledOnce();
  });
  it('ignores a late resize error after the original pane unmounts', async () => {
    const f = fixture(); f.measure(400, 130); calls.propose.mockReturnValue({ rows: 9, cols: 54 });
    let reject!: (error: Error) => void;
    f.workspace.api.resizeTerminal.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
    await f.observe(); f.view.unmount(); await act(async () => reject(Error('late original error')));
    expect(f.workspace.reportTerminalError).not.toHaveBeenCalled();
  });
});
