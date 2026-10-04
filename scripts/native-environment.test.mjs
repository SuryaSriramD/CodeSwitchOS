import assert from 'node:assert/strict';
import { mkdtemp, mkdir, rm, symlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { nativeEnvironment } from './native-environment.mjs';

test('independent checkouts use separate stable caches, including nested invocation and path aliases', async () => {
  const directory = await mkdtemp(join(tmpdir(), 'codeswitch-native-env-'));
  try {
    const first = join(directory, 'first'); const second = join(directory, 'second'); const alias = join(directory, 'alias');
    await mkdir(first); await mkdir(second); await symlink(first, alias);
    const prepare = (root, cwd = root) => nativeEnvironment({ root, cwd, home: '/fixture/home', platform: 'darwin', environment: { PATH: '/usr/bin' } });
    const original = await prepare(first);
    assert.notEqual(original.CARGO_TARGET_DIR, (await prepare(second)).CARGO_TARGET_DIR);
    assert.equal(original.CARGO_TARGET_DIR, (await prepare(alias)).CARGO_TARGET_DIR);
    assert.equal(original.CARGO_TARGET_DIR, (await prepare(first, join(first, 'apps/desktop'))).CARGO_TARGET_DIR);
    assert.match(original.CARGO_TARGET_DIR, /^\/fixture\/home\/Library\/Caches\/CodeSwitchOS\/cargo-targets\/[a-f0-9]{24}$/);
    assert.equal(original.MACOSX_DEPLOYMENT_TARGET, '14.0');
    assert.equal(original.PATH, '/fixture/home/.cargo/bin:/usr/bin');
  } finally { await rm(directory, { recursive: true, force: true }); }
});

test('explicit target/toolchain environment is retained without changing the caller', async () => {
  const environment = { CARGO_TARGET_DIR: '../../chosen', MACOSX_DEPLOYMENT_TARGET: '15.0', PATH: '/bin', CARGO_BUILD_TARGET: 'aarch64-apple-darwin' };
  const result = await nativeEnvironment({ root: '/nonexistent', cwd: '/repo/apps/desktop', home: '/fixture/home', platform: 'darwin', environment });
  assert.equal(result.CARGO_TARGET_DIR, '/repo/chosen');
  assert.equal(result.MACOSX_DEPLOYMENT_TARGET, '15.0');
  assert.equal(result.CARGO_BUILD_TARGET, environment.CARGO_BUILD_TARGET);
  assert.equal(environment.CARGO_TARGET_DIR, '../../chosen');
  assert.equal(environment.PATH, '/bin');
});

test('non-macOS builds keep Cargo default target selection', async () => {
  const result = await nativeEnvironment({ root: '/nonexistent', cwd: '/repo', home: '/fixture/home', platform: 'linux', environment: {} });
  assert.equal(result.CARGO_TARGET_DIR, undefined);
  assert.equal(result.MACOSX_DEPLOYMENT_TARGET, undefined);
});
