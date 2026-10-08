import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { chmod, lstat, mkdir, mkdtemp, readFile, readdir, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import { needsRunner, needsTestRunner, runnerBuildPlan, stageExecutable } from './runner-packaging.mjs';

const triple = 'aarch64-apple-darwin';
const base = { command: 'cargo', args: ['build'], host: triple, root: '/repo', cwd: '/repo', environment: {} };
const plan = patch => runnerBuildPlan({ ...base, ...patch });

test('scoped native owner tests prepare their watchdog independently of desktop staging', () => {
  for (const args of [
    ['test', '-p', 'codeswitch-orchestrator', 'restricted_canary'],
    ['t', '-pcodeswitch-orchestrator@0.1.0', '--lib'],
    ['test', '--workspace', '--exclude', 'codeswitch-desktop'],
    ['test', '--manifest-path', 'crates/orchestrator/Cargo.toml'],
    ['test', '-p', 'codeswitch-*'], ['test'],
  ]) assert.equal(needsTestRunner('cargo', args), true, JSON.stringify(args));
  for (const args of [
    ['test', '-p', 'codeswitch-storage'], ['test', '-p', 'codeswitch-providers'],
    ['test', '--manifest-path', 'crates/storage/Cargo.toml'], ['test', '--help'],
    ['build', '-p', 'codeswitch-orchestrator'],
    ['test', '--workspace', '--exclude', 'codeswitch-desktop', '--exclude', 'codeswitch-orchestrator'],
    ['test', '-p', 'codeswitch-storage', '--', '-p', 'codeswitch-orchestrator'],
  ]) assert.equal(needsTestRunner('cargo', args), false, JSON.stringify(args));
  assert.equal(needsTestRunner('tauri', ['dev']), false);
  assert.equal(needsRunner('cargo', ['test', '-p', 'codeswitch-orchestrator']), false);
});

test('only desktop compilation prepares the helper; test-program arguments have no authority', () => {
  for (const args of [['fmt', '--check'], ['clean'], ['metadata'], ['test', '--help'], ['build', '-p', 'codeswitch-runner'], ['test', '--manifest-path', 'crates/providers/Cargo.toml']]) {
    assert.equal(needsRunner('cargo', args), false, JSON.stringify(args));
  }
  assert.equal(needsRunner('cargo', ['test', '--workspace', '--', '--help', '-p', 'codeswitch-runner']), true);
  assert.equal(needsRunner('tauri', ['dev']), true);
  assert.equal(needsRunner('tauri', ['build']), true);
  assert.equal(needsRunner('tauri', ['-vv', 'build']), true);
  assert.equal(needsRunner('tauri', ['--verbose', 'dev']), true);
  assert.equal(needsRunner('tauri', ['info']), false);
});

test('workspace, desktop package identities and globs cannot bypass staging', () => {
  for (const args of [['check', '--workspace', '-p', 'codeswitch-runner'], ['clippy', '--all'], ['test', '-p', 'codeswitch-desktop@0.1.0'], ['build', '-p', 'codeswitch-*'], ['b', '-pcodeswitch-desktop'], ['c', '--package=codeswitch-desktop'], ['rustc', '-p', 'codeswitch-desktop']]) {
    assert.equal(needsRunner('cargo', args), true, JSON.stringify(args));
  }
  assert.equal(needsRunner('cargo', ['test', '--workspace', '--exclude', 'codeswitch-desktop']), false);
  assert.equal(needsRunner('cargo', ['test', '--workspace', '--manifest-path', 'crates/orchestrator/Cargo.toml']), true);
  assert.equal(needsRunner('cargo', ['test', '-p=codeswitch-desktop']), true);
});

test('runner target is explicit and its output never aliases the staged executable', () => {
  const result = plan({});
  assert.equal(result.artifact, `/repo/target/${triple}/debug/codeswitch-runner`);
  assert.equal(result.applicationArtifact, `/repo/target/${triple}/debug/codeswitch-desktop`);
  assert.equal(result.staging, `/repo/apps/desktop/src-tauri/binaries/codeswitch-runner-sidecar-${triple}`);
  assert.deepEqual(result.cargoArgs.slice(-2), ['--target', triple]);
  assert.equal(result.cargoArgs.includes('codeswitch-desktop'), false);
});

test('Cargo target-directory precedence remains relative to invocation directory', () => {
  assert.equal(plan({ cwd: '/repo/apps/desktop', environment: { CARGO_TARGET_DIR: '../../cache' } }).artifact, `/repo/cache/${triple}/debug/codeswitch-runner`);
  assert.equal(plan({ args: ['test', '--target-dir', '../chosen'], cwd: '/repo/apps', environment: { CARGO_TARGET_DIR: '/ignored' } }).artifact, `/repo/chosen/${triple}/debug/codeswitch-runner`);
});

test('Tauri debug and release, Cargo shorthand and bench choose the matching profile', () => {
  for (const [command, args, expected] of [
    ['tauri', ['build'], 'release'], ['tauri', ['build', '--debug'], 'debug'],
    ['tauri', ['build', '-d'], 'debug'], ['tauri', ['dev'], 'debug'],
    ['tauri', ['-vv', 'build'], 'release'],
    ['tauri', ['dev', '--release'], 'release'], ['cargo', ['build', '-r'], 'release'],
    ['cargo', ['bench'], 'release'], ['cargo', ['build', '--profile', 'dev'], 'debug'],
    ['cargo', ['build', '--profile=release'], 'release'],
  ]) assert.equal(plan({ command, args }).profile, expected, JSON.stringify(args));
});

test('explicit target forms and toolchain select the helper without shell interpolation', () => {
  assert.equal(plan({ command: 'tauri', args: ['build', '-t', triple] }).target, triple);
  assert.equal(plan({ environment: { CARGO_BUILD_TARGET: triple } }).target, triple);
  const result = plan({ args: ['+stable', 'build', '--locked', '--offline', '--frozen', '--target', triple], root: '/repo with spaces' });
  assert.equal(result.cargoArgs[0], '+stable');
  assert.ok(result.cargoArgs.includes('/repo with spaces/Cargo.toml'));
  assert.deepEqual(result.cargoArgs.slice(-3), ['--locked', '--offline', '--frozen']);
});

test('unsupported target/profile and ambiguous Tauri pass-through fail before staging', () => {
  for (const patch of [
    { args: ['build', '--target', 'x86_64-apple-darwin'] },
    { command: 'tauri', args: ['build', '-t', 'universal-apple-darwin'] },
    { environment: { CARGO_BUILD_TARGET: 'wasm32-unknown-unknown' } },
    { args: ['build', '--profile', 'custom'] },
    { args: ['build', '--profile', 'release', '-r'] },
    { command: 'tauri', args: ['build', '--', '--profile', 'dev'] },
    { command: 'tauri', args: ['dev', '-r', 'cargo'] },
    { args: ['build', '--target', triple, '--target', triple] },
    { args: ['build', '--target='] },
    { args: ['build', '--target'] },
  ]) assert.throws(() => plan(patch), undefined, JSON.stringify(patch));
});

async function fixture(t) {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-runner-staging-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const source = join(root, 'runner');
  const target = join(root, 'binaries', 'sidecar');
  await writeFile(source, 'synthetic runner bytes', { mode: 0o755 });
  return { root, source, target };
}

test('atomic staging records the copied bytes and avoids replacing an identical helper', async t => {
  const { source, target } = await fixture(t);
  const first = await stageExecutable(source, target);
  const before = await lstat(target);
  assert.equal(first.changed, true);
  assert.equal(first.sha256, createHash('sha256').update(await readFile(target)).digest('hex'));
  assert.equal(before.mode & 0o777, 0o755);
  assert.deepEqual(await stageExecutable(source, target), { ...first, changed: false });
  assert.equal((await lstat(target)).ino, before.ino);
  await writeFile(source, 'replacement');
  assert.equal((await stageExecutable(source, target)).changed, true);
  assert.equal(await readFile(target, 'utf8'), 'replacement');
  assert.deepEqual(await readdir(join(target, '..')), ['sidecar']);
});

test('invalid source preserves the last staged helper and rejects a symlink source', async t => {
  const { root, source, target } = await fixture(t);
  await stageExecutable(source, target);
  await chmod(source, 0o644);
  await assert.rejects(stageExecutable(source, target), /regular executable/);
  assert.equal(await readFile(target, 'utf8'), 'synthetic runner bytes');
  await chmod(source, 0o755);
  const link = join(root, 'source-link');
  await symlink(source, link);
  await assert.rejects(stageExecutable(link, target), /regular executable/);
  await assert.rejects(stageExecutable('relative', target), /absolute/);
});

test('destination symlink is replaced without changing its referent', async t => {
  const { root, source, target } = await fixture(t);
  const unrelated = join(root, 'unrelated');
  await writeFile(unrelated, 'keep');
  await mkdir(join(root, 'binaries'));
  await symlink(unrelated, target);
  await stageExecutable(source, target);
  assert.equal((await lstat(target)).isSymbolicLink(), false);
  assert.equal(await readFile(unrelated, 'utf8'), 'keep');
});

test('unsafe staging directory and failed replacement leave no temporary files', async t => {
  const { root, source, target } = await fixture(t);
  const actual = join(root, 'actual');
  await mkdir(actual);
  await symlink(actual, join(root, 'binaries'));
  await assert.rejects(stageExecutable(source, target), /real directory/);
  assert.deepEqual(await readdir(actual), []);
  await rm(join(root, 'binaries'));
  await mkdir(target, { recursive: true });
  await assert.rejects(stageExecutable(source, target));
  assert.deepEqual(await readdir(join(root, 'binaries')), ['sidecar']);
});

test('interrupted preparation cannot continue after a child exits successfully', { skip: process.platform !== 'darwin', timeout: 10000 }, async t => {
  const { root } = await fixture(t);
  const commands = join(root, 'commands');
  await mkdir(commands);
  await writeFile(join(commands, 'rustc'), `#!/bin/sh\nprintf 'host: ${triple}\\n'\n`, { mode: 0o755 });
  await writeFile(join(commands, 'cargo'), '#!/bin/sh\ntrap \'exit 0\' TERM\nprintf "FAKE_CARGO_READY\\n"\nwhile :; do /bin/sleep 0.05; done\n', { mode: 0o755 });
  const program = `import { prepareRunner } from ${JSON.stringify(new URL('./runner-packaging.mjs', import.meta.url).href)};
    try { await prepareRunner({ command: 'cargo', args: ['build'], root: process.argv[1], cwd: process.argv[1], environment: { PATH: process.argv[2] } }); process.stdout.write('UNEXPECTED_SUCCESS'); }
    catch (error) { process.stderr.write(error.message); process.exitCode = 1; }`;
  const child = spawn(process.execPath, ['--input-type=module', '-e', program, root, commands], { stdio: ['ignore', 'pipe', 'pipe'] });
  t.after(() => child.kill('SIGKILL'));
  let output = ''; let interrupted = false;
  child.stdout.on('data', bytes => {
    output += bytes.toString();
    if (!interrupted && output.includes('FAKE_CARGO_READY')) { interrupted = true; child.kill('SIGTERM'); }
  });
  child.stderr.on('data', bytes => { output += bytes.toString(); });
  const code = await new Promise((accept, reject) => { child.once('error', reject); child.once('close', accept); });
  assert.equal(interrupted, true);
  assert.equal(code, 1);
  assert.match(output, /interrupted/);
  assert.doesNotMatch(output, /UNEXPECTED_SUCCESS|Private runner staged/);
  await assert.rejects(lstat(join(root, 'apps')), { code: 'ENOENT' });
});
