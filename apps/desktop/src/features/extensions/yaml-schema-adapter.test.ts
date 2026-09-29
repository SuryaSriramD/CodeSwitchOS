import { runInNewContext } from 'node:vm';
import { describe, expect, it, vi } from 'vitest';
import { URI } from '@codingame/monaco-vscode-api/vscode/vs/base/common/uri';

import source from './yaml-schema-adapter.cjs?raw';
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
const encode = (value: string) => new Uint8Array(new TextEncoder().encode(value));
function fixture() {
  const listeners = new Set<() => void>();
  const register = vi.fn((_scheme: string, _requestSchema: () => unknown, _requestContent: (uri: string) => Promise<string>) => true), activate = vi.fn(async () => ({ registerContributor: register }));
  const readFile = vi.fn(async (_uri: URI) => encode('{"type":"object"}'));
  const workspace = { workspaceFolders: [{ uri: URI.parse('codeswitchos://project/copy-A/') }], fs: { readFile },
    onDidChangeWorkspaceFolders: (listener: () => void) => { listeners.add(listener); return { dispose() { listeners.delete(listener); } }; } };
  const vscode = { workspace, Uri: URI, extensions: { getExtension: vi.fn(() => ({ activate })) } };
  const exported: { activate(context: { subscriptions: { dispose(): void }[] }): Promise<void>; deactivate(): void } = {} as never;
  runInNewContext(source, { exports: exported, require: (name: string) => { if (name !== 'vscode') throw Error(`Unexpected dependency: ${name}`); return vscode; }, TextDecoder, Uint8Array });
  const context = { subscriptions: [] as { dispose(): void }[] };
  const start = async () => { await exported.activate(context); return register.mock.calls[0][2] as (uri: string) => Promise<string>; };
  const changeCopy = (name: string) => { workspace.workspaceFolders = [{ uri: URI.parse(`codeswitchos://project/${name}/`) }]; listeners.forEach(listener => listener()); };
  return { exported, context, vscode, readFile, register, activate, workspace, start, changeCopy };
}

describe('first-party YAML local schema contributor', () => {
  it('uses YAML public activation and registers a no-op schema selector with its content callback', async () => {
    const f = fixture(), content = await f.start();
    expect(f.vscode.extensions.getExtension).toHaveBeenCalledWith('redhat.vscode-yaml'); expect(f.activate).toHaveBeenCalledOnce();
    expect(f.register.mock.calls[0][0]).toBe('codeswitchos');
    expect((f.register.mock.calls[0][1] as () => unknown)()).toBeUndefined();
    expect(await content('codeswitchos://project/copy-A/schemas/root.json#/$defs/item')).toBe('{"type":"object"}');
    const uri = f.readFile.mock.calls[0][0] as URI;
    expect(uri.path).toBe('/copy-A/schemas/root.json'); expect(uri.fragment).toBe('');
  });

  it.each([
    'https://schemas.example/root.json', 'file:///private/schema.json',
    'codeswitchos://other/copy-A/schema.json', 'codeswitchos://project/copy-B/schema.json',
    'codeswitchos://project/copy-A-neighbor/schema.json', 'codeswitchos://project/copy-A/',
    'codeswitchos://project/copy-A/../private.json', 'codeswitchos://project/copy-A/%2e%2e/private.json',
    'codeswitchos://project/copy-A/folder\\schema.json', 'codeswitchos://project/copy-A/folder%5cschema.json',
    'codeswitchos://project/copy-A/schema.json?remote=https://example.com',
  ])('rejects out-of-scope or ambiguous schema URI %s before native reads', async uri => {
    const f = fixture(), content = await f.start();
    await expect(content(uri)).rejects.toThrow('unavailable'); expect(f.readFile).not.toHaveBeenCalled();
  });

  it('allows sibling schema references only when their resolved URI remains inside the copy', async () => {
    const f = fixture(), content = await f.start();
    await content('codeswitchos://project/copy-A/schemas/sibling.json');
    expect((f.readFile.mock.calls[0][0] as URI).path).toBe('/copy-A/schemas/sibling.json');
  });

  it.each(['copy', 'away-and-back', 'deactivate', 'dispose'] as const)('rejects an in-flight schema after %s changes', async kind => {
    const f = fixture(), content = await f.start(), pending = deferred<ReturnType<typeof encode>>(); f.readFile.mockReturnValueOnce(pending.promise);
    const reading = content('codeswitchos://project/copy-A/schema.json');
    const rejected = expect(reading).rejects.toThrow('unavailable');
    if (kind === 'copy' || kind === 'away-and-back') { f.changeCopy('copy-B'); if (kind === 'away-and-back') f.changeCopy('copy-A'); }
    else if (kind === 'deactivate') f.exported.deactivate();
    else f.context.subscriptions.forEach(disposable => disposable.dispose());
    pending.resolve(encode('{}')); await rejected;
  });

  it('rejects oversized and invalid UTF-8 content', async () => {
    const f = fixture(), content = await f.start();
    f.readFile.mockResolvedValueOnce(new Uint8Array(1024 * 1024 + 1));
    await expect(content('codeswitchos://project/copy-A/schema.json')).rejects.toThrow('1 MiB');
    f.readFile.mockResolvedValueOnce(new Uint8Array([0xff]));
    await expect(content('codeswitchos://project/copy-A/schema.json')).rejects.toThrow();
  });

  it('refuses ambiguous multi-root workspaces and duplicate contributors', async () => {
    const f = fixture(), content = await f.start();
    f.workspace.workspaceFolders.push({ uri: URI.parse('codeswitchos://project/copy-B/') });
    await expect(content('codeswitchos://project/copy-A/schema.json')).rejects.toThrow('unavailable'); expect(f.readFile).not.toHaveBeenCalled();
    const duplicate = fixture(); duplicate.register.mockReturnValue(false);
    await expect(duplicate.start()).rejects.toThrow('already registered');
  });
});
