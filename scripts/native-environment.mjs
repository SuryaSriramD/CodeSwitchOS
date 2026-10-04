import { createHash } from 'node:crypto';
import { realpath } from 'node:fs/promises';
import { delimiter, join, resolve } from 'node:path';

/** Resolve one environment for Cargo, its private runner and nested Tauri builds. */
export async function nativeEnvironment({ root, cwd, home, platform, environment }) {
  const result = { ...environment, PATH: [join(home, '.cargo', 'bin'), environment.PATH ?? ''].join(delimiter) };
  if (platform === 'darwin' && !result.CARGO_TARGET_DIR) {
    // Cargo fingerprints include filesystem timestamps. Sharing one target tree
    // between independently edited checkouts has reused incompatible local crate
    // artifacts. Keep each canonical checkout's build graph separate.
    const checkout = await realpath(root);
    const identity = createHash('sha256').update(checkout).digest('hex').slice(0, 24);
    result.CARGO_TARGET_DIR = join(home, 'Library', 'Caches', 'CodeSwitchOS', 'cargo-targets', identity);
  }
  if (platform === 'darwin' && !result.MACOSX_DEPLOYMENT_TARGET) result.MACOSX_DEPLOYMENT_TARGET = '14.0';
  if (result.CARGO_TARGET_DIR) result.CARGO_TARGET_DIR = resolve(cwd, result.CARGO_TARGET_DIR);
  return result;
}
