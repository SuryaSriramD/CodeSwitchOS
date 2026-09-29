import { describe, expect, it } from 'vitest';
import { defaultExtensionPreferences, validateExtensionPreferences } from './settings';
describe('extension preferences', () => {
  it('allows copy-relative imported schemas and bounded formatter options', () => {
    expect(validateExtensionPreferences({ ...defaultExtensionPreferences, schemas: [{ path: 'schemas/config.json', pattern: '**/*.yaml' }] }).schemas).toHaveLength(1);
  });
  it.each(['https://example.com/schema.json', '/private/schema.json', '../schema.json', 'a/../schema.json', 'a\\schema.json', 'a//schema.json'])('rejects schema authority outside the copy: %s', path => {
    expect(() => validateExtensionPreferences({ ...defaultExtensionPreferences, schemas: [{ path, pattern: '*.yaml' }] })).toThrow();
  });
});
