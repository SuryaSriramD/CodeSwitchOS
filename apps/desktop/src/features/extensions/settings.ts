export interface ExtensionPreferences {
  formatter: 'esbenp.prettier-vscode' | 'automatic';
  semi: boolean; singleQuote: boolean; tabWidth: number; printWidth: number;
  schemas: { path: string; pattern: string }[];
}
export const defaultExtensionPreferences: ExtensionPreferences = { formatter: 'esbenp.prettier-vscode', semi: true, singleQuote: false, tabWidth: 2, printWidth: 80, schemas: [] };
export function validateExtensionPreferences(value: ExtensionPreferences): ExtensionPreferences {
  if (!value || !['esbenp.prettier-vscode', 'automatic'].includes(value.formatter) || typeof value.semi !== 'boolean' || typeof value.singleQuote !== 'boolean' || !Number.isInteger(value.tabWidth) || value.tabWidth < 1 || value.tabWidth > 8 || !Number.isInteger(value.printWidth) || value.printWidth < 40 || value.printWidth > 240 || !Array.isArray(value.schemas) || value.schemas.length > 16) throw Error('Invalid formatter or schema settings.');
  for (const schema of value.schemas) {
    if (typeof schema.path !== 'string' || schema.path.length > 1024 || schema.path.startsWith('/') || schema.path.includes(':') || schema.path.includes('\\') || schema.path.split('/').some(part => !part || part === '.' || part === '..') || !schema.path.endsWith('.json') || /[\u0000-\u001f]/.test(schema.path)) throw Error('Choose a project-relative JSON schema path.');
    if (typeof schema.pattern !== 'string' || !schema.pattern.trim() || schema.pattern.length > 256 || /[\u0000-\u001f]/.test(schema.pattern)) throw Error('Enter a file pattern for the schema.');
  }
  return structuredClone(value);
}
export const preferencesKey = (scopeKey: string) => `codeswitch.extension-preferences.${scopeKey}`;
export function savedExtensionPreferences(scopeKey: string): ExtensionPreferences {
  try { const saved = localStorage.getItem(preferencesKey(scopeKey)); return saved ? validateExtensionPreferences(JSON.parse(saved)) : structuredClone(defaultExtensionPreferences); }
  catch { return structuredClone(defaultExtensionPreferences); }
}
