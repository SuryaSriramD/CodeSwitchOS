import { act, render } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
const calls = vi.hoisted(() => ({ create: vi.fn(), dispose: vi.fn(), inputDispose: vi.fn(), resolved: 'light', listener: undefined as undefined | (() => void), unsubscribe: vi.fn() }));
vi.mock('@xterm/xterm', () => ({ Terminal: class {
  options: Record<string, unknown>;
  constructor(options: Record<string, unknown>) { this.options = options; calls.create(this); }
  loadAddon() {} open() {} write() {} reset() {}
  onData() { return { dispose: calls.inputDispose }; }
  dispose() { calls.dispose(); }
} }));
vi.mock('@xterm/addon-fit', () => ({ FitAddon: class { fit() {} } }));
vi.mock('../../appearance', () => ({
  getAppearanceSnapshot: () => ({ preference: 'system', resolved: calls.resolved }),
  subscribeAppearance: (listener: () => void) => { calls.listener = listener; return calls.unsubscribe; },
}));
import TerminalPane from './TerminalPane';
import { terminalTheme } from './terminal-theme';
afterEach(() => vi.unstubAllGlobals());
describe('terminal appearance', () => {
  it('updates colors in place without recreating the terminal or replaying its output', async () => {
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} });
    calls.create.mockClear(); calls.dispose.mockClear(); calls.unsubscribe.mockClear(); calls.resolved = 'light';
    const workspace = { api: { readTerminal: vi.fn(async () => ({ projectId: 'project', sessionId: 'session', phase: 'exited', nextSequence: 0, output: '' })) }, updateTerminal: vi.fn(), reportTerminalError: vi.fn() };
    const session = { projectId: 'project', sessionId: 'session', phase: 'exited', nextSequence: 0, output: 'retained output', rootPath: '/project' };
    const view = render(<TerminalPane workspace={workspace as never} session={session as never} visible={false} />);
    const terminal = calls.create.mock.calls[0][0];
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
