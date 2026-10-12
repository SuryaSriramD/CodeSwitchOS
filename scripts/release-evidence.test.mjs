import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, writeFile, rm, symlink, stat, readFile, copyFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { attest, sourceSnapshot, unchanged, validateChecks, validateSnapshot, verifyManifest } from './release-evidence.mjs';

test('evidence detects modified, deleted and untracked source while excluding generated and documentation changes', async t => {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['init', '-q'], { cwd: root });
  await mkdir(join(root, 'apps'));
  await writeFile(join(root, '.gitignore'), 'apps/generated/\n');
  await writeFile(join(root, 'apps/main.ts'), 'original');
  execFileSync('git', ['add', '.'], { cwd: root });
  const original = await sourceSnapshot(root);
  await mkdir(join(root, 'apps/generated'));
  await writeFile(join(root, 'apps/generated/output.js'), 'generated');
  await writeFile(join(root, 'PRODUCT_TRACKER.md'), 'new evidence');
  unchanged(original, await sourceSnapshot(root));
  await writeFile(join(root, 'apps/main.ts'), 'changed');
  const modified = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, modified), /Source changed.*apps\/main.ts/);
  await writeFile(join(root, 'apps/main.ts'), 'original');
  await writeFile(join(root, 'apps/new.ts'), 'untracked');
  const added = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, added), /Source changed.*apps\/new.ts/);
  await rm(join(root, 'apps/new.ts'));
  await rm(join(root, 'apps/main.ts'));
  const deleted = await sourceSnapshot(root);
  assert.throws(() => unchanged(original, deleted), /Source changed.*apps\/main.ts/);
  assert.throws(() => unchanged({ ...original, inputs: [] }, original), /Invalid source snapshot/);
});

test('source-scoped discovery retains every source category including untracked wire fixtures and lock files', async t => {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-scope-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['init', '-q'], { cwd: root });
  const expected = ['apps/main.ts', 'crates/source.rs', 'packages/space name/source.ts', 'scripts/check.mjs',
    'extension-fixtures/a.vsix', 'Cargo.toml', 'Cargo.lock', 'package.json', 'pnpm-lock.yaml',
    'pnpm-workspace.yaml', 'pnpm-extra/nested', '.cargo/config.toml', 'rust-toolchain', 'rust-toolchain.toml',
    'docs/fixtures/wire.json', '.github/workflows/source.yml'];
  for (const path of [...expected, 'docs/verification/result.json', 'PRODUCT_TRACKER.md', 'apps/._main.ts']) {
    await mkdir(dirname(join(root, path)), { recursive: true });
    await writeFile(join(root, path), path === 'package.json' ? '{}' : path === 'rust-toolchain' ? 'stable' : path === 'rust-toolchain.toml' ? '[toolchain]\nchannel = "stable"\n' : 'fixture');
  }
  const captured = await sourceSnapshot(root);
  assert.deepEqual(captured.inputs.map(input => input.path).sort(), expected.sort());
  assert.deepEqual(captured.git.dirty.map(input => input.path).sort(), expected.sort());
  await writeFile(join(root, 'docs/verification/result.json'), 'later evidence');
  unchanged(captured, await sourceSnapshot(root));
  await writeFile(join(root, '.github/workflows/source.yml'), 'changed qualification recipe');
  const changed = await sourceSnapshot(root);
  assert.throws(() => unchanged(captured, changed), /Source changed.*source.yml/);
});

test('evidence records symbolic link identity without reading its target', async t => {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-link-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  execFileSync('git', ['init', '-q'], { cwd: root });
  await mkdir(join(root, 'crates'));
  await symlink('../not-present', join(root, 'crates/link'));
  const snapshot = await sourceSnapshot(root);
  assert.equal(snapshot.inputs[0].kind, 'symlink');
  await rm(join(root, 'crates/link'));
  await symlink('../different-target', join(root, 'crates/link'));
  const replaced = await sourceSnapshot(root);
  assert.throws(() => unchanged(snapshot, replaced), /Source changed/);
});

const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex');
const digest = value => createHash('sha256').update(value).digest('hex');
const now = '2026-09-29T12:00:00.000Z';
const git = (root, ...args) => execFileSync('git', args, { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] }).trim();
const commit = (root, message) => git(root, '-c', 'user.name=Evidence Fixture', '-c', 'user.email=evidence@example.invalid', '-c', 'commit.gpgsign=false', 'commit', '-qm', message);

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-evidence-v2-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  git(root, 'init', '-q');
  await mkdir(join(root, 'apps'));
  await writeFile(join(root, 'apps/main.ts'), 'export const value = 1;\n');
  git(root, 'add', '.');
  commit(root, 'Fixture baseline');
  return root;
}

const historicalSnapshot = snapshot => {
  const inputs = snapshot.inputs.filter(item => !/^rust-toolchain(\.toml)?$/.test(item.path));
  return { schema: 1, createdAt: snapshot.createdAt, inputs, sha256: hash(inputs) };
};

async function manifestFixture(t) {
  const root = await fixture(t);
  await mkdir(join(root, 'docs'));
  await writeFile(join(root, 'docs/check.log'), 'Fixture command passed.\n');
  const receipt = { path: 'docs/check.log', sha256: digest('Fixture command passed.\n') };
  const app = join(root, 'Example.app');
  await mkdir(app);
  await writeFile(join(app, 'binary'), 'fixture app');
  const appStat = await stat(join(app, 'binary'));
  const files = [{ path: 'binary', kind: 'file', mode: appStat.mode & 0o777, bytes: appStat.size, sha256: digest('fixture app') }];
  const applicationSha256 = hash(files);
  const check = { name: 'Focused fixture', status: 'passed', scope: 'Fixture only, not installed acceptance', recordedAt: now, command: ['node', '--test', 'fixture.test.mjs'], evidence: [receipt] };
  const acceptance = { name: 'Installed fixture reopen', status: 'passed', scope: 'Reopen only, not full provider workflow', recordedAt: now, method: 'Observed the installed fixture reopening', evidence: [receipt], applicationSha256 };
  return { root, app, manifest: {
    schema: 2, createdAt: now, source: await sourceSnapshot(root),
    application: { path: app, files, sha256: applicationSha256, signature: ['Identifier=fixture', 'Signature=adhoc'], strictVerification: 'passed', signatureVerification: { status: 'passed', recordedAt: now, command: ['/usr/bin/codesign', '--verify', '--deep', '--strict', app] } },
    checks: [check], installedAcceptance: [acceptance],
  } };
}

test('schema 2 captures exact checkout, lockfiles, and declared and observed tools without remote credentials', async t => {
  const root = await fixture(t);
  await writeFile(join(root, 'Cargo.lock'), 'version = 4\n');
  await writeFile(join(root, 'pnpm-lock.yaml'), 'lockfileVersion: 9\n');
  await writeFile(join(root, 'Cargo.toml'), '[workspace.package]\nrust-version = "1.88"\n');
  await writeFile(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "stable"\n');
  await writeFile(join(root, 'package.json'), JSON.stringify({ packageManager: 'pnpm@11.19.0', engines: { node: '>=24' } }));
  git(root, 'remote', 'add', 'origin', 'https://token-that-must-never-be-recorded@example.invalid/repo');
  const snapshot = await sourceSnapshot(root);
  validateSnapshot(snapshot);
  assert.equal(snapshot.schema, 2);
  assert.equal(snapshot.git.commit, git(root, 'rev-parse', 'HEAD'));
  assert.equal(snapshot.git.branch, git(root, 'branch', '--show-current'));
  assert.equal(snapshot.git.dirty.find(item => item.path === 'Cargo.lock').index, '?');
  assert.deepEqual(snapshot.dependencies.map(item => item.path), ['Cargo.lock', 'pnpm-lock.yaml']);
  assert.equal(snapshot.dependencies[0].sha256, digest('version = 4\n'));
  assert.deepEqual(snapshot.toolchain.declared, { node: '>=24', packageManager: 'pnpm@11.19.0', rust: '1.88', rustChannel: 'stable' });
  assert.equal(snapshot.toolchain.observed.node.version, process.version);
  assert.ok(snapshot.inputs.some(item => item.path === 'rust-toolchain.toml'));
  assert.doesNotMatch(JSON.stringify(snapshot), /token-that-must-never-be-recorded/);
});

test('branch and commit changes invalidate captured identity even when source bytes are unchanged', async t => {
  const root = await fixture(t);
  const before = await sourceSnapshot(root);
  git(root, 'checkout', '-qb', 'codex/identical-source');
  const branch = await sourceSnapshot(root);
  assert.equal(before.sha256, branch.sha256);
  assert.throws(() => unchanged(before, branch), /Checkout or toolchain changed/);
  await writeFile(join(root, 'README.md'), 'Documentation-only commit');
  git(root, 'add', 'README.md');
  commit(root, 'Change checkout identity only');
  const committed = await sourceSnapshot(root);
  assert.equal(branch.sha256, committed.sha256);
  assert.throws(() => unchanged(branch, committed), /Checkout or toolchain changed/);
  git(root, 'checkout', '--detach', '-q');
  const detached = await sourceSnapshot(root);
  assert.equal(detached.git.branch, null);
  assert.throws(() => unchanged(committed, detached), /Checkout or toolchain changed/);
});

test('staged identity and renamed paths are captured without line-oriented Git parsing', async t => {
  const root = await fixture(t);
  await writeFile(join(root, 'apps/main.ts'), 'updated\n');
  const unstaged = await sourceSnapshot(root);
  git(root, 'add', 'apps/main.ts');
  const staged = await sourceSnapshot(root);
  assert.equal(unstaged.sha256, staged.sha256);
  assert.throws(() => unchanged(unstaged, staged), /Checkout or toolchain changed/);
  commit(root, 'Stage update');
  git(root, 'mv', 'apps/main.ts', 'apps/new name\ncontinued.ts');
  const renamed = await sourceSnapshot(root);
  assert.deepEqual(renamed.git.dirty, [{ path: 'apps/new name\ncontinued.ts', index: 'R', worktree: ' ', originalPath: 'apps/main.ts' }]);
});

test('lockfile and Rust toolchain changes invalidate the source content digest', async t => {
  const root = await fixture(t);
  await writeFile(join(root, 'Cargo.lock'), 'before');
  await writeFile(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "stable"\n');
  const before = await sourceSnapshot(root);
  await writeFile(join(root, 'Cargo.lock'), 'after');
  const changedLock = await sourceSnapshot(root);
  assert.throws(() => unchanged(before, changedLock), /Source changed.*Cargo\.lock/);
  await writeFile(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "stable"\ncomponents = ["clippy"]\n');
  const changedToolchain = await sourceSnapshot(root);
  assert.throws(() => unchanged(changedLock, changedToolchain), /Source changed.*rust-toolchain/);
});

test('shared wire fixtures invalidate evidence while prose and metadata sidecars do not', async t => {
  const root = await fixture(t);
  await mkdir(join(root, 'docs/fixtures'), { recursive: true });
  await writeFile(join(root, 'docs/fixtures/wire.json'), '{"format":1}\n');
  const before = await sourceSnapshot(root);
  assert.ok(before.inputs.some(item => item.path === 'docs/fixtures/wire.json'));
  await writeFile(join(root, 'docs/fixtures/._wire.json'), 'filesystem metadata');
  await writeFile(join(root, 'docs/review.md'), 'Evidence review prose.');
  unchanged(before, await sourceSnapshot(root));
  await writeFile(join(root, 'docs/fixtures/wire.json'), '{"format":2}\n');
  const changed = await sourceSnapshot(root);
  assert.throws(() => unchanged(before, changed), /Source changed.*docs\/fixtures\/wire\.json/);
});

test('both source captures and their provenance are validated before comparison', async t => {
  const root = await fixture(t);
  const before = await sourceSnapshot(root);
  assert.throws(() => unchanged(before, { ...before, sha256: '0'.repeat(64) }), /Invalid source snapshot/);
  const tampered = structuredClone(before);
  tampered.git.branch = 'fabricated';
  assert.throws(() => unchanged(before, tampered), /Invalid source provenance/);
  const changedTool = structuredClone(before);
  changedTool.toolchain.observed.node.version = 'v100.0.0';
  changedTool.identitySha256 = hash({ git: changedTool.git, dependencies: changedTool.dependencies, toolchain: changedTool.toolchain });
  assert.throws(() => unchanged(before, changedTool), /Checkout or toolchain changed/);
});

test('historical schema-1 snapshots retain source-only semantics but cannot issue new attestations', async t => {
  const root = await fixture(t);
  await writeFile(join(root, 'rust-toolchain.toml'), '[toolchain]\nchannel = "stable"\n');
  const legacy = historicalSnapshot(await sourceSnapshot(root));
  git(root, 'checkout', '-qb', 'codex/legacy-identity');
  unchanged(legacy, await sourceSnapshot(root));
  await assert.rejects(attest({ snapshot: legacy, root, checks: [], app: 'unused' }), /require a schema-2 snapshot/);
});

test('check validation requires real scope and evidence shape, without imposing suite counts', () => {
  const base = { name: 'Focused regression', status: 'passed', scope: 'Only changed logic', recordedAt: now, command: ['node', '--test', 'one.test.mjs'], evidence: [{ path: 'docs/check.log' }] };
  validateChecks([base]);
  validateChecks([]); // No checks means no passed checks; do not invent a minimum test count.
  validateChecks([{ ...base, command: undefined, method: 'Observed using VoiceOver' }]);
  assert.throws(() => validateChecks([{ ...base, command: { argv: ['node'] }, method: 'Observed manually' }]), /command must be/);
  assert.throws(() => validateChecks([{ ...base, command: ['node', null], method: 'Observed manually' }]), /command must be/);
  assert.throws(() => validateChecks([{ ...base, method: { description: 'Not a string' } }]), /manual method must be/);
  validateChecks([{ name: 'Public distribution', status: 'blocked', scope: 'Notarization', reason: 'Developer ID unavailable' }]);
  validateChecks([{ name: 'Upgrade', status: 'not-run', scope: 'Installed upgrade', reason: 'No candidate installed' }]);
  for (const mutation of [{ scope: '' }, { evidence: [] }, { recordedAt: 'not-time' }, { command: [] }, { evidence: [{ path: '../secret.log' }] }, { evidence: [{ path: '/tmp/absolute.log' }] }, { evidence: [{ path: 'docs/check.log', sha256: 'invented' }] }]) {
    assert.throws(() => validateChecks([{ ...base, ...mutation }]));
  }
  for (const command of [['curl', '--token', 'fixture-secret'], ['curl', '-H', 'Authorization: Bearer fixture-secret'], ['git', 'fetch', 'https://fixture:secret@example.invalid/repo'], ['sh', '-c', 'API_TOKEN=fixture-secret run'], ['gh', 'auth', 'github_pat_fixture']]) {
    assert.throws(() => validateChecks([{ ...base, command }]), /credential-bearing argument/);
  }
  assert.throws(() => validateChecks([base, base]), /unique name/);
  assert.throws(() => validateChecks([null]), /unique name/);
  assert.throws(() => validateChecks([{ ...base, status: 'blocked', reason: '' }]), /requires a reason/);
  assert.throws(() => validateChecks([{ ...base, scope: undefined, passed: 1000 }]), /actual scope/);
});

test('manifest verification rehashes receipts and optionally the exact application', async t => {
  const { root, app, manifest } = await manifestFixture(t);
  const verified = await verifyManifest(manifest, { root });
  assert.equal(verified.applicationFilesVerified, false);
  assert.equal(verified.evidenceFiles, 1);
  assert.equal(verified.historicalSourceOnly, false);
  assert.equal((await verifyManifest(manifest, { root, app })).applicationFilesVerified, true);
  await writeFile(join(app, 'binary'), 'different candidate');
  await assert.rejects(verifyManifest(manifest, { root, app }), /no longer matches/);
});

test('missing, changed and uncaptured receipt files cannot substantiate manifest checks', async t => {
  const { root, manifest } = await manifestFixture(t);
  const uncaptured = structuredClone(manifest);
  delete uncaptured.checks[0].evidence[0].sha256;
  await assert.rejects(verifyManifest(uncaptured, { root }), /require captured digests/);
  await writeFile(join(root, 'docs/check.log'), 'different results');
  await assert.rejects(verifyManifest(manifest, { root }), /Evidence digest mismatch/);
  await rm(join(root, 'docs/check.log'));
  await assert.rejects(verifyManifest(manifest, { root }), /Missing evidence file/);
});

test('receipt symlinks cannot escape the repository or substitute for a captured regular file', async t => {
  const { root, manifest } = await manifestFixture(t);
  await rm(join(root, 'docs/check.log'));
  await symlink('../apps/main.ts', join(root, 'docs/check.log'));
  await assert.rejects(verifyManifest(manifest, { root }), /regular file/);
  await rm(join(root, 'docs/check.log'));
  await symlink(process.execPath, join(root, 'docs/check.log'));
  await assert.rejects(verifyManifest(manifest, { root }), /escapes the repository/);
});

test('installed acceptance cannot be carried from a different candidate and signature evidence is mandatory', async t => {
  const { root, manifest } = await manifestFixture(t);
  const wrongCandidate = structuredClone(manifest);
  wrongCandidate.installedAcceptance[0].applicationSha256 = '0'.repeat(64);
  await assert.rejects(verifyManifest(wrongCandidate, { root }), /does not identify this application digest/);
  const noSignature = structuredClone(manifest);
  delete noSignature.application.signatureVerification;
  await assert.rejects(verifyManifest(noSignature, { root }), /Missing signature verification/);
  const corruptApp = structuredClone(manifest);
  corruptApp.application.files[0].sha256 = '0'.repeat(64);
  await assert.rejects(verifyManifest(corruptApp, { root }), /Invalid application evidence/);
});

test('schema-1 manifests remain verifiable with explicit historical limitations', async t => {
  const { root, manifest } = await manifestFixture(t);
  const legacy = { ...manifest, schema: 1, source: historicalSnapshot(manifest.source), checks: [{ name: 'Historical scoped check', status: 'passed', detail: 'Legacy report with no receipt hashes' }] };
  delete legacy.installedAcceptance;
  delete legacy.application.signatureVerification;
  const result = await verifyManifest(legacy, { root });
  assert.equal(result.historicalSourceOnly, true);
  assert.equal(result.evidenceFiles, 0);
  assert.equal(result.applicationFilesVerified, false);
});

test('CLI attests an ad-hoc signed fixture and keeps unperformed installed acceptance explicit', { skip: process.platform !== 'darwin' }, async t => {
  const root = await fixture(t);
  const app = join(root, 'Fixture.app');
  await mkdir(join(app, 'Contents/MacOS'), { recursive: true });
  await copyFile('/usr/bin/true', join(app, 'Contents/MacOS/fixture'));
  await writeFile(join(app, 'Contents/Info.plist'), '<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleExecutable</key><string>fixture</string><key>CFBundleIdentifier</key><string>dev.codeswitchos.evidence-fixture</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>');
  execFileSync('/usr/bin/codesign', ['--force', '--sign', '-', app], { stdio: 'pipe' });
  await mkdir(join(root, 'scripts'));
  const script = join(root, 'scripts/release-evidence.mjs');
  await copyFile(new URL('./release-evidence.mjs', import.meta.url), script);
  await mkdir(join(root, 'docs'));
  await writeFile(join(root, 'docs/check.log'), 'Observed the fixture command exit zero.\n');
  await writeFile(join(root, 'docs/checks.json'), JSON.stringify([{ name: 'Fixture command', status: 'passed', scope: 'Signed fixture only', recordedAt: now, command: [join(app, 'Contents/MacOS/fixture')], evidence: [{ path: 'docs/check.log' }] }]));
  execFileSync(join(app, 'Contents/MacOS/fixture'), [], { stdio: 'pipe' });
  const run = (...args) => execFileSync(process.execPath, [script, ...args], { cwd: root, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  run('snapshot', '--output', 'docs/source.json');
  run('attest', '--snapshot', 'docs/source.json', '--app', app, '--checks', 'docs/checks.json', '--output', 'docs/manifest.json');
  const manifest = JSON.parse(await readFile(join(root, 'docs/manifest.json'), 'utf8'));
  assert.equal(manifest.schema, 2);
  assert.equal(manifest.installedAcceptance[0].status, 'not-run');
  assert.match(manifest.installedAcceptance[0].reason, /No installed acceptance evidence/);
  assert.equal(manifest.checks[0].evidence[0].sha256, digest('Observed the fixture command exit zero.\n'));
  assert.ok(manifest.application.signature.some(line => line === 'Signature=adhoc'));
  assert.equal(JSON.parse(run('verify', '--manifest', 'docs/manifest.json')).applicationFilesVerified, false);
  assert.equal(JSON.parse(run('verify', '--manifest', 'docs/manifest.json', '--app', app)).applicationFilesVerified, true);
  assert.throws(() => run('snapshot', '--output', 'docs/source.json'), /EEXIST/);
  await writeFile(join(root, 'docs/check.log'), 'Changed evidence');
  assert.throws(() => run('verify', '--manifest', 'docs/manifest.json'), /Evidence digest mismatch/);
});
