// Read-only format compatibility preflight. Does not archive, sign or publish.
import { lstat, readdir, realpath } from 'node:fs/promises';
import { basename, isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const MAX_ENTRIES = 10000, MAX_FILE = 1024 ** 3, MAX_BYTES = 2 * 1024 ** 3, MAX_PATH_BYTES = 2 * 1024 ** 2;
export function archivePath(path) {
  const bytes = Buffer.from(path);
  const parts = path.split('/');
  if (bytes.length === 0 || bytes.length > 256 || bytes.some(c => c < 32 || c >= 127 || c === 58 || c === 92) || parts[0] !== 'CodeSwitchOS.app' || parts.length > 32 || parts.some(p => !p || p === '.' || p === '..' || p.startsWith('._'))) throw new Error('Bundle path is outside the supported archive contract.');
  if (bytes.length > 100 && ![...bytes].some((c, i) => c === 47 && i <= 155 && bytes.length - i - 1 <= 100)) throw new Error('Bundle path is not representable by plain USTAR.');
}
export async function preflightArchive(app) {
  if (!isAbsolute(app) || basename(app) !== 'CodeSwitchOS.app' || await realpath(app) !== app) throw new Error('Use an exact canonical CodeSwitchOS.app path.');
  const root = await lstat(app);
  if (!root.isDirectory() || root.isSymbolicLink()) throw new Error('Application root must be a real directory.');
  let count = 0, bytes = 0, pathBytes = 0, maximumPathBytes = 0;
  const seen = new Set();
  async function visit(full, path) {
    archivePath(path);
    const folded = path.toLowerCase(), stat = await lstat(full);
    if (seen.has(folded) || ++count > MAX_ENTRIES || (pathBytes += Buffer.byteLength(path)) > MAX_PATH_BYTES) throw new Error('Bundle paths are duplicated or exceed the archive bound.');
    seen.add(folded); maximumPathBytes = Math.max(maximumPathBytes, Buffer.byteLength(path));
    if (stat.isSymbolicLink() || !stat.isDirectory() && !stat.isFile() || (stat.mode & 0o7000)) throw new Error('Bundle contains a link, special file or privileged mode unsupported by this archive.');
    if (stat.isFile()) {
      if (stat.nlink !== 1 || stat.size > MAX_FILE || (bytes += stat.size) > MAX_BYTES) throw new Error('Bundle file links or byte counts exceed the archive contract.');
    } else {
      for (const child of (await readdir(full)).sort()) await visit(join(full, child), `${path}/${child}`);
    }
  }
  await visit(app, 'CodeSwitchOS.app');
  return { format: 'codeswitch-ustar-gzip-v1', entries: count, bytes, maximumPathBytes, linksSupported: false, publicationAvailable: false };
}
if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    if (process.argv.length !== 3) throw new Error('Usage: node scripts/release-archive-preflight.mjs /canonical/CodeSwitchOS.app');
    process.stdout.write(`${JSON.stringify(await preflightArchive(process.argv[2]), null, 2)}\n`);
  } catch (error) { process.stderr.write(`${error.message}\n`); process.exitCode = 1; }
}
