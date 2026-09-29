/* First-party bridge for Red Hat YAML's public schema-contributor API.
 * Released YAML and language-server entries are never modified. */
'use strict';
const vscode = require('vscode');
const MAX_SCHEMA_BYTES = 1024 * 1024;
let lifetime;

function unavailable() {
  return new Error('Local YAML schema is unavailable in the current CodeSwitchOS working copy.');
}
function currentFolder() {
  const folders = vscode.workspace.workspaceFolders;
  if (!Array.isArray(folders) || folders.length !== 1) throw unavailable();
  const uri = folders[0].uri;
  if (uri.scheme !== 'codeswitchos' || uri.authority !== 'project' || !uri.path.startsWith('/') || uri.query || uri.fragment) throw unavailable();
  return uri;
}
function scopedSchemaUri(value, folder) {
  if (typeof value !== 'string' || value.length > 8192 || value.includes('\0') || value.includes('\\')) throw unavailable();
  const uri = vscode.Uri.parse(value, true);
  if (uri.scheme !== 'codeswitchos' || uri.authority !== 'project' || uri.query || uri.path.includes('\0') || uri.path.includes('\\')) throw unavailable();
  // Check the decoded path too, so encoded traversal cannot bypass the scope.
  if (uri.path.split('/').some(part => part === '.' || part === '..')) throw unavailable();
  const prefix = folder.path.endsWith('/') ? folder.path : `${folder.path}/`;
  if (!uri.path.startsWith(prefix) || uri.path.length === prefix.length) throw unavailable();
  // JSON-schema fragments select content inside this same file; they never
  // participate in native path resolution.
  return uri.with({ fragment: '' });
}

exports.activate = async function activate(context) {
  exports.deactivate();
  const state = { active: true, generation: 0 };
  lifetime = state;
  const subscription = vscode.workspace.onDidChangeWorkspaceFolders(() => { state.generation++; });
  context.subscriptions.push(subscription, { dispose() { state.active = false; state.generation++; } });
  const extension = vscode.extensions.getExtension('redhat.vscode-yaml');
  if (!extension) throw new Error('Enable Red Hat YAML before using local schemas.');
  const api = await extension.activate();
  if (!state.active || lifetime !== state || typeof api?.registerContributor !== 'function') throw unavailable();
  const requestSchemaContent = async value => {
    if (!state.active || lifetime !== state) throw unavailable();
    const folder = currentFolder(), generation = state.generation;
    const uri = scopedSchemaUri(value, folder);
    const bytes = await vscode.workspace.fs.readFile(uri);
    if (!state.active || lifetime !== state || generation !== state.generation || currentFolder().toString() !== folder.toString()) throw unavailable();
    if (!(bytes instanceof Uint8Array) || bytes.byteLength > MAX_SCHEMA_BYTES) throw new Error('Local YAML schema exceeds the 1 MiB limit or is not readable text.');
    return new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  };
  if (!api.registerContributor('codeswitchos', () => undefined, requestSchemaContent)) throw new Error('A CodeSwitchOS YAML schema contributor is already registered. Restart the extension host.');
};
exports.deactivate = function deactivate() {
  if (lifetime) { lifetime.active = false; lifetime.generation++; lifetime = undefined; }
};
