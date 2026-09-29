/** Tauri's protocol path returns ArrayBuffer; macOS postMessage fallback may
 * serialize raw bytes as a JSON array. Validate both before hashing or execution. */
export function extensionAssetBytes(value: unknown, expectedSize: number): ArrayBuffer {
  if (!Number.isSafeInteger(expectedSize) || expectedSize < 0 || expectedSize > 8 * 1024 * 1024) throw Error('Invalid extension asset size.');
  if (value instanceof ArrayBuffer) {
    if (value.byteLength !== expectedSize) throw Error('Extension asset size changed.');
    return value;
  }
  if (ArrayBuffer.isView(value)) {
    if (value.byteLength !== expectedSize) throw Error('Extension asset size changed.');
    return new Uint8Array(value.buffer, value.byteOffset, value.byteLength).slice().buffer;
  }
  if (!Array.isArray(value) || value.length !== expectedSize) throw Error('Invalid extension asset response.');
  // Iteration also visits holes; sparse arrays must not silently become zero bytes.
  for (const byte of value) if (!Number.isInteger(byte) || byte < 0 || byte > 255) throw Error('Invalid extension asset response.');
  return new Uint8Array(value).buffer;
}
