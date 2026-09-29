import { getAppearanceSnapshot, subscribeAppearance } from '../../appearance';

const key = 'codeswitch.editor-theme';
let unpersistedPreference: string | undefined;
/** `vs` was automatically saved on every editor mount by older builds. Treat
 * that legacy default as Follow appearance; explicit extension themes survive. */
export function getEditorThemePreference() {
  if (unpersistedPreference) return unpersistedPreference;
  try { const value = localStorage.getItem(key); return !value || value === 'vs' ? 'system' : value; }
  catch { return 'system'; }
}
export function saveEditorThemePreference(name: string) {
  try { localStorage.setItem(key, name); unpersistedPreference = undefined; } catch { unpersistedPreference = name; }
}
export function resolveEditorTheme(name = getEditorThemePreference()) {
  if (name === 'system') return getAppearanceSnapshot().resolved === 'dark' ? 'Dark Modern' : 'Light Modern';
  if (name === 'light') return 'Light Modern';
  if (name === 'dark' || name === 'vs-dark') return 'Dark Modern';
  return name;
}
/** Subscribe without replacing an editor or touching its model/undo history. */
export function observeEditorAppearance(apply: () => void) {
  return subscribeAppearance(() => { if (getEditorThemePreference() === 'system') apply(); });
}
