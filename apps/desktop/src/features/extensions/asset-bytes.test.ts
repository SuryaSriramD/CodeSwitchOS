import { expect, it } from 'vitest';
import { extensionAssetBytes } from './asset-bytes';
it('handles protocol buffers, offset typed arrays and macOS JSON raw responses identically', () => {
  const bytes = new Uint8Array([99, 0, 128, 255, 99]);
  const wanted = [0, 128, 255];
  for (const value of [bytes.slice(1, 4).buffer, bytes.subarray(1, 4), wanted]) expect([...new Uint8Array(extensionAssetBytes(value, 3))]).toEqual(wanted);
});
it('rejects wrong lengths, invalid byte values and over-limit asset declarations before execution', () => {
  for (const value of [[0, -1], [0, 256], [0, 1.5], [0, '1'], [0], Array(2), { byteLength: 2 }]) expect(() => extensionAssetBytes(value, 2)).toThrow();
  expect(() => extensionAssetBytes([], 8 * 1024 * 1024 + 1)).toThrow();
});
