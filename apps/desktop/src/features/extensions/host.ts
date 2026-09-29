import type * as Monaco from 'monaco-editor';

// Keep the application shell independent of the editor's heavy service graph.
export const EXTENSIONS_CHANGED = 'codeswitch-extensions-changed';
export const EXTENSION_RUNTIME_CHANGED = 'codeswitch-extension-runtime-changed';
export const extensionRuntime = new Map<string, { status: string; themes: string[]; error?: boolean }>();
export function selectExtensionTheme(monaco: typeof Monaco, name: string) {
  void import('./runtime').then(runtime => runtime.selectExtensionTheme(monaco, name));
}
export function restoreExtensionTheme(monaco: typeof Monaco) {
  return import('./runtime').then(runtime => runtime.restoreExtensionTheme(monaco));
}
export function installExtensionContributions(monaco: typeof Monaco) {
  void import('./runtime').then(runtime => runtime.installExtensionContributions(monaco));
}
export async function formatExtensionDocument(monaco: typeof Monaco, model: Monaco.editor.ITextModel, range?: Monaco.IRange, canEdit?: () => boolean) {
  return (await import('./runtime')).formatExtensionDocument(monaco, model, range, canEdit);
}
