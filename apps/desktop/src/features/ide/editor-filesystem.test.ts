import { afterEach, describe, expect, it, vi } from 'vitest';
import { URI } from '@codingame/monaco-vscode-api/vscode/vs/base/common/uri';
import type { WorkingCopyBinding } from '@codeswitchos/shared';
import type { IdeApi, IdeFile, IdeScope, IdeWatch } from './api';
import { IdeWorkspace } from './workspace';

// Keep the production URI/event behavior without booting the global workbench.
vi.mock('@codingame/monaco-vscode-files-service-override', () => ({
  FileSystemProviderCapabilities: { FileReadWrite: 2, PathCaseSensitive: 1024 },
  FileSystemProviderError: { create: (message: string, code: string) => Object.assign(new Error(message), { code }) },
  FileSystemProviderErrorCode: { NoPermissions: 'NoPermissions', FileNotFound: 'FileNotFound', FileTooLarge: 'FileTooLarge' },
  FileType: { File: 1, Directory: 2 }, FileChangeType: { UPDATED: 0, ADDED: 1, DELETED: 2 },
  registerCustomProvider: vi.fn(),
}));
import { bindEditorFilesystem, editorFileProvider } from './editor-filesystem';

function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { resolve, promise }; }
const binding = (id = 'original'): WorkingCopyBinding => ({ projectId: 'one', workingCopyId: id, rootGeneration: `${id}-root` });
const file = (content = 'saved schema', path = 'schema.json'): IdeFile => ({ projectId: 'one', path, content, version: 'disk-v1' });
const cleanups: (() => void)[] = [];
afterEach(() => { bindEditorFilesystem(undefined); cleanups.splice(0).forEach(dispose => dispose()); });
function fixture() {
  const api = {
    available: true,
    listDirectory: vi.fn(async (request: IdeScope & { path: string }) => ({ projectId: request.expectedProjectId, path: request.path, entries: [], truncated: false })),
    readFile: vi.fn(async (request: IdeScope & { path: string }) => ({ ...file(), projectId: request.expectedProjectId, path: request.path })),
    saveFile: vi.fn(), changeEntry: vi.fn(),
    watchStart: vi.fn(async (request: IdeScope): Promise<IdeWatch> => ({ watchId: `watch-${request.workingCopy!.workingCopyId}`, binding: request.workingCopy!, sequence: 0, changes: [], rescan: false, error: null })),
    watchRead: vi.fn(), watchStop: vi.fn(async () => {}),
  };
  const workspace = new IdeWorkspace(api as unknown as IdeApi);
  workspace.bind('one', 4, binding()); bindEditorFilesystem(workspace);
  cleanups.push(() => workspace.stopWatching());
  const resource = (path = 'schema.json') => URI.from({ scheme: 'codeswitchos', authority: 'project', path: `/${workspace.scopeKey}/${path}` });
  return { api, workspace, resource };
}
function observe() {
  const changed: string[] = [];
  const listener = editorFileProvider.onDidChangeFile(events => changed.push(...events.map(event => event.resource.toString())));
  cleanups.push(() => listener.dispose()); return changed;
}

describe('extension filesystem scope and editor ownership', () => {
  it('rejects a disk reply that arrives after switching working copies in the same project', async () => {
    const { api, workspace, resource } = fixture(), disk = deferred<IdeFile>();
    api.readFile.mockReturnValueOnce(disk.promise);
    const reading = editorFileProvider.readFile(resource());
    const rejected = expect(reading).rejects.toMatchObject({ code: 'NoPermissions' });
    expect(api.readFile).toHaveBeenCalledWith({ expectedProjectId: 'one', expectedProjectRevision: 4, workingCopy: binding(), path: 'schema.json' });
    workspace.bind('one', 4, binding('agent')); bindEditorFilesystem(workspace);
    disk.resolve(file('original copy data')); await rejected;
  });

  it('rejects a read from an earlier binding even after switching back to the same copy', async () => {
    const { api, workspace, resource } = fixture(), disk = deferred<IdeFile>();
    api.readFile.mockReturnValueOnce(disk.promise);
    const reading = editorFileProvider.readFile(resource());
    const rejected = expect(reading).rejects.toMatchObject({ code: 'NoPermissions' });
    workspace.bind('one', 4, binding('agent')); bindEditorFilesystem(workspace);
    workspace.bind('one', 4, binding()); bindEditorFilesystem(workspace);
    disk.resolve(file('reply from previous binding')); await rejected;
    expect(new TextDecoder().decode(await editorFileProvider.readFile(resource()))).toBe('saved schema');
  });

  it('uses a buffer opened and edited while its disk read was pending', async () => {
    const { api, workspace, resource } = fixture(), disk = deferred<IdeFile>();
    api.readFile.mockReturnValueOnce(disk.promise);
    const reading = editorFileProvider.readFile(resource());
    await workspace.openFile('schema.json'); workspace.editFile('schema.json', 'current unsaved schema');
    disk.resolve(file('old disk schema'));
    expect(new TextDecoder().decode(await reading)).toBe('current unsaved schema');
    expect(api.saveFile).not.toHaveBeenCalled();
  });

  it('publishes current-copy native events and ignores an old-copy watcher reply', async () => {
    const { api, workspace, resource } = fixture(), changed = observe();
    await workspace.startWatching();
    api.watchRead.mockResolvedValueOnce({ watchId: 'watch-original', binding: binding(), sequence: 1, changes: [{ sequence: 1, path: 'schema.json' }], rescan: false, error: null });
    await workspace.pollWatching(); expect(changed).toEqual([resource().toString()]); changed.length = 0;
    const late = deferred<IdeWatch>(); api.watchRead.mockReturnValueOnce(late.promise);
    const polling = workspace.pollWatching();
    workspace.bind('one', 4, binding('agent')); bindEditorFilesystem(workspace);
    late.resolve({ watchId: 'watch-original', binding: binding(), sequence: 2, changes: [{ sequence: 2, path: 'old-private.json' }], rescan: false, error: null });
    await polling; expect(changed).toEqual([]);
    await workspace.openFile('schema.json'); changed.length = 0;
    workspace.editFile('schema.json', 'agent draft'); expect(changed).toEqual([resource().toString()]);
  });

  it('invalidates a discarded buffer when reads return to saved disk content', async () => {
    const { workspace, resource } = fixture(), changed = observe();
    await workspace.openFile('schema.json'); workspace.editFile('schema.json', 'unsaved schema'); changed.length = 0;
    workspace.closeFile('schema.json');
    expect(changed).toEqual([resource().toString()]);
    expect(new TextDecoder().decode(await editorFileProvider.readFile(resource()))).toBe('saved schema');
  });

  it('retains the second watch when another registration for the same resource is disposed', async () => {
    const { api, workspace, resource } = fixture(), changed = observe();
    const options = { recursive: false, excludes: [] };
    const first = editorFileProvider.watch(resource(), options), second = editorFileProvider.watch(resource(), options);
    cleanups.push(() => first.dispose(), () => second.dispose()); first.dispose();
    await workspace.startWatching();
    api.watchRead.mockResolvedValueOnce({ watchId: 'watch-original', binding: binding(), sequence: 1, changes: [], rescan: true, error: null });
    await workspace.pollWatching(); expect(changed).toEqual([resource().toString()]);
  });

  it('invalidates a previously read schema on native rescan when only its directory is watched', async () => {
    const { api, workspace, resource } = fixture(), changed = observe();
    const directoryWatch = editorFileProvider.watch(resource(''), { recursive: true, excludes: [] });
    cleanups.push(() => directoryWatch.dispose());
    expect(new TextDecoder().decode(await editorFileProvider.readFile(resource()))).toBe('saved schema');
    await workspace.startWatching(); changed.length = 0;
    api.watchRead.mockResolvedValueOnce({ watchId: 'watch-original', binding: binding(), sequence: 1, changes: [], rescan: true, error: null });
    await workspace.pollWatching();
    // A directory UPDATED event does not match a file URI or a **/*.json watcher.
    expect(changed).toContain(resource().toString());
  });

  it('rejects every extension-side mutation without reaching native file mutations', async () => {
    const { api, resource } = fixture(), uri = resource();
    await expect(editorFileProvider.writeFile(uri, new Uint8Array([1]), { create: true, overwrite: true, unlock: false, atomic: false })).rejects.toMatchObject({ code: 'NoPermissions' });
    await expect(editorFileProvider.delete(uri, { recursive: true, useTrash: true, atomic: false })).rejects.toMatchObject({ code: 'NoPermissions' });
    await expect(editorFileProvider.mkdir(uri)).rejects.toMatchObject({ code: 'NoPermissions' });
    await expect(editorFileProvider.rename(uri, resource('other.json'), { overwrite: true })).rejects.toMatchObject({ code: 'NoPermissions' });
    expect(api.saveFile).not.toHaveBeenCalled(); expect(api.changeEntry).not.toHaveBeenCalled();
  });

  it('rejects misbound native replies and bounds the encoded file size', async () => {
    const { api, resource } = fixture();
    api.readFile.mockResolvedValueOnce({ ...file(), projectId: 'other' });
    await expect(editorFileProvider.readFile(resource())).rejects.toMatchObject({ code: 'NoPermissions' });
    api.readFile.mockResolvedValueOnce(file('private', 'other.json'));
    await expect(editorFileProvider.readFile(resource())).rejects.toMatchObject({ code: 'NoPermissions' });
    api.readFile.mockResolvedValueOnce(file('é'.repeat(524289)));
    await expect(editorFileProvider.readFile(resource())).rejects.toMatchObject({ code: 'FileTooLarge' });
  });
});
