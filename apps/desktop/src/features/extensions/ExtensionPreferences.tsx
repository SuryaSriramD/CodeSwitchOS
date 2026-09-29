import { useEffect, useState } from 'react';
import type { IdeWorkspace } from '../ide/workspace';
import { savedExtensionPreferences, type ExtensionPreferences as Preferences } from './settings';

export function ExtensionPreferences({ workspace }: { workspace: IdeWorkspace }) {
  const key = workspace.scopeKey;
  const [value, setValue] = useState<Preferences | null>(() => key ? savedExtensionPreferences(key) : null);
  const [busy, setBusy] = useState(false), [message, setMessage] = useState<string | null>(null);
  useEffect(() => { setValue(key ? savedExtensionPreferences(key) : null); setMessage(null); }, [key]);
  if (!value || !key || !workspace.workingCopy) return <p>Open a project file to configure its formatter and YAML schemas.</p>;
  const update = (change: Partial<Preferences>) => setValue({ ...value, ...change });
  return <details><summary>Formatter and YAML settings</summary><form onSubmit={event => {
    event.preventDefault(); setBusy(true); setMessage(null);
    void import('../ide/editor-services').then(services => services.configureEditorExtensions(workspace, key, value)).then(() => setMessage('Settings saved for this working copy.')).catch(error => setMessage(String(error))).finally(() => setBusy(false));
  }}>
    <label>Default formatter<select value={value.formatter} onChange={event => update({ formatter: event.target.value as Preferences['formatter'] })}><option value="esbenp.prettier-vscode">Prettier</option><option value="automatic">First available formatter</option></select></label>
    <label><input type="checkbox" checked={value.semi} onChange={event => update({ semi: event.target.checked })} />Semicolons</label>
    <label><input type="checkbox" checked={value.singleQuote} onChange={event => update({ singleQuote: event.target.checked })} />Single quotes</label>
    <label>Indent width<input type="number" min={1} max={8} value={value.tabWidth} onChange={event => update({ tabWidth: Number(event.target.value) })} /></label>
    <label>Print width<input type="number" min={40} max={240} value={value.printWidth} onChange={event => update({ printWidth: Number(event.target.value) })} /></label>
    <h4>Local YAML schemas</h4><p>Add a JSON schema inside this working copy, including a schema you imported. Automatic downloads are disabled.</p>
    {value.schemas.map((schema, index) => <fieldset key={index}><label>Schema path<input aria-label={`Schema path ${index + 1}`} value={schema.path} placeholder="schemas/config.json" onChange={event => update({ schemas: value.schemas.map((item, i) => i === index ? { ...item, path: event.target.value } : item) })} /></label><label>File pattern<input aria-label={`Schema pattern ${index + 1}`} value={schema.pattern} placeholder="**/*.yaml" onChange={event => update({ schemas: value.schemas.map((item, i) => i === index ? { ...item, pattern: event.target.value } : item) })} /></label><button type="button" onClick={() => update({ schemas: value.schemas.filter((_, i) => i !== index) })}>Remove schema</button></fieldset>)}
    <button type="button" disabled={value.schemas.length >= 16 || busy} onClick={() => update({ schemas: [...value.schemas, { path: '', pattern: '**/*.yaml' }] })}>Add schema</button>
    <button type="submit" disabled={busy}>Save extension settings</button>
    {message && <p role="status">{message}</p>}
    <p>Format with Shift–Option–F or the editor menu. Formatting changes the buffer; Save retains file conflict checks.</p>
  </form></details>;
}
