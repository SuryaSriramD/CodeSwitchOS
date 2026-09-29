import { beforeEach, describe, expect, it, vi } from 'vitest';
const calls = vi.hoisted(() => ({ provide: vi.fn(), apply: vi.fn() }));
vi.mock('@codingame/monaco-vscode-api', () => ({
  IExtensionService: 'extensions', IWorkbenchThemeService: 'theme', ILanguageFeaturesService: 'language', IConfigurationService: 'configuration',
  getService: async (id: string) => id === 'configuration' ? { getValue: () => 'esbenp.prettier-vscode' } : { documentFormattingEditProvider: { ordered: () => [{ extensionId: { value: 'esbenp.prettier-vscode' }, provideDocumentFormattingEdits: calls.provide }] } },
}));
vi.mock('@codingame/monaco-vscode-api/extensions', () => ({ registerExtension: vi.fn(), ExtensionHostKind: { LocalWebWorker: 2 } }));
vi.mock('../ide/editor-services', () => ({ withStoppedExtensionHosts: vi.fn() }));
import { formatExtensionDocument } from './runtime';
import { editorLifecycle } from '../ide/editor-lifecycle';
import type * as Monaco from 'monaco-editor';
function fixture() {
  let version = 1;
  const model = { getVersionId: () => version, isDisposed: () => false, uri: { toString: () => 'codeswitchos://project/copy/a.ts' }, getLanguageId: () => 'typescript', getOptions: () => ({ tabSize: 2, insertSpaces: true }), getValueLength: () => 20,
    validateRange: (range: any) => range, getOffsetAt: (position: any) => position.column - 1, pushStackElement: vi.fn(), pushEditOperations: calls.apply } as unknown as Monaco.editor.ITextModel;
  const monaco = { Range: { lift: (r: any) => ({ ...r, equalsRange: (other: any) => JSON.stringify(r) === JSON.stringify({ startLineNumber: other.startLineNumber, endLineNumber: other.endLineNumber, startColumn: other.startColumn, endColumn: other.endColumn }), getStartPosition: () => ({ column: r.startColumn }), getEndPosition: () => ({ column: r.endColumn }) }) } } as unknown as typeof Monaco;
  return { model, monaco, change: () => { version++; } };
}
const edit = (start: number, end: number, text = 'x') => ({ range: { startLineNumber: 1, endLineNumber: 1, startColumn: start, endColumn: end }, text });
beforeEach(() => { calls.provide.mockReset(); calls.apply.mockReset(); });
describe('formatting result fencing', () => {
  it.each(['buffer', 'activation', 'ownership'] as const)('rejects a changed %s before applying any edits', async kind => {
    const f = fixture(); let finish!: (value: unknown) => void, editable = true;
    calls.provide.mockImplementation(() => new Promise(resolve => { finish = resolve; }));
    const result = formatExtensionDocument(f.monaco, f.model, undefined, () => editable);
    await vi.waitFor(() => expect(calls.provide).toHaveBeenCalledOnce());
    if (kind === 'buffer') f.change(); else if (kind === 'activation') editorLifecycle.invalidate(); else editable = false;
    finish([edit(1, 3)]); await expect(result).rejects.toThrow('changed during formatting'); expect(calls.apply).not.toHaveBeenCalled();
  });
  it('rejects overlapping edits atomically', async () => {
    const f = fixture(); calls.provide.mockResolvedValue([edit(2, 6), edit(4, 8)]);
    await expect(formatExtensionDocument(f.monaco, f.model)).rejects.toThrow('overlapping'); expect(calls.apply).not.toHaveBeenCalled();
  });
  it('applies valid edits as one undoable operation, without saving', async () => {
    const f = fixture(); calls.provide.mockResolvedValue([edit(1, 3), edit(7, 9)]);
    await formatExtensionDocument(f.monaco, f.model); expect(calls.apply).toHaveBeenCalledOnce(); expect(calls.apply.mock.calls[0][1]).toHaveLength(2); expect(f.model.pushStackElement).toHaveBeenCalledTimes(2);
  });
});
