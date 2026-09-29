import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import type { IdeWorkspace } from './workspace';
const calls = vi.hoisted(() => ({ actions: new Map<string, { run(): void }>(), models: [] as any[], apply: vi.fn() }));
vi.mock('./editor-services', () => ({ bindEditorServices: vi.fn(async () => {}) }));
vi.mock('../extensions/host', () => ({ installExtensionContributions: vi.fn(), restoreExtensionTheme: vi.fn(), formatExtensionDocument: vi.fn() }));
vi.mock('./monaco-services', () => ({ modelUri: (scope: string, path: string) => ({ toString: () => `codeswitchos://project/${scope}/${path}` }), installProjectServices: () => () => {} }));
vi.mock('@codingame/monaco-vscode-api/monaco', () => ({
  createModelReference: vi.fn(async (uri: { toString(): string }) => {
    let value = 'const before = 1;', version = 1;
    const model = { uri, getValue: () => value, setValue: (next: string) => { value = next; version++; }, getVersionId: () => version, isDisposed: () => false,
      getOffsetAt: () => 6, getWordAtPosition: () => ({ word: 'before' }), onDidChangeContent: () => ({ dispose() {} }) };
    calls.models.push(model); return { object: { textEditorModel: model, revert: vi.fn(async () => {}) }, dispose: vi.fn() };
  }),
}));
vi.mock('monaco-editor', () => ({
  Uri: { parse: (value: string) => ({ toString: () => value }) }, KeyMod: { CtrlCmd: 1, Shift: 2, Alt: 4 }, KeyCode: { KeyS: 1, KeyF: 2, F2: 3 }, MarkerSeverity: { Error: 8, Warning: 4, Info: 2 },
  editor: { MouseTargetType: { GUTTER_GLYPH_MARGIN: 1 }, setModelLanguage: vi.fn(), onDidChangeMarkers: () => ({ dispose() {} }), getModelMarkers: () => [], setModelMarkers: vi.fn(),
    create: (_container: unknown, options: { model: unknown }) => ({ getModel: () => options.model, getPosition: () => ({ lineNumber: 1, column: 7 }), addCommand() {},
      addAction: (action: { id: string; run(): void }) => calls.actions.set(action.id, action), revealLineInCenter() {}, setPosition() {}, onDidChangeCursorPosition() {},
      createDecorationsCollection: () => ({ set() {} }), onMouseDown() {}, updateOptions() {}, layout() {}, dispose() {} }) },
}));
import MonacoEditor from './MonacoEditor';
import { editorLifecycle } from './editor-lifecycle';

function fixture() {
  const listeners = new Set<() => void>();
  const workspace = { scopeKey: 'copy-A', projectRevision: 1, subscribe: (callback: () => void) => { listeners.add(callback); return () => { listeners.delete(callback); }; },
    development: { available: true, applyRename: calls.apply, refresh: vi.fn(async () => {}), breakpoints: new Map(), problems: [] } };
  const props = { workspace: workspace as unknown as IdeWorkspace, projectId: 'project', path: 'a.ts', content: 'const before = 1;', line: 1, readOnly: false, visible: true,
    onChange: vi.fn(), onSave: vi.fn(), onProblems: vi.fn() };
  return { props, workspace, switchCopy: (key: string) => { workspace.scopeKey = key; listeners.forEach(listener => listener()); } };
}
async function beginRename() {
  await waitFor(() => expect(calls.actions.has('codeswitch.rename')).toBe(true));
  act(() => calls.actions.get('codeswitch.rename')!.run());
  fireEvent.change(screen.getByLabelText('New symbol name'), { target: { value: 'after' } });
}
beforeEach(() => { calls.actions.clear(); calls.models.length = 0; calls.apply.mockReset().mockResolvedValue(true); });

describe('rename intent stays with its file and working copy', () => {
  it('applies a current rename to the original file', async () => {
    const { props } = fixture(); render(<MonacoEditor {...props} />); await beginRename();
    fireEvent.click(screen.getByRole('button', { name: 'Apply to open buffers' }));
    await waitFor(() => expect(calls.apply).toHaveBeenCalledWith('a.ts', 6, 'after'));
  });
  it('closes an unfinished rename when a different file is opened', async () => {
    const { props } = fixture(); const view = render(<MonacoEditor {...props} />); await beginRename();
    view.rerender(<MonacoEditor {...props} path="b.ts" />);
    expect(screen.queryByLabelText('New symbol name')).not.toBeInTheDocument(); expect(calls.apply).not.toHaveBeenCalled();
  });
  it('revokes a rename when a copy changes away and back before React rerenders', async () => {
    const { props, switchCopy } = fixture(); render(<MonacoEditor {...props} />); await beginRename();
    act(() => { switchCopy('copy-B'); switchCopy('copy-A'); });
    expect(screen.queryByLabelText('New symbol name')).not.toBeInTheDocument(); expect(calls.apply).not.toHaveBeenCalled();
  });
  it.each(['buffer', 'activation', 'readOnly'] as const)('rejects a rename after %s changes', async kind => {
    const { props } = fixture(); const view = render(<MonacoEditor {...props} />); await beginRename();
    if (kind === 'buffer') calls.models[0].setValue('const replaced = 1;');
    else if (kind === 'activation') editorLifecycle.invalidate();
    else view.rerender(<MonacoEditor {...props} readOnly />);
    fireEvent.click(screen.getByRole('button', { name: 'Apply to open buffers' }));
    expect(calls.apply).not.toHaveBeenCalled(); expect(screen.getByRole('alert')).toHaveTextContent('Start Rename again');
  });
});
