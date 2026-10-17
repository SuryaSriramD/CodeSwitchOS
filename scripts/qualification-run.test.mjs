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
  assert.ok(command.includes('--locked'));
  assert.ok(command.includes('--test-threads=1'));
  assert.ok(!command.includes('--exclude'));
  command[0] = 'modified';
  assert.equal(selectSuites(['native'])[0].command[0], 'node');
});

test('minimum-compiler compilation is an explicit locked suite with no inferred test pass', () => {
  const [suite] = selectSuites(['msrv']);
  assert.deepEqual(suite.command, ['node', 'scripts/native.mjs', 'cargo', '+1.88.0', 'check', '--workspace', '--all-targets', '--locked']);
  assert.match(suite.scope, /no runtime test/);
});

const nativeSummary = (passed, failed = 0, ignored = 0, state = failed ? 'FAILED' : 'ok') =>
  `test result: ${state}. ${passed} passed; ${failed} failed; ${ignored} ignored; 0 measured; 17 filtered out; finished in 0.01s\n`;

test('native selection requires completed passing cases; empty, missing and ignored-only output fail', async t => {
  for (const output of ['', 'running 1 test\ntest unfinished ... ', nativeSummary(0), nativeSummary(0, 0, 4)]) {
    const options = await fixture(t);
    options.execute = async (_command, { logPath }) => {
      await writeFile(logPath, output, { flag: 'wx' });
      return { exitCode: 0, signal: null, interrupted: false };
    };
    const result = await runQualification({ ...options, suites: ['baseline-canary'] });
    assert.equal(result.status, 'failed');
    const [check] = await read(join(options.root, options.output, 'checks.json'));
    assert.equal(check.status, 'failed');
    assert.equal(check.nativeResults.valid, false);
    assert.match(check.reason, /nonempty passing test selection/);
  }
});

test('mixed Rust targets retain all passed and ignored counts without treating empty targets as acceptance', async t => {
  const options = await fixture(t);
  options.execute = async (_command, { logPath }) => {
    await writeFile(logPath, nativeSummary(0) + nativeSummary(9, 0, 2) + nativeSummary(4, 0, 1));
    return { exitCode: 0, signal: null, interrupted: false };
  };
  const result = await runQualification({ ...options, suites: ['native'] });
  assert.equal(result.status, 'passed');
  const [check] = await read(join(options.root, options.output, 'checks.json'));
  assert.deepEqual(check.nativeResults, { summaries: 3, passed: 13, failed: 0, ignored: 3, failedSummaries: 0, valid: true });
});

test('failed native summaries or unsafe counts cannot pass even when the child claims success', async t => {
  for (const output of [nativeSummary(3, 1), nativeSummary(3, 0, 0, 'FAILED'), nativeSummary('9007199254740992')]) {
    const options = await fixture(t);
    options.execute = async (_command, { logPath }) => {
      await writeFile(logPath, output);
      return { exitCode: 0, signal: null, interrupted: false };
    };
    const result = await runQualification({ ...options, suites: ['baseline-integration'] });
    assert.equal(result.status, 'failed');
  }
});

test('a genuine passing native summary never overrides process failure or interruption', async t => {
  for (const outcome of [
    { exitCode: 1, signal: null, interrupted: false },
    { exitCode: 0, signal: null, interrupted: true },
  ]) {
    const options = await fixture(t);
    options.execute = async (_command, { logPath }) => {
      await writeFile(logPath, nativeSummary(4));
      return outcome;
    };
    const result = await runQualification({ ...options, suites: ['native'] });
    assert.equal(result.status, 'failed');
    const [check] = await read(join(options.root, options.output, 'checks.json'));
    assert.equal(check.nativeResults.valid, true);
    assert.equal(check.status, 'failed');
  }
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

// A forced browser owner exit is not proof that detached browser work settled.
test('unsettled editor browser ownership stops later suites without changing failure or source evidence', async t => {
  for (const outcome of [
    { exitCode: 70, signal: null, interrupted: false },
    { exitCode: null, signal: 'SIGKILL', interrupted: false },
    { exitCode: null, signal: null, interrupted: false, spawnError: 'ENOENT' },
    { exitCode: null, signal: null, interrupted: false },
    { signal: null, interrupted: false },
    { exitCode: -1, signal: null, interrupted: false },
    { exitCode: 143, signal: null, interrupted: false },
    { exitCode: 2, signal: null, interrupted: false },
    { exitCode: 0, signal: null, interrupted: false, processOutcomeUnknown: true },
  ]) {
    const options = await fixture(t); let calls = 0;
    options.execute = async (_command, { logPath }) => { calls++; await writeFile(logPath, 'Unsettled fixture'); return outcome; };
    const result = await runQualification({ ...options, suites: ['editor-browser', 'build'] });
    const checks = await read(join(options.root, options.output, 'checks.json'));
    assert.equal(calls, 1); assert.equal(result.recoveryRequired, true);
    assert.equal(result.status, 'failed'); assert.equal(result.sourceStable, true);
    assert.deepEqual(checks.map(check => check.status), ['failed', 'not-run', 'passed']);
    assert.match(checks[1].reason, /ownership is unresolved/);
  }
});

test('settled ordinary editor browser assertion failure remains failed while independent suites can run', async t => {
  const options = await fixture(t); let calls = 0;
  options.execute = async (_command, { logPath }) => { calls++; await writeFile(logPath, 'Known outcome'); return { exitCode: calls === 1 ? 1 : 0, signal: null, interrupted: false }; };
  const result = await runQualification({ ...options, suites: ['editor-browser', 'build'] });
  assert.equal(calls, 2); assert.equal(result.status, 'failed'); assert.equal(result.recoveryRequired, undefined);
});
