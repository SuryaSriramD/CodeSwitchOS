import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
const calls = vi.hoisted(() => ({ invoke: vi.fn(), register: vi.fn(), file: vi.fn(), ready: vi.fn(), dispose: vi.fn(), revoke: vi.fn(), create: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ invoke: calls.invoke }));
vi.mock('@codingame/monaco-vscode-api', () => ({ getService: vi.fn(), IExtensionService: 'extensions', IWorkbenchThemeService: 'theme', ILanguageFeaturesService: 'language', IConfigurationService: 'configuration' }));
vi.mock('@codingame/monaco-vscode-api/extensions', () => ({ registerExtension: calls.register, ExtensionHostKind: { LocalWebWorker: 2 } }));
vi.mock('../ide/editor-services', () => ({ withStoppedExtensionHosts: vi.fn() }));
import { disposeRuntimePackage, registerRuntimePackage, registerYamlSchemaAdapter, restoreExtensionTheme, selectExtensionTheme, type RuntimePackage } from './runtime';

import { getService } from '@codingame/monaco-vscode-api';
import { setAppearancePreference } from '../../appearance';
import { extensionRuntime } from './host';

const digest = '00'.repeat(32);
const BrowserURL = globalThis.URL;
const pkg: RuntimePackage = {
  id: 'test.web', version: '1', hash: 'archive-hash', activationGeneration: 'activation-one', profile: 'test', browserEntry: 'main.js', assets: {},
  manifest: { name: 'web', publisher: 'test', version: '1', engines: { vscode: '*' }, browser: 'main.js' },
  files: ['main.js', 'language-configuration.json'].map(path => ({ path, size: 2, sha256: digest, mimeType: 'text/javascript' })),
};
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(yes => { resolve = yes; }); return { promise, resolve }; }
beforeEach(() => {
  Object.values(calls).forEach(mock => mock.mockReset());
  calls.invoke.mockImplementation(async () => new Uint8Array([1, 2]).buffer);
  calls.ready.mockResolvedValue(undefined); calls.dispose.mockResolvedValue(undefined);
  calls.file.mockImplementation(() => ({ dispose: vi.fn() }));
  calls.register.mockImplementation(() => ({ registerFileUrl: calls.file, whenReady: calls.ready, dispose: calls.dispose }));
  calls.create.mockImplementation(() => `blob:test-${calls.create.mock.calls.length}`);
  vi.stubGlobal('crypto', { subtle: { digest: vi.fn(async () => new Uint8Array(32).buffer) } });
  vi.stubGlobal('URL', { createObjectURL: calls.create, revokeObjectURL: calls.revoke });
});
afterEach(() => vi.unstubAllGlobals());

describe('runtime package registration and asset lifecycle', () => {
  it('loads the first-party schema adapter through the same host lifecycle after its YAML dependency', async () => {
    // The other package tests replace URL entirely to inspect Blob cleanup.
    vi.stubGlobal('URL', BrowserURL);
    const adapter = await registerYamlSchemaAdapter();
    expect(calls.register.mock.calls[0][0]).toMatchObject({ extensionDependencies: ['redhat.vscode-yaml'], activationEvents: ['*'], browser: 'adapter.cjs' });
    expect(calls.file).toHaveBeenCalledWith('adapter.cjs', expect.any(String), { mimeType: 'application/javascript' });
    await disposeRuntimePackage(adapter);
    expect(adapter.files[0].dispose).toHaveBeenCalledOnce();
  });
  it('omits absent manifest contributions and removes remote schemas without altering the source manifest', async () => {
    await registerRuntimePackage(pkg, () => true);
    expect(calls.register.mock.calls[0][0]).not.toHaveProperty('contributes');
    const withSchemas = { ...pkg, manifest: { ...pkg.manifest, main: 'node.js', contributes: { jsonValidation: [{ fileMatch: '*.json', url: './local.json' }, { fileMatch: '*.json', url: 'https://example.invalid/schema.json' }] } } };
    await registerRuntimePackage(withSchemas, () => true);
    expect(calls.register.mock.calls[1][0].contributes.jsonValidation).toEqual([{ fileMatch: '*.json', url: './local.json' }]);
    expect(calls.register.mock.calls[1][0]).not.toHaveProperty('main');
    expect(withSchemas.manifest.contributes.jsonValidation).toHaveLength(2);
  });
  it('finishes verification before registering and exposes every file before contribution processing', async () => {
    const lastAsset = deferred<ArrayBuffer>(); calls.invoke.mockResolvedValueOnce(new Uint8Array([1, 2]).buffer).mockReturnValueOnce(lastAsset.promise);
    const pathsAtContributionProcessing: string[][] = [];
    calls.register.mockImplementation(() => {
      queueMicrotask(() => pathsAtContributionProcessing.push(calls.file.mock.calls.map(args => args[0])));
      return { registerFileUrl: calls.file, whenReady: calls.ready, dispose: calls.dispose };
    });
    const registration = registerRuntimePackage(pkg, () => true);
    await vi.waitFor(() => expect(calls.invoke).toHaveBeenCalledTimes(2));
    expect(calls.register).not.toHaveBeenCalled(); expect(calls.create).not.toHaveBeenCalled();
    lastAsset.resolve(new Uint8Array([1, 2]).buffer); await registration;
    expect(pathsAtContributionProcessing).toEqual([['main.js', 'language-configuration.json']]);
  });

  it('removes virtual files and browser mappings on disable before revoking their URLs', async () => {
    const cleanup: string[] = [];
    calls.dispose.mockImplementation(async () => { cleanup.push('extension'); });
    calls.file.mockImplementation((path: string) => ({ dispose() { cleanup.push(path); } }));
    calls.revoke.mockImplementation((url: string) => cleanup.push(url));
    const item = await registerRuntimePackage(pkg, () => true); await disposeRuntimePackage(item);
    expect(cleanup).toEqual(['extension', 'main.js', 'language-configuration.json', 'blob:test-1', 'blob:test-2']);
  });

  it('rejects an unverified asset without publishing an extension or any blob', async () => {
    calls.invoke.mockResolvedValueOnce(new Uint8Array([1]).buffer);
    await expect(registerRuntimePackage(pkg, () => true)).rejects.toThrow('size changed');
    expect(calls.register).not.toHaveBeenCalled(); expect(calls.create).not.toHaveBeenCalled();
  });

  it('cleans registered assets if contribution processing fails', async () => {
    const files = [vi.fn(), vi.fn()]; calls.file.mockImplementationOnce(() => ({ dispose: files[0] })).mockImplementationOnce(() => ({ dispose: files[1] }));
    calls.ready.mockRejectedValueOnce(new Error('activation rejected'));
    await expect(registerRuntimePackage(pkg, () => true)).rejects.toThrow('activation rejected');
    expect(calls.dispose).toHaveBeenCalledOnce(); files.forEach(dispose => expect(dispose).toHaveBeenCalledOnce()); expect(calls.revoke).toHaveBeenCalledTimes(2);
  });

  it('rejects supersession while registration is becoming ready and removes its assets', async () => {
    const ready = deferred<void>(); calls.ready.mockReturnValueOnce(ready.promise); let current = true;
    const registration = registerRuntimePackage(pkg, () => current);
    await vi.waitFor(() => expect(calls.ready).toHaveBeenCalledOnce()); current = false; ready.resolve();
    await expect(registration).rejects.toThrow('superseded'); expect(calls.dispose).toHaveBeenCalledOnce(); expect(calls.revoke).toHaveBeenCalledTimes(2);
  });

  it('cleans partial file registration and still releases assets if extension disposal fails', async () => {
    const firstFile = vi.fn();
    calls.file.mockImplementationOnce(() => ({ dispose: firstFile })).mockImplementationOnce(() => { throw Error('file registration failed'); });
    await expect(registerRuntimePackage(pkg, () => true)).rejects.toThrow('file registration failed');
    expect(firstFile).toHaveBeenCalledOnce(); expect(calls.revoke).toHaveBeenCalledTimes(2);
    calls.file.mockImplementation(() => ({ dispose: vi.fn() }));
    const item = await registerRuntimePackage(pkg, () => true); calls.dispose.mockRejectedValueOnce(new Error('descriptor removal failed'));
    await expect(disposeRuntimePackage(item)).rejects.toThrow('descriptor removal failed');
    item.files.forEach(file => expect(file.dispose).toHaveBeenCalledOnce()); expect(calls.revoke).toHaveBeenCalledTimes(4);
  });
});


describe('live editor theme service', () => {
  it('reports a missing theme and removes that error after the selected theme is enabled', async () => {
    const service = { getColorThemes: vi.fn(async () => [] as { id: string; settingsId: string }[]), setColorTheme: vi.fn(async (id: string) => ({ id })) };
    vi.mocked(getService).mockResolvedValue(service as never);
    localStorage.setItem('codeswitch.editor-theme', 'Later theme');
    await restoreExtensionTheme({} as never);
    expect(extensionRuntime.get('editor-theme')?.error).toBe(true);
    expect(service.setColorTheme).not.toHaveBeenCalled();
    service.getColorThemes.mockResolvedValue([{ id: 'internal-later-theme', settingsId: 'Later theme' }]);
    await restoreExtensionTheme({} as never);
    expect(service.setColorTheme).toHaveBeenCalledWith('internal-later-theme', undefined);
    expect(extensionRuntime.has('editor-theme')).toBe(false);
  });
  it('uses registered theme IDs and preserves an explicit extension theme when app appearance changes', async () => {
    const service = { getColorThemes: vi.fn(async () => [
      { id: 'registered-light', settingsId: 'Light Modern' },
      { id: 'registered-dark', settingsId: 'Dark Modern' },
      { id: 'registered-custom', settingsId: 'Example Midnight' },
    ]), setColorTheme: vi.fn(async (id: string) => ({ id })) };
    vi.mocked(getService).mockResolvedValue(service as never);
    localStorage.setItem('codeswitch.editor-theme', 'vs');
    setAppearancePreference('light');
    await restoreExtensionTheme({} as never);
    expect(service.setColorTheme).toHaveBeenLastCalledWith('registered-light', undefined);
    setAppearancePreference('dark');
    await vi.waitFor(() => expect(service.setColorTheme).toHaveBeenLastCalledWith('registered-dark', undefined));
    selectExtensionTheme({} as never, 'Example Midnight');
    await vi.waitFor(() => expect(service.setColorTheme).toHaveBeenLastCalledWith('registered-custom', undefined));
    const count = service.setColorTheme.mock.calls.length;
    setAppearancePreference('light');
    await Promise.resolve();
    expect(service.setColorTheme).toHaveBeenCalledTimes(count);
  });
});
