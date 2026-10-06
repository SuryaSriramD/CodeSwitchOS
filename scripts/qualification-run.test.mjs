import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, readFile, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { runCommand, runQualification, selectSuites } from './qualification-run.mjs';
import { validateChecks } from './release-evidence.mjs';

const hash = value => createHash('sha256').update(JSON.stringify(value)).digest('hex');
function snapshot() {
  const git = { commit: null, branch: null, dirty: [] };
  const toolchain = { platform: 'fixture', architecture: 'fixture', declared: { node: null, packageManager: null, rust: null, rustChannel: null }, observed: Object.fromEntries(['node', 'pnpm', 'rustc', 'cargo'].map(name => [name, { status: 'unavailable' }])) };
  return { schema: 2, createdAt: '2026-10-07T00:00:00.000Z', inputs: [], sha256: hash([]), git, dependencies: [], toolchain, identitySha256: hash({ git, dependencies: [], toolchain }) };
}
async function fixture(t) {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'codeswitch-qualification-')));
  t.after(() => rm(root, { recursive: true, force: true }));
  await mkdir(join(root, 'evidence'));
  return { root, output: 'evidence/attempt', snapshot: async () => snapshot() };
}
const read = async path => JSON.parse(await readFile(path, 'utf8'));

test('only known, distinct suites are selected; serial native includes desktop and retains all failures', () => {
  assert.throws(() => selectSuites(['native', 'native']));
  assert.throws(() => selectSuites(['shell']));
  assert.throws(() => selectSuites([]));
  assert.throws(() => selectSuites(['toString']));
  const [{ command }] = selectSuites(['native']);
  assert.ok(command.includes('--workspace'));
  assert.ok(command.includes('--no-fail-fast'));
  assert.ok(command.includes('--test-threads=1'));
  assert.ok(!command.includes('--exclude'));
  command[0] = 'modified';
  assert.equal(selectSuites(['native'])[0].command[0], 'node');
});

test('records all independent results, hashes logs, and refuses to overwrite a prior attempt', async t => {
  const options = await fixture(t);
  let calls = 0;
  options.execute = async (_command, { logPath }) => {
    await writeFile(logPath, `retained output ${++calls}`, { flag: 'wx' });
    return { exitCode: calls === 1 ? 1 : 0, signal: null, interrupted: false };
  };
  const result = await runQualification({ ...options, suites: ['packaging', 'typecheck'] });
  assert.equal(calls, 2);
  assert.equal(result.status, 'failed');
  assert.equal(result.sourceStable, true);
  const checks = await read(join(options.root, options.output, 'checks.json'));
  validateChecks(checks);
  assert.deepEqual(checks.map(check => check.status), ['failed', 'passed', 'passed']);
  assert.equal(checks[0].evidence[0].sha256, createHash('sha256').update('retained output 1').digest('hex'));
  await assert.rejects(runQualification({ ...options, suites: ['packaging'] }), { code: 'EEXIST' });
  assert.equal(calls, 2);
});

test('source drift stops subsequent commands and prevents passing qualification', async t => {
  const options = await fixture(t);
  let changed = false, calls = 0;
  options.snapshot = async () => {
    const value = snapshot();
    if (changed) {
      value.git.commit = 'a'.repeat(40);
      value.identitySha256 = hash({ git: value.git, dependencies: value.dependencies, toolchain: value.toolchain });
    }
    return value;
  };
  options.execute = async (_command, { logPath }) => {
    calls++;
    await writeFile(logPath, 'process passed before source changed');
    changed = true;
    return { exitCode: 0, signal: null, interrupted: false };
  };
  const result = await runQualification({ ...options, suites: ['packaging', 'typecheck'] });
  assert.equal(result.status, 'failed');
  assert.equal(result.sourceStable, false);
  assert.equal(calls, 1);
  const checks = await read(join(options.root, options.output, 'checks.json'));
  assert.deepEqual(checks.map(check => check.status), ['passed', 'not-run', 'failed']);
});

test('interruption cannot become success even if the child reports exit zero', async t => {
  const options = await fixture(t);
  const controller = new AbortController();
  let calls = 0;
  options.execute = async (_command, { logPath }) => {
    calls++;
    await writeFile(logPath, 'interrupted child');
    controller.abort();
    return { exitCode: 0, signal: null, interrupted: false };
  };
  const result = await runQualification({ ...options, signal: controller.signal, suites: ['packaging', 'typecheck'] });
  assert.equal(result.status, 'failed');
  assert.equal(result.interrupted, true);
  assert.equal(calls, 1);
  const checks = await read(join(options.root, options.output, 'checks.json'));
  assert.deepEqual(checks.map(check => check.status), ['failed', 'not-run', 'passed']);
});

test('signal before startup runs no command and records explicit not-run results', async t => {
  const options = await fixture(t), controller = new AbortController();
  controller.abort();
  const result = await runQualification({ ...options, signal: controller.signal, suites: ['packaging'], execute: () => assert.fail('must not execute') });
  assert.equal(result.status, 'failed');
  assert.equal(result.interrupted, true);
  const checks = await read(join(options.root, options.output, 'checks.json'));
  assert.equal(checks[0].status, 'not-run');
});

test('preserves in-progress evidence if recorder fails before a completed result', async t => {
  const options = await fixture(t);
  await assert.rejects(runQualification({ ...options, suites: ['packaging'], execute: async () => { throw new Error('simulated recorder loss'); } }), /recorder loss/);
  assert.ok(await read(join(options.root, options.output, 'packaging.started.json')));
  await assert.rejects(readFile(join(options.root, options.output, 'result.json')), { code: 'ENOENT' });
  await assert.rejects(readFile(join(options.root, options.output, 'packaging.result.json')), { code: 'ENOENT' });
});

test('rejects source paths and parent symlink redirection before executing', async t => {
  const options = await fixture(t);
  for (const output of ['.', '../escape', 'scripts/attempt', '.git/attempt', 'node_modules/attempt']) await assert.rejects(runQualification({ ...options, output, suites: ['packaging'] }));
  await symlink(join(options.root, 'evidence'), join(options.root, 'alias'));
  await assert.rejects(runQualification({ ...options, output: 'alias/attempt', suites: ['packaging'] }), /canonical/);
});

test('actual child records stdout/stderr, nonzero exit and startup failure without a shell', async t => {
  const { root } = await fixture(t);
  const logPath = join(root, 'child.log');
  const result = await runCommand([process.execPath, '-e', 'process.stdout.write("out"); process.stderr.write("err"); process.exitCode=3;'], { root, logPath });
  assert.equal(result.exitCode, 3);
  assert.match(await readFile(logPath, 'utf8'), /outerr/);
  const missing = await runCommand([join(root, 'absent-program')], { root, logPath: join(root, 'missing.log') });
  assert.equal(missing.spawnError, 'ENOENT');
  assert.notEqual(missing.exitCode, 0);
});
