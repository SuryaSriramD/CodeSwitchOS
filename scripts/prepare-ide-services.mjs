/** Build-time only: package first-party TypeScript resources and a pinned upstream DAP adapter. */
import { createRequire } from 'node:module';
import { basename, dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { mkdir, cp, readFile, writeFile, stat, readdir, unlink } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
const root = dirname(dirname(fileURLToPath(import.meta.url)));
const target = join(root, 'apps/desktop/src-tauri/resources/ide');
const require = createRequire(join(root, 'apps/desktop/package.json'));
const compiler = dirname(require.resolve('typescript/package.json'));
// Resource files are built on removable volumes too. AppleDouble sidecars are
// metadata, not runtime resources: signing them as content breaks after ditto
// consumes those sidecars while staging the app onto APFS.
process.env.COPYFILE_DISABLE = '1';
const resourceFile = source => !basename(source).startsWith('._');
async function removeAppleDouble(directory) {
  for (const entry of await readdir(directory, { withFileTypes: true })) {
    const path = join(directory, entry.name);
    if (entry.isDirectory()) await removeAppleDouble(path);
    else if (entry.isFile() && entry.name.startsWith('._')) await unlink(path);
  }
}
await mkdir(target, { recursive: true });
await cp(join(compiler, 'lib'), join(target, 'typescript/lib'), { recursive: true, filter: resourceFile });
for (const name of ['package.json', 'LICENSE.txt', 'ThirdPartyNoticeText.txt']) await cp(join(compiler, name), join(target, 'typescript', name));
const version = '1.140.0';
const sha256 = '27dab92937ec1ab35821ae955aac867544fe06a1b6307229049f2d789af10968';
const url = `https://github.com/microsoft/vscode-js-debug/releases/download/v${version}/js-debug-dap-v${version}.tar.gz`;
const receiptPath = join(target, 'js-debug-origin.json');
let prepared = false;
try { const receipt = JSON.parse(await readFile(receiptPath, 'utf8')); prepared = receipt.sha256 === sha256 && !!await stat(join(target, 'js-debug/src/dapDebugServer.js')); } catch {}
if (!prepared) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`Debug adapter download failed: ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  if (createHash('sha256').update(bytes).digest('hex') !== sha256) throw new Error('Debug adapter checksum mismatch');
  const archive = join(target, '.js-debug-download.tar.gz');
  await writeFile(archive, bytes);
  const entries = execFileSync('/usr/bin/tar', ['-tzf', archive], { encoding: 'utf8' }).trim().split('\n');
  if (entries.some(entry => !entry.startsWith('js-debug/') || entry.split('/').includes('..'))) throw new Error('Unexpected debug adapter archive path');
  execFileSync('/usr/bin/tar', ['-xzf', archive, '-C', target], { env: { ...process.env, COPYFILE_DISABLE: '1' } });
  const { unlink } = await import('node:fs/promises'); await unlink(archive);
  await writeFile(receiptPath, JSON.stringify({ version, url, sha256, checksumSource: 'GitHub release asset digest', license: 'MIT' }, null, 2) + '\n');
}
const hostHashes = {};
for (const name of ['service.cjs','language.cjs','rust.cjs','debug.cjs','task-observation.cjs','task-evidence.cjs']) hostHashes[name] = createHash('sha256').update(await readFile(join(target,name))).digest('hex');
await writeFile(join(target,'services-origin.json'),JSON.stringify({typescript:require('typescript/package.json').version,typescriptLicense:'Apache-2.0',jsDebug:version,jsDebugArchiveSha256:sha256,jsDebugSource:url,hostHashes},null,2)+'\n');
await removeAppleDouble(target);
console.log(`Prepared TypeScript ${require('typescript/package.json').version} and js-debug ${version}`);
