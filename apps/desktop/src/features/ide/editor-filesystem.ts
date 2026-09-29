import { Emitter, Event } from '@codingame/monaco-vscode-api/vscode/vs/base/common/event';
import { FileSystemProviderCapabilities, FileSystemProviderError, FileSystemProviderErrorCode, FileType, FileChangeType, registerCustomProvider, type IFileChange, type IFileSystemProviderWithFileReadWriteCapability } from '@codingame/monaco-vscode-files-service-override';
import { URI } from '@codingame/monaco-vscode-api/vscode/vs/base/common/uri';
import type { IdeWorkspace } from './workspace';

let current: IdeWorkspace | undefined;
let bindingGeneration = 0;
const readPaths = new Set<string>();
const denied = () => FileSystemProviderError.create('Use CodeSwitchOS file controls to save or change files.', FileSystemProviderErrorCode.NoPermissions);
const changes = new Emitter<readonly IFileChange[]>();
const watches = new Map<string, number>();
let unsubscribe: (() => void)[] = [];
export function bindEditorFilesystem(workspace: IdeWorkspace | undefined) {
  unsubscribe.forEach(dispose => dispose()); unsubscribe = []; current = workspace; bindingGeneration++; readPaths.clear();
  if (!workspace) return;
  const key = workspace.scopeKey, generation = bindingGeneration;
  let buffers = new Map(workspace.documents.map(file => [file.path, file.content]));
  const publish = (paths: string[]) => changes.fire([...new Set(paths)].map(path => ({ type: FileChangeType.UPDATED, resource: URI.from({ scheme: 'codeswitchos', authority: 'project', path: `/${key}/${path}` }) })));
  unsubscribe.push(workspace.onFilesChanged(event => {
    if (current !== workspace || workspace.scopeKey !== key || bindingGeneration !== generation || event.scopeKey !== key) return;
    publish(event.rescan ? [...readPaths, ...[...watches.keys()].filter(path => path.startsWith(`/${key}/`)).map(path => path.slice(`/${key}/`.length))] : event.paths);
  }), workspace.subscribe(() => {
    if (current !== workspace || workspace.scopeKey !== key || bindingGeneration !== generation) return;
    const next = new Map(workspace.documents.map(file => [file.path, file.content]));
    const changed = [...new Set([...next.keys(), ...buffers.keys()])].filter(path => buffers.get(path) !== next.get(path));
    buffers = next; if (changed.length) publish(changed);
  }));
}
export function editorResourcePath(resource: URI, workspace = current): string {
  const prefix = `/${workspace?.scopeKey}/`;
  if (!workspace?.workingCopy || resource.scheme !== 'codeswitchos' || resource.authority !== 'project' || !resource.path.startsWith(prefix)) throw denied();
  const path = resource.path.slice(prefix.length);
  if (path.split('/').some(part => part === '..' || part === '.') || path.includes('\\') || path.includes('\0')) throw denied();
  return path;
}
function snapshot(resource: URI) {
  const workspace = current!;
  const path = editorResourcePath(resource, workspace);
  const key = workspace.scopeKey, generation = bindingGeneration;
  const scope = { expectedProjectId: workspace.projectId!, expectedProjectRevision: workspace.projectRevision, workingCopy: workspace.workingCopy! };
  return { workspace, path, scope, assertCurrent() { if (current !== workspace || bindingGeneration !== generation || workspace.scopeKey !== key || workspace.projectRevision !== scope.expectedProjectRevision) throw denied(); } };
}
export const editorFileProvider: IFileSystemProviderWithFileReadWriteCapability = {
  capabilities: FileSystemProviderCapabilities.FileReadWrite | FileSystemProviderCapabilities.PathCaseSensitive,
  onDidChangeCapabilities: Event.None, onDidChangeFile: changes.event,
  watch: resource => { editorResourcePath(resource); watches.set(resource.path, (watches.get(resource.path) ?? 0) + 1); let disposed = false; return { dispose() { if (disposed) return; disposed = true; const count = (watches.get(resource.path) ?? 1) - 1; if (count) watches.set(resource.path, count); else watches.delete(resource.path); } }; },
  async stat(resource) {
    const bound = snapshot(resource);
    if (!bound.path) return { type: FileType.Directory, ctime: 0, mtime: 0, size: 0 };
    const parent = bound.path.split('/').slice(0, -1).join('/');
    const result = await bound.workspace.api.listDirectory({ ...bound.scope, path: parent }); bound.assertCurrent();
    const entry = result.entries.find(value => value.path === bound.path);
    if (!entry || entry.kind === 'symlink' || entry.kind === 'other') throw FileSystemProviderError.create('File unavailable in this working copy.', FileSystemProviderErrorCode.FileNotFound);
    return { type: entry.kind === 'directory' ? FileType.Directory : FileType.File, ctime: 0, mtime: 0, size: entry.size };
  },
  async readdir(resource) {
    const bound = snapshot(resource);
    const result = await bound.workspace.api.listDirectory({ ...bound.scope, path: bound.path }); bound.assertCurrent();
    return result.entries.filter(entry => entry.kind === 'file' || entry.kind === 'directory').map(entry => [entry.name, entry.kind === 'directory' ? FileType.Directory : FileType.File]);
  },
  async readFile(resource) {
    const bound = snapshot(resource);
    const open = bound.workspace.documents.find(value => value.path === bound.path);
    const disk = open ? null : await bound.workspace.api.readFile({ ...bound.scope, path: bound.path });
    bound.assertCurrent();
    if (disk && (disk.projectId !== bound.scope.expectedProjectId || disk.path !== bound.path)) throw denied();
    const content = bound.workspace.documents.find(value => value.path === bound.path)?.content ?? disk?.content;
    if (content === undefined) throw denied();
    const bytes = new TextEncoder().encode(content);
    if (bytes.length > 1024 * 1024) throw FileSystemProviderError.create('Extension file exceeds 1 MiB.', FileSystemProviderErrorCode.FileTooLarge);
    if (!readPaths.has(bound.path) && readPaths.size >= 4096) throw FileSystemProviderError.create("Close and reopen this working copy before reading more extension files.", FileSystemProviderErrorCode.Unavailable);
    readPaths.add(bound.path);
    return bytes;
  },
  async writeFile() { throw denied(); }, async delete() { throw denied(); }, async mkdir() { throw denied(); }, async rename() { throw denied(); },
};
registerCustomProvider('codeswitchos', editorFileProvider);
