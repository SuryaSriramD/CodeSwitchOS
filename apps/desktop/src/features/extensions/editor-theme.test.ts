import { beforeEach, describe, expect, it, vi } from 'vitest';
const appearance = vi.hoisted(() => ({ resolved: 'light', listener: undefined as undefined | (() => void), stop: vi.fn() }));
vi.mock('../../appearance', () => ({
  getAppearanceSnapshot: () => ({ preference: 'system', resolved: appearance.resolved }),
  subscribeAppearance: (listener: () => void) => { appearance.listener = listener; return appearance.stop; },
}));
import { getEditorThemePreference, saveEditorThemePreference, resolveEditorTheme, observeEditorAppearance } from './editor-theme';
beforeEach(() => { localStorage.clear(); appearance.resolved = 'light'; appearance.listener = undefined; appearance.stop.mockReset(); });
describe('editor appearance bridge', () => {
  it('migrates the previously auto-saved light default into the live application appearance', () => {
    localStorage.setItem('codeswitch.editor-theme', 'vs');
    expect(getEditorThemePreference()).toBe('system');
    expect(resolveEditorTheme()).toBe('Light Modern');
    appearance.resolved = 'dark';
    expect(resolveEditorTheme()).toBe('Dark Modern');
  });
  it('preserves explicit extension themes across app appearance changes', () => {
    saveEditorThemePreference('Example Midnight');
    const apply = vi.fn(); const stop = observeEditorAppearance(apply);
    appearance.resolved = 'dark'; appearance.listener?.();
    expect(resolveEditorTheme()).toBe('Example Midnight');
    expect(apply).not.toHaveBeenCalled();
    stop(); expect(appearance.stop).toHaveBeenCalledOnce();
  });
  it('returns to live theme changes when Follow appearance is selected', () => {
    saveEditorThemePreference('Example Midnight');
    const apply = vi.fn(); observeEditorAppearance(apply);
    saveEditorThemePreference('system'); appearance.resolved = 'dark'; appearance.listener?.();
    expect(apply).toHaveBeenCalledOnce();
    expect(resolveEditorTheme()).toBe('Dark Modern');
  });
  it('keeps new explicit built-in light and dark choices independent of the app', () => {
    appearance.resolved = 'dark';
    saveEditorThemePreference('light'); expect(resolveEditorTheme()).toBe('Light Modern');
    appearance.resolved = 'light';
    saveEditorThemePreference('dark'); expect(resolveEditorTheme()).toBe('Dark Modern');
  });
});
