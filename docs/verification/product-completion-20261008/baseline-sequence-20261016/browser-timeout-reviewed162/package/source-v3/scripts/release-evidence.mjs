import { createHash } from 'node:crypto';
import { execFileSync, spawnSync } from 'node:child_process';
import { lstat, readFile, readdir, readlink, realpath, writeFile } from 'node:fs/promises';
import { homedir } from 'node:os';
import { delimiter, dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const defaultRoot = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const hash = value => digest(JSON.stringify(value));
const sha256 = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const text = value => typeof value === 'string' && value.trim().length > 0;
const timestamp = value => text(value) && /^\d{4}-\d{2}-\d{2}T/.test(value) && Number.isFinite(Date.parse(value));
const statuses = new Set(['passed', 'failed', 'blocked', 'not-run']);
// Command metadata is reviewable argv, never a place to store access credentials.
const credentialArgument = value => /(?:^|\s)--?(?:token|password|passwd|secret|api[_-]?key|access[_-]?token|authorization)(?:[=\s]|$)|(?:^|\s)[A-Z_]*(?:TOKEN|PASSWORD|SECRET|API_KEY)=|\b(?:authorization|proxy-authorization)\s*:|\bhttps?:\/\/[^/\s]*@|\b(?:github_pat_|gh[pousr]_)[A-Za-z0-9_]+/i.test(value);
const legacySourcePath = path => !path.split('/').some(part => part.startsWith('._') || part === '.DS_Store') &&
  /^(apps\/|crates\/|packages\/|scripts\/|extension-fixtures\/|Cargo\.(toml|lock)$|package\.json$|pnpm[^/]*|\.cargo\/)/.test(path);
const sourcePath = path => legacySourcePath(path) || /^rust-toolchain(\.toml)?$/.test(path) ||
  // Wire fixtures are compiled into native tests and imported by frontend tests.
  (/^(docs\/fixtures|\.github\/workflows)\//.test(path) && !path.split('/').some(part => part.startsWith('._') || part === '.DS_Store'));
// Restrict Git discovery before filesystem traversal; omitted documentation,
// evidence and user notes were already excluded by sourcePath below.
const sourceScopes = ['apps', 'crates', 'packages', 'scripts', 'extension-fixtures', 'Cargo.toml', 'Cargo.lock', 'package.json', 'pnpm*', '.cargo', 'rust-toolchain', 'rust-toolchain.toml', 'docs/fixtures', '.github/workflows'];
const safePath = path => text(path) && !isAbsolute(path) && !path.includes('\\') && !path.split('/').some(part => ['..', '.', ''].includes(part));

async function entry(root, path) {
  const full = join(root, path), stat = await lstat(full);
  if (stat.isSymbolicLink()) return { path, kind: 'symlink', sha256: digest(await readlink(full)) };
  if (!stat.isFile()) throw new Error(`Unsupported evidence input: ${path}`);
  return { path, kind: 'file', mode: stat.mode & 0o777, bytes: stat.size, sha256: digest(await readFile(full)) };
}

function gitIdentity(root) {
  const run = args => spawnSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 16 * 1024 * 1024 });
  const head = run(['rev-parse', '--verify', '--quiet', 'HEAD']);
  const branch = run(['symbolic-ref', '--quiet', '--short', 'HEAD']);
  const status = run(['status', '--porcelain=v1', '-z', '--untracked-files=all', '--', ...sourceScopes]);
  if (![0, 1].includes(head.status) || ![0, 1].includes(branch.status) || status.status !== 0) throw new Error('Could not capture Git checkout identity.');
  const records = status.stdout.split('\0').filter(Boolean), dirty = [];
  for (let index = 0; index < records.length; index++) {
    const record = records[index];
    const item = { path: record.slice(3), index: record[0], worktree: record[1] };
    if (/[RC]/.test(record.slice(0, 2))) item.originalPath = records[++index];
    if (sourcePath(item.path) || (item.originalPath && sourcePath(item.originalPath))) dirty.push(item);
  }
  dirty.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
  // Never inspect remotes or Git configuration: those may contain credentials.
  return { commit: head.status === 0 ? head.stdout.trim() : null, branch: branch.status === 0 ? branch.stdout.trim() : null, dirty };
}

function observeVersion(command, args, root, env = process.env) {
  const result = spawnSync(command, args, { cwd: root, env, encoding: 'utf8', timeout: 5000, maxBuffer: 64 * 1024 });
  return result.status === 0 && text(result.stdout)
    ? { status: 'available', version: result.stdout.trim() }
    : { status: 'unavailable' }; // Do not persist raw process errors or environment values.
}

async function toolchain(root, inputs) {
  const read = async path => inputs.some(item => item.path === path && item.kind === 'file') ? readFile(join(root, path), 'utf8') : '';
  const packageText = await read('package.json');
  const pkg = packageText ? JSON.parse(packageText) : {};
  const cargo = await read('Cargo.toml');
  const rustToolchain = await read('rust-toolchain.toml') || await read('rust-toolchain');
  const nativeEnvironment = { ...process.env, PATH: [join(homedir(), '.cargo', 'bin'), process.env.PATH ?? ''].join(delimiter) };
  return {
    platform: process.platform, architecture: process.arch,
    declared: {
      node: pkg.engines?.node ?? null, packageManager: pkg.packageManager ?? null,
      rust: cargo.match(/^rust-version\s*=\s*"([^"]+)"/m)?.[1] ?? null,
      rustChannel: rustToolchain.match(/^channel\s*=\s*"([^"]+)"/m)?.[1] ?? (rustToolchain.trim() && !rustToolchain.includes('[') ? rustToolchain.trim() : null),
    },
    observed: {
      node: { status: 'available', version: process.version },
      pnpm: observeVersion('pnpm', ['--version'], root, { ...process.env, COREPACK_ENABLE_NETWORK: '0' }),
      rustc: observeVersion('rustc', ['--version'], root, nativeEnvironment),
      cargo: observeVersion('cargo', ['--version'], root, nativeEnvironment),
    },
  };
}

const provenance = snapshot => ({ git: snapshot.git, dependencies: snapshot.dependencies, toolchain: snapshot.toolchain });
const lockEntries = inputs => inputs.filter(item => /(^|\/)(Cargo\.lock|pnpm-lock\.yaml|package-lock\.json|yarn\.lock|bun\.lockb?)$/.test(item.path));

export async function sourceSnapshot(root = defaultRoot) {
  const git = gitIdentity(root);
  const files = execFileSync('git', ['ls-files', '--cached', '--others', '--exclude-standard', '-z', '--', ...sourceScopes], { cwd: root, maxBuffer: 16 * 1024 * 1024 })
    .toString().split('\0').filter(Boolean).filter(sourcePath);
  const inputs = [];
  const paths = [...new Set(files)].sort();
  // Bound concurrent reads on external volumes, preserving deterministic order
  // and hashing every byte. No timestamp or metadata cache substitutes for reads.
  for (let offset = 0; offset < paths.length; offset += 16) {
    const batch = await Promise.allSettled(paths.slice(offset, offset + 16).map(path => entry(root, path)));
    for (const result of batch) {
      if (result.status === 'fulfilled') inputs.push(result.value);
      else if (result.reason.code !== 'ENOENT') throw result.reason; // Tracked deletions remain absent.
    }
  }
  const snapshot = { schema: 2, createdAt: new Date().toISOString(), inputs, sha256: hash(inputs), git, dependencies: lockEntries(inputs), toolchain: await toolchain(root, inputs) };
  if (hash(git) !== hash(gitIdentity(root))) throw new Error('Git checkout changed during source capture; capture again.');
  return { ...snapshot, identitySha256: hash(provenance(snapshot)) };
}

function validEntries(entries) {
  return Array.isArray(entries) && new Set(entries.map(item => item?.path)).size === entries.length && entries.every(item =>
    item && safePath(item.path) && sha256(item.sha256) && (item.kind === 'symlink' ||
      (item.kind === 'file' && Number.isSafeInteger(item.bytes) && item.bytes >= 0 && Number.isInteger(item.mode) && item.mode >= 0 && item.mode <= 0o777)));
}

export function validateSnapshot(snapshot) {
  if (!snapshot || ![1, 2].includes(snapshot.schema) || !timestamp(snapshot.createdAt) || !validEntries(snapshot.inputs) || hash(snapshot.inputs) !== snapshot.sha256) throw new Error('Invalid source snapshot.');
  if (snapshot.schema === 1) return;
  const { git, toolchain: tools } = snapshot;
  if (!git || !(git.commit === null || /^(?:[a-f0-9]{40}|[a-f0-9]{64})$/.test(git.commit)) || !(git.branch === null || text(git.branch)) ||
      !Array.isArray(git.dirty) || git.dirty.some(item => !item || !safePath(item.path) || (item.originalPath !== undefined && !safePath(item.originalPath)) || !/^[ MADRCU?!]$/.test(item.index) || !/^[ MADRCU?!]$/.test(item.worktree)) ||
      !Array.isArray(snapshot.dependencies) || hash(snapshot.dependencies) !== hash(lockEntries(snapshot.inputs)) ||
      !tools || !text(tools.platform) || !text(tools.architecture) || !tools.declared ||
      ['node', 'packageManager', 'rust', 'rustChannel'].some(key => !(tools.declared[key] === null || text(tools.declared[key]))) ||
      ['node', 'pnpm', 'rustc', 'cargo'].some(key => !tools.observed?.[key] || !['available', 'unavailable'].includes(tools.observed[key].status) || (tools.observed[key].status === 'available' && !text(tools.observed[key].version))) ||
      hash(provenance(snapshot)) !== snapshot.identitySha256) throw new Error('Invalid source provenance.');
}

export function unchanged(before, after) {
  validateSnapshot(before);
  validateSnapshot(after);
  // A historical schema-1 capture did not include rust-toolchain files or Git identity.
  const afterInputs = before.schema === 1 ? after.inputs.filter(item => legacySourcePath(item.path)) : after.inputs;
  if (before.sha256 !== hash(afterInputs)) {
    const old = new Map(before.inputs.map(item => [item.path, JSON.stringify(item)]));
    const next = new Map(afterInputs.map(item => [item.path, JSON.stringify(item)]));
    const changed = [...new Set([...old.keys(), ...next.keys()])].filter(path => old.get(path) !== next.get(path));
    throw new Error(`Source changed after capture: ${changed.slice(0, 20).join(', ')}${changed.length > 20 ? ' …' : ''}`);
  }
  if (before.schema === 2 && (after.schema !== 2 || before.identitySha256 !== after.identitySha256)) throw new Error('Checkout or toolchain changed after capture. Capture a fresh source snapshot.');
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

export function validateChecks(checks, { historical = false, applicationSha256 } = {}) {
  if (!Array.isArray(checks)) throw new Error('Checks must be an array.');
  const names = new Set();
  for (const check of checks) {
    if (!check || !text(check.name) || !statuses.has(check.status) || names.has(check.name)) throw new Error('Checks require a unique name and explicit status.');
    names.add(check.name);
    if (historical) continue;
    if (!text(check.scope)) throw new Error(`Check ${check.name} requires its actual scope.`);
    const executed = ['passed', 'failed'].includes(check.status);
    const hasCommand = Array.isArray(check.command) && check.command.length > 0 && check.command.every(text);
    if (check.command !== undefined && !hasCommand) throw new Error(`Check ${check.name} command must be nonempty string arguments.`);
    if (check.method !== undefined && !text(check.method)) throw new Error(`Check ${check.name} manual method must be a nonempty description.`);
    if (hasCommand && check.command.some(credentialArgument)) throw new Error(`Check ${check.name} command metadata contains a credential-bearing argument; record a credential-free invocation.`);
    if (executed && (!timestamp(check.recordedAt) || (!hasCommand && !text(check.method)) ||
        !Array.isArray(check.evidence) || check.evidence.length === 0)) throw new Error(`Executed check ${check.name} requires time, command or manual method, and evidence files.`);
    if (!executed && !text(check.reason)) throw new Error(`Check ${check.name} requires a reason for ${check.status}.`);
    if (check.evidence !== undefined && (!Array.isArray(check.evidence) || check.evidence.some(item => !item || !safePath(item.path) || (item.sha256 !== undefined && !sha256(item.sha256))))) throw new Error(`Check ${check.name} has invalid evidence references.`);
    if (applicationSha256 && executed && check.applicationSha256 !== applicationSha256) throw new Error(`Installed check ${check.name} does not identify this application digest.`);
  }
}

async function evidenceEntry(root, reference) {
  const resolvedRoot = await realpath(root);
  const full = join(resolvedRoot, reference.path);
  let resolved;
  try { resolved = await realpath(full); }
  catch (error) { if (error.code === 'ENOENT') throw new Error(`Missing evidence file: ${reference.path}`); throw error; }
  if (!safePath(relative(resolvedRoot, resolved))) throw new Error(`Evidence file escapes the repository: ${reference.path}`);
  const recorded = await entry(resolvedRoot, reference.path);
  if (recorded.kind !== 'file') throw new Error(`Evidence must be a regular file: ${reference.path}`);
  if (reference.sha256 !== undefined && reference.sha256 !== recorded.sha256) throw new Error(`Evidence digest mismatch: ${reference.path}`);
  return recorded;
}

async function captureChecks(checks, root, options) {
  validateChecks(checks, options);
  return Promise.all(checks.map(async check => ({ ...check, ...(check.evidence ? { evidence: await Promise.all(check.evidence.map(reference => evidenceEntry(root, reference))) } : {}) })));
}

export async function attest({ snapshot, app, checks, acceptance, root = defaultRoot }) {
  validateSnapshot(snapshot);
  if (snapshot.schema !== 2) throw new Error('New attestations require a schema-2 snapshot. Historical schema-1 manifests remain verifiable.');
  unchanged(snapshot, await sourceSnapshot(root));
  const capturedChecks = await captureChecks(checks, root);
  const verifyCommand = ['/usr/bin/codesign', '--verify', '--deep', '--strict', app];
  execFileSync(verifyCommand[0], verifyCommand.slice(1), { stdio: 'pipe' });
  const result = spawnSync('/usr/bin/codesign', ['-d', '--verbose=4', app], { encoding: 'utf8' });
  if (result.status !== 0) throw new Error('Could not inspect application signature.');
  const signature = `${result.stdout}${result.stderr}`.split('\n').filter(line => /^(Identifier|Format|CodeDirectory|Signature|Authority|TeamIdentifier|CDHash|Timestamp)=/.test(line));
  const files = await bundleEntries(app), applicationSha256 = hash(files);
  execFileSync(verifyCommand[0], verifyCommand.slice(1), { stdio: 'pipe' });
  if (hash(await bundleEntries(app)) !== applicationSha256) throw new Error('Application changed during signature verification.');
  const installedAcceptance = await captureChecks(acceptance ?? [{ name: 'Installed application acceptance', status: 'not-run', scope: 'Installed application journeys', reason: 'No installed acceptance evidence was supplied.' }], root, { applicationSha256 });
  unchanged(snapshot, await sourceSnapshot(root));
  const manifest = {
    schema: 2, createdAt: new Date().toISOString(), source: snapshot,
    application: { path: app, files, sha256: applicationSha256, signature, strictVerification: 'passed', signatureVerification: { command: verifyCommand, status: 'passed', recordedAt: new Date().toISOString() } },
    checks: capturedChecks, installedAcceptance,
    qualification: 'Only the recorded check scopes are evidenced. Outcomes are supplied by the check recorder; file hashes do not independently prove those outcomes. A valid development signature does not establish notarization or public release acceptance.',
  };
  await verifyManifest(manifest, { root }); // Catch changed or missing receipts before publishing the manifest.
  return manifest;
}

export async function verifyManifest(manifest, { root = defaultRoot, app } = {}) {
  if (!manifest || ![1, 2].includes(manifest.schema) || !timestamp(manifest.createdAt)) throw new Error('Invalid release manifest.');
  validateSnapshot(manifest.source);
  const application = manifest.application;
  if (!application || !text(application.path) || !validEntries(application.files) || application.files.length === 0 || hash(application.files) !== application.sha256 ||
      !Array.isArray(application.signature) || !application.signature.length || !application.signature.every(text) || application.strictVerification !== 'passed') throw new Error('Invalid application evidence.');
  const historical = manifest.schema === 1;
  validateChecks(manifest.checks, { historical });
  let references = [];
  if (!historical) {
    if (manifest.source.schema !== 2 || !application.signatureVerification || application.signatureVerification.status !== 'passed' ||
        !timestamp(application.signatureVerification.recordedAt) || JSON.stringify(application.signatureVerification.command) !== JSON.stringify(['/usr/bin/codesign', '--verify', '--deep', '--strict', application.path])) throw new Error('Missing signature verification evidence.');
    validateChecks(manifest.installedAcceptance, { applicationSha256: application.sha256 });
    references = [...manifest.checks, ...manifest.installedAcceptance].flatMap(check => check.evidence ?? []);
    if (references.some(reference => !sha256(reference.sha256))) throw new Error('Manifest evidence references require captured digests.');
    for (const reference of references) await evidenceEntry(root, reference);
  }
  if (app && hash(await bundleEntries(app)) !== application.sha256) throw new Error('Application bundle no longer matches the recorded digest.');
  return { schema: manifest.schema, sourceSha256: manifest.source.sha256, applicationSha256: application.sha256, evidenceFiles: new Set(references.map(item => item.path)).size, applicationFilesVerified: Boolean(app), historicalSourceOnly: historical,
    qualification: 'Manifest integrity and referenced file hashes verified. Recorded check outcomes and historical signature results are not rerun.' };
}

// Node resolves module symlinks, while argv may still use /var instead of /private/var.
const invokedPath = process.argv[1] && await realpath(resolve(process.argv[1])).catch(() => undefined);
if (invokedPath === await realpath(fileURLToPath(import.meta.url))) {
  const [command, ...args] = process.argv.slice(2);
  const options = {};
  for (let index = 0; index < args.length; index += 2) {
    if (!args[index]?.startsWith('--') || !args[index + 1] || options[args[index].slice(2)] !== undefined) throw new Error('Arguments must be unique --name value pairs.');
    options[args[index].slice(2)] = args[index + 1];
  }
  const readJSON = async path => JSON.parse(await readFile(path, 'utf8'));
  let result;
  if (command === 'snapshot' && options.output) result = await sourceSnapshot();
  else if (command === 'attest' && options.output && options.snapshot && options.app && options.checks) result = await attest({ snapshot: await readJSON(options.snapshot), app: resolve(options.app), checks: await readJSON(options.checks), acceptance: options.acceptance ? await readJSON(options.acceptance) : undefined });
  else if (command === 'verify' && options.manifest) result = await verifyManifest(await readJSON(options.manifest), { app: options.app ? resolve(options.app) : undefined });
  else throw new Error('Use snapshot --output file; attest --snapshot file --app bundle --checks file [--acceptance file] --output file; or verify --manifest file [--app bundle] [--output file].');
  if (options.output) {
    await writeFile(options.output, JSON.stringify(result, null, 2) + '\n', { flag: 'wx' });
    process.stdout.write(`${command}: ${options.output}\n`);
  } else process.stdout.write(JSON.stringify(result, null, 2) + '\n');
}
