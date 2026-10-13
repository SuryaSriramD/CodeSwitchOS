import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile, rm, symlink, link } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { releaseIdentity, identityResourcePath, initializeReleaseIdentityResource, produceReleaseIdentityResource, readReleaseIdentityDescriptor } from './release-identity.mjs';
const version = { major: 0, minor: 1, patch: 0 };
const descriptor = () => ({ format: 1, releaseSequence: 12, channel: 'local_beta', version });
const caps = uuid => ({ version, buildUuid: uuid.repeat(16), runnerProtocols: [3, 4, 5, 6, 7, 8, 9, 10, 11] });
test('packaging identity agrees with native fixture but never includes rollout or authority', async () => {
  const expected = JSON.parse(await readFile(new URL('../docs/fixtures/release-identity-v1.json', import.meta.url)));
  assert.deepEqual(releaseIdentity(descriptor(), caps('01'), caps('02')), expected);
  assert.equal(Object.hasOwn(expected, 'rolloutId'), false); assert.equal(Object.hasOwn(expected, 'executionAvailable'), false);
});
test('explicit descriptor rejects inferred channels, unsafe sequence and mismatched binaries', () => {
  for (const delta of [{ format: 0 }, { channel: 'development' }, { releaseSequence: 0 }, { releaseSequence: 2 ** 53 }, { version: { ...version, patch: 1 } }, { rolloutId: 'injected' }]) {
    assert.throws(() => releaseIdentity({ ...descriptor(), ...delta }, caps('01'), caps('02')));
  }
  assert.throws(() => releaseIdentity(descriptor(), caps('00'), caps('02')));
  assert.throws(() => releaseIdentity(descriptor(), caps('01'), { ...caps('02'), runnerProtocols: [9] }));
  assert.throws(() => releaseIdentity(undefined, caps('01'), caps('02')));
});
async function root(t) { const path = await mkdtemp(join(tmpdir(), 'codeswitch-release-identity-')); t.after(() => rm(path, { recursive: true, force: true })); return path; }
test('development preparation and explicit reset remove any stale release identity', async t => {
  const r = await root(t); await initializeReleaseIdentityResource(r, true);
  await writeFile(identityResourcePath(r), JSON.stringify(releaseIdentity(descriptor(), caps('01'), caps('02'))));
  await produceReleaseIdentityResource({ root: r });
  assert.deepEqual(JSON.parse(await readFile(identityResourcePath(r))), { format: 0, status: 'development-unprovisioned' });
});
test('ordinary native test or development resource discovery never rewrites an existing release identity', async t => {
  const r = await root(t); await initializeReleaseIdentityResource(r, true);
  const exact = Buffer.from(`${JSON.stringify(releaseIdentity(descriptor(), caps('01'), caps('02')), null, 2)}\n`);
  await writeFile(identityResourcePath(r), exact);
  await initializeReleaseIdentityResource(r);
  await initializeReleaseIdentityResource(r, false);
  assert.deepEqual(await readFile(identityResourcePath(r)), exact);
});
test('failed explicit binary preparation preserves only the unprovisioned placeholder', async t => {
  const r = await root(t); await initializeReleaseIdentityResource(r, true);
  await writeFile(identityResourcePath(r), JSON.stringify(releaseIdentity(descriptor(), caps('01'), caps('02'))));
  await assert.rejects(produceReleaseIdentityResource({ root: r, application: join(r, 'missing-app'), helper: join(r, 'missing-helper'), descriptor: descriptor() }));
  assert.equal(JSON.parse(await readFile(identityResourcePath(r))).format, 0);
});
function binary(kind) {
  const b = Buffer.alloc(512), u = (at, value) => b.writeUInt32LE(value, at), w = (at, value) => b.writeBigUInt64LE(BigInt(value), at);
  u(0, 0xfeedfacf); u(4, 0x0100000c); u(12, 2); u(16, 2); u(20, 176);
  u(32, 0x1b); u(36, 24); b.fill(kind === 1 ? 1 : 2, 40, 56);
  u(56, 0x19); u(60, 152); b.write('__DATA_CONST', 64); w(96, 256); w(104, 256); u(120, 1);
  b.write(kind === 1 ? '__csapp' : '__csrun', 128); b.write('__DATA_CONST', 144); w(168, 128); u(176, 256);
  b.write('CSWBUILD-CAPS-V1', 256); b[272] = kind; b[274] = 1; w(288, 4088); b[296] = 5; b.write('0.1.0', 297);
  if (kind === 1) { u(276, 1); u(280, 9); u(284, 2); u(329, 2); u(333, 3); w(337, 12); }
  return b;
}
test('actual passive parser and explicit producer match the shared resource bytes', async t => {
  const r = await root(t), application = join(r, 'app'), helper = join(r, 'helper');
  await writeFile(application, binary(1), { mode: 0o755 }); await writeFile(helper, binary(2), { mode: 0o755 });
  const result = await produceReleaseIdentityResource({ root: r, application, helper, descriptor: descriptor() });
  assert.deepEqual(result, JSON.parse(await readFile(new URL('../docs/fixtures/release-identity-v1.json', import.meta.url))));
  assert.deepEqual(JSON.parse(await readFile(identityResourcePath(r))), result);
});
test('descriptor is bounded regular no-follow input, with no alias or directory reads', async t => {
  const r = await root(t), path = join(r, 'descriptor.json'); await writeFile(path, JSON.stringify(descriptor()));
  assert.deepEqual(await readReleaseIdentityDescriptor(path), descriptor());
  const symbolic = join(r, 'symbolic'); await symlink(path, symbolic); await assert.rejects(readReleaseIdentityDescriptor(symbolic));
  const hard = join(r, 'hard'); await link(path, hard); await assert.rejects(readReleaseIdentityDescriptor(hard)); await rm(hard);
  await writeFile(path, Buffer.alloc(4097, 32)); await assert.rejects(readReleaseIdentityDescriptor(path));
  await assert.rejects(readReleaseIdentityDescriptor(r));
});
