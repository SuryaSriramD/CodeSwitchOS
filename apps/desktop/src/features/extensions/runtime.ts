import { extensionAssetBytes } from './asset-bytes';
import { getEditorThemePreference, saveEditorThemePreference, resolveEditorTheme, observeEditorAppearance } from './editor-theme';
import { invoke } from '@tauri-apps/api/core';
import type * as Monaco from 'monaco-editor';
import { getService, IExtensionService, IWorkbenchThemeService, ILanguageFeaturesService, IConfigurationService } from '@codingame/monaco-vscode-api';
import { registerExtension, ExtensionHostKind, type IExtensionManifest, type RegisterLocalExtensionResult } from '@codingame/monaco-vscode-api/extensions';
import { CancellationToken } from '@codingame/monaco-vscode-api/vscode/vs/base/common/cancellation';
import { withStoppedExtensionHosts } from '../ide/editor-services';
import { editorLifecycle } from '../ide/editor-lifecycle';
// Keep a same-origin package asset in production; data: inlining is disallowed by CSP.
import yamlSchemaAdapterUrl from './yaml-schema-adapter.cjs?url&no-inline';

export interface RuntimePackage {
  id: string; version: string; hash: string; manifest: IExtensionManifest;
  assets: Record<string, unknown>; profile: string; activationGeneration: string; browserEntry: string | null;
  files: { path: string; size: number; sha256: string; mimeType: string }[];
}
import { EXTENSIONS_CHANGED, EXTENSION_RUNTIME_CHANGED, extensionRuntime } from './host';
let installed = false, catalogueGeneration = 0, refreshQueue = Promise.resolve();
export interface ActiveRuntimePackage {
  registration: RegisterLocalExtensionResult;
  files: { dispose(): void }[];
  urls: string[];
}
let active: ActiveRuntimePackage[] = [];
const announce = () => window.dispatchEvent(new Event(EXTENSION_RUNTIME_CHANGED));
let themeObserver: (() => void) | undefined;
let themeGeneration = 0, themeQueue = Promise.resolve();
function applyEditorTheme(name = getEditorThemePreference()) {
  const generation = ++themeGeneration, theme = resolveEditorTheme(name);
  themeQueue = themeQueue.catch(() => undefined).then(async () => {
    if (generation !== themeGeneration) return;
    const service = await getService(IWorkbenchThemeService);
    const themes = await service.getColorThemes();
    if (generation !== themeGeneration) return;
    // The VS Code service expects its internal registry ID, not the settingsId
    // contributed by the extension manifest. Unknown strings silently return null.
    const registered = themes.find(value => value.settingsId === theme || value.id === theme);
    if (!registered) throw new Error(`The selected theme “${theme}” is not enabled.`);
    const applied = await service.setColorTheme(registered.id, undefined);
    if (!applied) throw new Error(`The selected theme “${theme}” could not be applied.`);
    if (generation === themeGeneration && extensionRuntime.delete('editor-theme')) announce();
  }).catch(error => {
    extensionRuntime.set('editor-theme', { status: `Editor theme unavailable: ${String(error)}`, themes: [], error: true });
    announce();
  });
  return themeQueue;
}
function observeTheme() {
  themeObserver ??= observeEditorAppearance(() => applyEditorTheme());
}
export function selectExtensionTheme(_monaco: typeof Monaco, name: string) {
  saveEditorThemePreference(name);
  // Before any editor opens, keep the preference without starting its services.
  // The first restore applies it after service initialization.
  if (themeObserver) void applyEditorTheme(name);
}
export function restoreExtensionTheme(_monaco: typeof Monaco) { observeTheme(); return applyEditorTheme(); }
if (import.meta.hot) import.meta.hot.dispose(() => { themeObserver?.(); themeObserver = undefined; themeGeneration++; });
export async function verifiedExtensionAsset(pkg: RuntimePackage, file: RuntimePackage['files'][number]) {
  if (!file.path || file.path.startsWith('/') || file.path.includes('\\') || file.path.split('/').some(part => !part || part === '.' || part === '..')) throw Error('Invalid package-relative asset.');
  const response = await invoke<unknown>('read_extension_asset', { request: { id: pkg.id, hash: pkg.hash, activationGeneration: pkg.activationGeneration, path: file.path } });
  const bytes = extensionAssetBytes(response, file.size);
  const digest = [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map(value => value.toString(16).padStart(2, '0')).join('');
  if (digest !== file.sha256) throw Error('Extension asset verification failed.');
  return bytes;
}
function supportedManifest(pkg: RuntimePackage): IExtensionManifest {
  const { main: _main, browser: _browser, ...manifest } = structuredClone(pkg.manifest);
  // Entries remain byte-for-byte upstream; remote schema contributions are disabled.
  return {
    ...manifest,
    ...(pkg.browserEntry ? { browser: pkg.browserEntry } : {}),
    ...(manifest.contributes?.jsonValidation ? { contributes: {
      ...manifest.contributes,
      jsonValidation: manifest.contributes.jsonValidation.filter(item => !/^[a-z][a-z\d+.-]*:/i.test(item.url)),
    } } : {}),
  };
}
/** Files must exist before deltaExtensions processes NLS and declarative contributions. */
export async function registerRuntimePackage(pkg: RuntimePackage, isCurrent: () => boolean): Promise<ActiveRuntimePackage> {
  if (!pkg.activationGeneration || pkg.files.length > 4096) throw Error('Invalid activation descriptor.');
  const assertCurrent = () => { if (!isCurrent()) throw Error('Extension activation was superseded.'); };
  const prepared: { file: RuntimePackage['files'][number]; bytes: ArrayBuffer }[] = [];
  assertCurrent();
  for (const file of pkg.files) {
    const bytes = await verifiedExtensionAsset(pkg, file); assertCurrent();
    prepared.push({ file, bytes });
  }
  const registration = registerExtension(supportedManifest(pkg), ExtensionHostKind.LocalWebWorker, { path: `/codeswitch-extensions/${pkg.hash}/${pkg.activationGeneration}` });
  const item: ActiveRuntimePackage = { registration, files: [], urls: [] };
  try {
    // No await in this loop: registerExtension queues contribution processing on
    // a microtask, so all virtual files must be registered before yielding.
    for (const { file, bytes } of prepared) {
      const url = URL.createObjectURL(new Blob([bytes], { type: file.mimeType })); item.urls.push(url);
      item.files.push(registration.registerFileUrl(file.path, url, { mimeType: file.mimeType, size: file.size }));
    }
    await registration.whenReady(); assertCurrent();
    return item;
  } catch (error) {
    await disposeRuntimePackage(item); throw error;
  }
}
export async function disposeRuntimePackage(item: ActiveRuntimePackage) {
  try { await item.registration.dispose(); }
  finally {
    try { for (const file of item.files) file.dispose(); }
    finally { item.urls.forEach(url => URL.revokeObjectURL(url)); }
  }
}
/** First-party glue for YAML's public custom-schema API; upstream entries stay unchanged. */
export async function registerYamlSchemaAdapter(): Promise<ActiveRuntimePackage> {
  const registration = registerExtension({
    publisher: 'codeswitchos', name: 'yaml-workspace-schemas', version: '1.0.0',
    engines: { vscode: '^1.106.0' }, browser: 'adapter.cjs',
    extensionDependencies: ['redhat.vscode-yaml'], activationEvents: ['*'],
  }, ExtensionHostKind.LocalWebWorker, { path: '/codeswitch-builtins/yaml-workspace-schemas' });
  const item: ActiveRuntimePackage = { registration, files: [], urls: [] };
  try {
    item.files.push(registration.registerFileUrl('adapter.cjs', new URL(yamlSchemaAdapterUrl, location.href).href, { mimeType: 'application/javascript' }));
    await registration.whenReady(); return item;
  } catch (error) { await disposeRuntimePackage(item); throw error; }
}
async function refresh() {
  return withStoppedExtensionHosts('Local extensions changed', async () => {
  const generation = catalogueGeneration;
  for (const item of active) await disposeRuntimePackage(item);
  active = []; extensionRuntime.clear(); announce();
  try {
    const packages = '__TAURI_INTERNALS__' in window ? await invoke<RuntimePackage[]>('get_extension_runtime') : [];
    let yamlRegistered = false;
    for (const pkg of packages) {
      try {
        const item = await registerRuntimePackage(pkg, () => generation === catalogueGeneration);
        const manifest = supportedManifest(pkg);
        active.push(item);
        if (pkg.id === 'redhat.vscode-yaml') yamlRegistered = true;
        extensionRuntime.set(pkg.id, { status: pkg.browserEntry ? 'Ready · browser worker starts on language activation' : 'Contributions active', themes: (manifest.contributes?.themes ?? []).map(theme => theme.id ?? theme.label) });
      } catch (error) {
        extensionRuntime.set(pkg.id, { status: `Unavailable: ${String(error)}`, themes: [] });
      }
      announce();
    }
    if (yamlRegistered && generation === catalogueGeneration) {
      try { active.push(await registerYamlSchemaAdapter()); extensionRuntime.set('codeswitchos.yaml-workspace-schemas', { status: 'Local YAML schemas are starting', themes: [] }); }
      catch (error) { extensionRuntime.set('codeswitchos.yaml-workspace-schemas', { status: `Local YAML schemas unavailable: ${String(error)}`, themes: [], error: true }); }
    }
  } finally { announce(); }
  });
}
export function installExtensionContributions(monaco: typeof Monaco) {
  if (installed) return; installed = true;
  const schedule = () => { catalogueGeneration++; editorLifecycle.invalidate(); refreshQueue = refreshQueue.then(refresh).then(() => restoreExtensionTheme(monaco)).catch(error => { extensionRuntime.set('runtime', { status: String(error), themes: [], error: true }); announce(); }); };
  window.addEventListener(EXTENSIONS_CHANGED, schedule);
  void getService(IExtensionService).then(extensions => extensions.onDidChangeExtensionsStatus(() => {
    for (const [id, status] of Object.entries(extensions.getExtensionsStatus())) {
      const value = extensionRuntime.get(id); if (!value) continue;
      value.error = status.runtimeErrors.length > 0;
      value.status = status.runtimeErrors.length ? `Activation failed: ${String(status.runtimeErrors[0])}` : status.activationTimes ? 'Active · VS Code browser extension host' : value.status;
    }
    announce();
  }));
  schedule();
}
/** Results are applied in one undoable buffer edit and never save directly. */
export async function formatExtensionDocument(monaco: typeof Monaco, model: Monaco.editor.ITextModel, range?: Monaco.IRange, canEdit: () => boolean = () => true) {
  const version = model.getVersionId(), activation = editorLifecycle.generation, uri = model.uri.toString();
  const service = await getService(ILanguageFeaturesService);
  const configuration = await getService(IConfigurationService);
  const preferred = configuration.getValue<string>('editor.defaultFormatter', { resource: model.uri, overrideIdentifier: model.getLanguageId() });
  const options = { tabSize: model.getOptions().tabSize, insertSpaces: model.getOptions().insertSpaces };
  const providers = range ? service.documentRangeFormattingEditProvider.ordered(model) : service.documentFormattingEditProvider.ordered(model);
  const provider = providers.find(value => value.extensionId?.value === preferred) ?? (!preferred ? providers[0] : undefined);
  if (!provider) throw Error('The selected formatter is not active for this file. Enable it in Extensions.');
  const edits = range && 'provideDocumentRangeFormattingEdits' in provider
    ? await provider.provideDocumentRangeFormattingEdits(model, monaco.Range.lift(range), options, CancellationToken.None)
    : 'provideDocumentFormattingEdits' in provider ? await provider.provideDocumentFormattingEdits(model, options, CancellationToken.None) : [];
  if (!canEdit() || model.isDisposed() || model.getVersionId() !== version || editorLifecycle.generation !== activation || model.uri.toString() !== uri) throw Error('The document or working copy changed during formatting. Run formatting again.');
  if (edits == null) return;
  if (!Array.isArray(edits) || edits.length > 10000) throw Error('Formatter returned invalid edits.');
  let previous = model.getValueLength() + 1;
  const checked = edits.map(edit => {
    const value = monaco.Range.lift(edit.range);
    if (!value.equalsRange(model.validateRange(value)) || typeof edit.text !== 'string') throw Error('Formatter returned an invalid range.');
    return { range: value, text: edit.text, start: model.getOffsetAt(value.getStartPosition()), end: model.getOffsetAt(value.getEndPosition()) };
  }).sort((a, b) => b.start - a.start);
  for (const edit of checked) { if (edit.end > previous) throw Error('Formatter returned overlapping edits.'); previous = edit.start; }
  model.pushStackElement(); model.pushEditOperations([], checked.map(({ range, text }) => ({ range, text })), () => null); model.pushStackElement();
}
