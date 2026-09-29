import { createHash } from 'node:crypto';
import { execFileSync } from 'node:child_process';
import { lstat, readFile, readdir, readlink, writeFile } from 'node:fs/promises';
import { dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const sourcePath = path => !path.split('/').some(part => part.startsWith('._') || part === '.DS_Store') &&
  /^(apps\/|crates\/|packages\/|scripts\/|extension-fixtures\/|Cargo\.(toml|lock)$|package\.json$|pnpm[^/]*|\.cargo\/)/.test(path);

async function entry(root, path) {
  const full = join(root, path), stat = await lstat(full);
  if (stat.isSymbolicLink()) return { path, kind: 'symlink', sha256: digest(await readlink(full)) };
  if (!stat.isFile()) throw new Error(`Unsupported evidence input: ${path}`);
  return { path, kind: 'file', mode: stat.mode & 0o777, bytes: stat.size, sha256: digest(await readFile(full)) };
}

export async function sourceSnapshot(root = defaultRoot) {
  const files = execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard', '-z'], { cwd: root, maxBuffer: 16 * 1024 * 1024 })
    .toString().split('\0').filter(Boolean).filter(sourcePath);
  const inputs = [];
  for (const path of [...new Set(files)].sort()) {
    try { inputs.push(await entry(root, path)); }
    catch (error) { if (error.code !== 'ENOENT') throw error; } // Tracked deletions are reflected by absence.
  }
  return { schema: 1, createdAt: new Date().toISOString(), inputs, sha256: digest(JSON.stringify(inputs)) };
}

export function unchanged(before, after) {
  if (before.schema !== 1 || !Array.isArray(before.inputs) || digest(JSON.stringify(before.inputs)) !== before.sha256) throw new Error('Invalid source snapshot.');
  if (before.sha256 !== after.sha256) {
    const old = new Map(before.inputs.map(item => [item.path, JSON.stringify(item)]));
    const next = new Map(after.inputs.map(item => [item.path, JSON.stringify(item)]));
    const changed = [...new Set([...old.keys(), ...next.keys()])].filter(path => old.get(path) !== next.get(path));
    throw new Error(`Source changed after capture: ${changed.slice(0,20).join(', ')}${changed.length > 20 ? ' …' : ''}`);
  }
}

async function bundleEntries(root, directory = root) {
  const entries = [];
  for (const name of (await readdir(directory)).sort()) {
    const full = join(directory, name), stat = await lstat(full);
    if (stat.isDirectory()) entries.push(...await bundleEntries(root, full));
    else entries.push(await entry(root, relative(root, full)));
  }
  return entries;
}

export async function attest({ snapshot, app, checks, root = defaultRoot }) {
  unchanged(snapshot, await sourceSnapshot(root));
  if (!Array.isArray(checks) || checks.some(item => typeof item.name !== 'string' || !['passed','failed','blocked','not-run'].includes(item.status))) throw new Error('Checks require a name and explicit status.');
  execFileSync('/usr/bin/codesign', ['--verify', '--deep', '--strict', app], { stdio: 'pipe' });
  const result = await import('node:child_process').then(({ spawnSync }) => spawnSync('/usr/bin/codesign', ['-d', '--verbose=4', app], { encoding: 'utf8' }));
  if (result.status !== 0) throw new Error('Could not inspect application signature.');
  const signature = `${result.stdout}${result.stderr}`.split('\n').filter(line => /^(Identifier|Format|CodeDirectory|Signature|Authority|TeamIdentifier|CDHash|Timestamp)=/.test(line));
  const files = await bundleEntries(app);
  unchanged(snapshot, await sourceSnapshot(root));
  return { schema: 1, createdAt: new Date().toISOString(), source: snapshot, application: { path: app, files, sha256: digest(JSON.stringify(files)), signature, strictVerification: 'passed' }, checks,
    qualification: 'Checks report their actual scope. A valid development signature does not establish notarization or public release acceptance.' };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [command, ...args] = process.argv.slice(2);
  const options = {};
  for (let i = 0; i < args.length; i += 2) {
    if (!args[i]?.startsWith('--') || !args[i+1]) throw new Error('Arguments must be --name value pairs.');
    options[args[i].slice(2)] = args[i+1];
  }
  if (!options.output) throw new Error('Use snapshot --output file, or attest --snapshot file --app bundle --checks file --output file.');
  let result;
  if (command === 'snapshot') result = await sourceSnapshot();
  else if (command === 'attest' && options.snapshot && options.app && options.checks) result = await attest({ snapshot: JSON.parse(await readFile(options.snapshot, 'utf8')), app: resolve(options.app), checks: JSON.parse(await readFile(options.checks, 'utf8')) });
  else throw new Error('Unknown or incomplete evidence command.');
  await writeFile(options.output, JSON.stringify(result, null, 2) + '\n', { flag: 'wx' });
  process.stdout.write(`${command}: ${options.output}\n`);
}
