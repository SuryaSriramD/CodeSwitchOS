import { initialize, getService, IExtensionService, ITextFileService } from '@codingame/monaco-vscode-api';
import getExtensions from '@codingame/monaco-vscode-extensions-service-override';
import getFiles from '@codingame/monaco-vscode-files-service-override';
import getConfiguration, { updateUserConfiguration, reinitializeWorkspace } from '@codingame/monaco-vscode-configuration-service-override';
import getModels from '@codingame/monaco-vscode-model-service-override';
import getLanguages from '@codingame/monaco-vscode-languages-service-override';
import getTextmate from '@codingame/monaco-vscode-textmate-service-override';
import getTheme from '@codingame/monaco-vscode-theme-service-override';
import getOutput from '@codingame/monaco-vscode-output-service-override';
import getNotifications from '@codingame/monaco-vscode-notifications-service-override';
import getEditor from '@codingame/monaco-vscode-editor-service-override';
import { registerAssets } from '@codingame/monaco-vscode-api/assets';
import { URI } from '@codingame/monaco-vscode-api/vscode/vs/base/common/uri';
import editorWorkerUrl from '@codingame/monaco-vscode-api/workers/editor.worker?worker&url';
import extensionWorkerUrl from '@codingame/monaco-vscode-api/workers/extensionHost.worker?worker&url';
import textmateWorkerUrl from '@codingame/monaco-vscode-textmate-service-override/worker?worker&url';
import '@codingame/monaco-vscode-json-default-extension';
import '@codingame/monaco-vscode-css-default-extension';
import '@codingame/monaco-vscode-html-default-extension';
import '@codingame/monaco-vscode-json-language-features-default-extension';
import '@codingame/monaco-vscode-css-language-features-default-extension';
import '@codingame/monaco-vscode-html-language-features-default-extension';
import '@codingame/monaco-vscode-theme-defaults-default-extension';
import '@codingame/monaco-vscode-typescript-basics-default-extension';
import '@codingame/monaco-vscode-rust-default-extension';
import { bindEditorFilesystem, editorResourcePath } from './editor-filesystem';
import type { IdeWorkspace } from './workspace';
import { stopExtensionWorkerTrees } from '../extensions/worker-boundary';
import { editorLifecycle } from './editor-lifecycle';
import { resolveEditorTheme } from '../extensions/editor-theme';
import { savedExtensionPreferences, validateExtensionPreferences, preferencesKey, type ExtensionPreferences } from '../extensions/settings';

// One service stack for the existing embedded editor, never a second workbench.
let initialization: Promise<void> | undefined;
let activeWorkspace: IdeWorkspace | undefined;
let scopeKey: string | null = null;

export const EDITOR_COPY_CHANGED = 'codeswitch-editor-copy-changed';
export function initializeEditorServices() {
  return initialization ??= (async () => {
    self.MonacoEnvironment = {
      getWorkerUrl: (_id, label) => new URL(label === 'extensionHostWorkerMain' ? extensionWorkerUrl : label === 'TextMateWorker' ? textmateWorkerUrl : label === 'webWorkerExtensionHostIframe' ? '/editor-extension-host.html' : editorWorkerUrl, location.href).href,
      getWorkerOptions: () => ({ type: 'module' }),
    };
    registerAssets({ 'vs/workbench/services/extensions/worker/webWorkerExtensionHostIframe.html': new URL('editor-extension-host.html', document.baseURI).href });
    await initialize({
      ...getFiles(), ...getExtensions({ enableWorkerExtensionHost: true }), ...getConfiguration(),
      ...getModels(), ...getLanguages(), ...getTextmate(), ...getTheme(), ...getOutput(), ...getNotifications(),
      ...getEditor(async (reference) => {
        if (!activeWorkspace) return undefined;
        const path = editorResourcePath(reference.object.textEditorModel.uri, activeWorkspace);
        await activeWorkspace.openFile(path, 1);
        return undefined;
      }),
    });
    await applyPreferences(savedExtensionPreferences('default'));
  })();
}
async function applyPreferences(preferences: ExtensionPreferences) {
    const schemas = Object.fromEntries(preferences.schemas.map(item => [URI.from({ scheme: 'codeswitchos', authority: 'project', path: `/${scopeKey}/${item.path}` }).toString(), item.pattern]));
    await updateUserConfiguration(JSON.stringify({
      'files.autoSave': 'off', 'files.hotExit': 'off', 'telemetry.telemetryLevel': 'off',
      'workbench.colorTheme': resolveEditorTheme(),
      'yaml.telemetry.enabled': false, 'redhat.telemetry.enabled': false,
      'yaml.schemaStore.enable': false, 'yaml.schemaStore.url': '', 'yaml.format.enable': false,
      'json.schemaDownload.enable': false, 'prettier.useEditorConfig': false,
      'prettier.requireConfig': false, 'prettier.resolveGlobalModules': false,
      'editor.defaultFormatter': preferences.formatter === 'automatic' ? null : preferences.formatter, 'editor.formatOnSave': false,
      'prettier.semi': preferences.semi, 'prettier.singleQuote': preferences.singleQuote, 'prettier.tabWidth': preferences.tabWidth, 'prettier.printWidth': preferences.printWidth, 'yaml.schemas': schemas,
    }));
}
export async function withStoppedExtensionHosts<T>(reason: string, work: () => Promise<T>): Promise<T> {
  await initializeEditorServices();
  return editorLifecycle.enqueue(async generation => {
    const extensions = await getService(IExtensionService);
    await stopExtensionWorkerTrees();
    if (!await extensions.stopExtensionHosts(reason, true)) throw Error('Extensions are still stopping. Retry after they stop.');
    try { return await work(); } finally { if (generation === editorLifecycle.generation) await extensions.startExtensionHosts(); }
  });
}
export async function configureEditorExtensions(workspace: IdeWorkspace, expectedKey: string, preferences: ExtensionPreferences) {
  const checked = validateExtensionPreferences(preferences);
  await bindEditorServices(workspace);
  await withStoppedExtensionHosts('Extension settings changed', async () => {
    if (workspace.scopeKey !== expectedKey || scopeKey !== expectedKey) throw Error('Working copy changed. Reopen its extension settings.');
    await applyPreferences(checked);
    localStorage.setItem(preferencesKey(expectedKey), JSON.stringify(checked));
  });
}
export async function bindEditorServices(workspace: IdeWorkspace | undefined) {
  await initializeEditorServices();
  const key = workspace?.scopeKey ?? null;
  const run = async () => {
    if ((workspace?.scopeKey ?? null) !== key) throw Error('Working copy changed while the editor was opening.');
    activeWorkspace = workspace;
    const textFiles = await getService(ITextFileService);
    for (const model of textFiles.files.models) {
      if (model.resource.scheme === 'codeswitchos' && !model.resource.path.startsWith(`/${key}/`)) {
        // The native checkpoint owner retains these drafts. Do not expose another
        // copy's in-memory documents to the new extension host or write them to disk.
        await model.revert({ soft: true }); model.dispose();
      }
    }
    bindEditorFilesystem(workspace); scopeKey = key;
    await reinitializeWorkspace(key ? { id: key, uri: URI.from({ scheme: 'codeswitchos', authority: 'project', path: `/${key}/` }) } : { id: 'codeswitch-empty' });
    await applyPreferences(key ? savedExtensionPreferences(key) : savedExtensionPreferences('default'));
    window.dispatchEvent(new Event(EDITOR_COPY_CHANGED));
  };
  if (scopeKey === key && activeWorkspace === workspace) return;
  return withStoppedExtensionHosts('Working copy changed', run);
}
