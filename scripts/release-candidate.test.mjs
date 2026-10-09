import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdtemp, mkdir, writeFile, readFile, readdir, lstat, realpath, rm, rename, symlink, link } from 'node:fs/promises';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { gunzipSync } from 'node:zlib';
import { readCapabilities } from './release-compatibility.mjs';
import { releaseIdentity } from './release-identity.mjs';
import { createCandidateArchive, ustarHeader } from './release-candidate-archive.mjs';
import { createReleaseCandidate, inspectReleaseCandidate, unsignedManifest, canonicalManifestBytes } from './release-candidate.mjs';

const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const requestId = '150ff96e-48e5-4dd5-929a-b789b5dd807f';
const release = () => ({ requestId, generation: 1, issuedAtMs: 1000, expiresAtMs: 2000, channel: 'local_beta', releaseSequence: 1,
  minimumMacos: { major: 14, minor: 0, patch: 0 }, rolloutSalt: 'a'.repeat(64), rolloutBasisPoints: 10000,
  download: { apiUrl: 'https://api.github.com/repos/example/CodeSwitchOS/releases/assets/123' } });
function binary(kind) {
  const bytes = Buffer.alloc(512), put = (at, value) => bytes.writeUInt32LE(value, at), wide = (at, value) => bytes.writeBigUInt64LE(BigInt(value), at);
  put(0, 0xfeedfacf); put(4, 0x0100000c); put(12, 2); put(16, 2); put(20, 176);
  put(32, 0x1b); put(36, 24); bytes.fill(kind === 'application' ? 1 : 2, 40, 56);
  put(56, 0x19); put(60, 152); bytes.write('__DATA_CONST', 64); wide(96, 256); wide(104, 256); put(120, 1);
  bytes.write(kind === 'application' ? '__csapp' : '__csrun', 128); bytes.write('__DATA_CONST', 144); wide(168, 128); put(176, 256);
  bytes.write('CSWBUILD-CAPS-V1', 256); bytes[272] = kind === 'application' ? 1 : 2; bytes[274] = 1;
  if (kind === 'application') { put(276, 1); put(280, 9); put(284, 2); put(329, 2); put(333, 3); wide(337, 12); }
  wide(288, 1016); bytes[296] = 5; bytes.write('0.1.0', 297);
  return bytes;
}
async function fileList(app, directory = app, prefix = '') {
  const result = [];
  for (const name of (await readdir(directory)).sort()) {
    const path = prefix ? `${prefix}/${name}` : name, full = join(directory, name), stat = await lstat(full);
    if (stat.isDirectory()) result.push(...await fileList(app, full, path));
    else result.push({ path, kind: 'file', mode: stat.mode & 0o777, bytes: stat.size, sha256: hash(await readFile(full)) });
  }
  return result;
}
async function fixture(t) {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'codeswitch-candidate-fixture-')));
  t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, 'CodeSwitchOS.app'), mac = join(app, 'Contents/MacOS'), resources = join(app, 'Contents/Resources/resources');
  await mkdir(mac, { recursive: true }); await mkdir(resources, { recursive: true });
  await writeFile(join(mac, 'codeswitch-desktop'), binary('application'), { mode: 0o755 });
  await writeFile(join(mac, 'codeswitch-runner-sidecar'), binary('helper'), { mode: 0o755 });
  await writeFile(join(app, 'Contents/Info.plist'), 'synthetic fixture; no publisher or bundle identity proof');
  const application = await readCapabilities(join(mac, 'codeswitch-desktop'), 'application'), helper = await readCapabilities(join(mac, 'codeswitch-runner-sidecar'), 'helper');
  await writeFile(join(resources, 'release-compatibility.json'), JSON.stringify({ format: 1, platform: 'macos_aarch64', application, helper }));
  await writeFile(join(resources, 'release-identity.json'), JSON.stringify(releaseIdentity({ format: 1, releaseSequence: release().releaseSequence, channel: release().channel, version: application.version }, application, helper)));
  await writeFile(join(root, 'source.txt'), 'source fixture'); await writeFile(join(root, 'qualification.log'), 'synthetic recorded outcome, not a real qualification');
  const input = { path: 'source.txt', kind: 'file', mode: (await lstat(join(root, 'source.txt'))).mode & 0o777, bytes: 14, sha256: hash('source fixture') };
  const git = { commit: null, branch: null, dirty: [] }, dependencies = [], toolchain = { platform: 'darwin', architecture: 'arm64',
    declared: { node: null, packageManager: null, rust: null, rustChannel: null }, observed: Object.fromEntries(['node', 'pnpm', 'rustc', 'cargo'].map(k => [k, { status: 'unavailable' }])) };
  const source = { schema: 2, createdAt: '2026-10-09T00:00:00.000Z', inputs: [input], sha256: hash(JSON.stringify([input])), git, dependencies, toolchain,
    identitySha256: hash(JSON.stringify({ git, dependencies, toolchain })) };
  const files = await fileList(app), appSha = hash(JSON.stringify(files));
  const value = { schema: 2, createdAt: source.createdAt, source,
    application: { path: app, files, sha256: appSha, signature: ['Signature=adhoc (synthetic)'], strictVerification: 'passed',
      signatureVerification: { command: ['/usr/bin/codesign', '--verify', '--deep', '--strict', app], status: 'passed', recordedAt: source.createdAt } },
    checks: [{ name: 'Synthetic input only', status: 'passed', scope: 'Fixture', method: 'Authored fixture', recordedAt: source.createdAt,
      evidence: [{ path: 'qualification.log', sha256: hash(await readFile(join(root, 'qualification.log'))) }] }],
    installedAcceptance: [{ name: 'Installed acceptance', status: 'not-run', scope: 'No real application', reason: 'Synthetic fixture' }] };
  const evidence = join(root, 'evidence.json'); await writeFile(evidence, JSON.stringify(value));
  return { root, sourceRoot: root, app, evidence, output: join(root, 'candidate'), release: release(), value, application };
}
const pathText = bytes => bytes.subarray(0, bytes.indexOf(0) < 0 ? bytes.length : bytes.indexOf(0)).toString('ascii');
function unpack(bytes) {
  const tar = gunzipSync(bytes), entries = []; let at = 0;
  while (!tar.subarray(at, at + 512).every(value => value === 0)) {
    const h = tar.subarray(at, at + 512), expected = Number.parseInt(pathText(h.subarray(148, 154)), 8);
    const check = Buffer.from(h); check.fill(32, 148, 156);
    assert.equal(check.reduce((sum, value) => sum + value, 0), expected);
    assert.equal(h.subarray(257, 265).toString('ascii'), 'ustar\0' + '00');
    assert.equal(Number.parseInt(pathText(h.subarray(108, 116)), 8), 0); assert.equal(Number.parseInt(pathText(h.subarray(136, 148)), 8), 0);
    const prefix = pathText(h.subarray(345, 500)), name = pathText(h.subarray(0, 100)), size = Number.parseInt(pathText(h.subarray(124, 136)), 8);
    entries.push({ path: prefix ? `${prefix}/${name}` : name, directory: h[156] === 53, body: tar.subarray(at + 512, at + 512 + size) });
    at += 512 + Math.ceil(size / 512) * 512;
  }
  assert.equal(tar.length - at, 1024); assert.ok(tar.subarray(at).every(value => value === 0));
  assert.equal(bytes[3], 0); assert.equal(bytes.readUInt32LE(4), 0); assert.equal(bytes[9], 255);
  return entries;
}

test('actual candidate packs deterministic plain USTAR and exact unsigned handoff, never publication authority', async t => {
  const f = await fixture(t), result = await createReleaseCandidate(f);
  const first = await readFile(join(f.output, 'CodeSwitchOS.app.tar.gz'));
  const entries = unpack(first);
  assert.equal(entries[0].path, 'CodeSwitchOS.app'); assert.equal(entries[0].directory, true);
  for (const file of f.value.application.files) assert.equal(hash(entries.find(e => e.path === `CodeSwitchOS.app/${file.path}`).body), file.sha256);
  const payload = JSON.parse(await readFile(join(f.output, 'manifest-payload.json')));
  assert.equal(payload.artifact.sha256, hash(first)); assert.equal(payload.artifact.sizeBytes, first.length);
  assert.equal(payload.artifact.dataSchema.writes, 9); assert.deepEqual(payload.version, f.application.version);
  assert.deepEqual(await readFile(join(f.output, 'manifest-signing-input.bin')), canonicalManifestBytes(payload));
  assert.equal(result.publicationAvailable, false); assert.equal(result.executionAvailable, false);
  assert.ok(result.gates.includes('bundle_team_and_identifier_verification')); assert.ok(result.gates.includes('installed_acceptance'));
  assert.equal((await inspectReleaseCandidate(f.output)).retryAvailable, false);
  await createReleaseCandidate({ ...f, output: join(f.root, 'second'), release: { ...f.release, requestId: '8a85bf8e-21d0-4770-b472-3db827b3d9ff' } });
  assert.deepEqual(first, await readFile(join(f.root, 'second/CodeSwitchOS.app.tar.gz')));
});
test('USTAR long names use bounded prefix fields and unsupported names never truncate', () => {
  const path = `CodeSwitchOS.app/${'a'.repeat(80)}/${'b'.repeat(60)}`, h = ustarHeader({ path, directory: false, mode: 0o644, size: 1 });
  assert.equal(`${pathText(h.subarray(345, 500))}/${pathText(h.subarray(0, 100))}`, path);
  for (const path of ['Other.app/a', 'CodeSwitchOS.app/../a', `CodeSwitchOS.app/${'a'.repeat(101)}`, 'CodeSwitchOS.app/a:b']) {
    assert.throws(() => ustarHeader({ path, directory: false, mode: 0o644, size: 0 }));
  }
  assert.throws(() => ustarHeader({ path: 'CodeSwitchOS.app', directory: true, mode: 0o755, size: 1 }));
});
test('file links and case aliases are refused without output reservation', async t => {
  for (const kind of ['symlink', 'hardlink', 'case']) {
    const f = await fixture(t), source = join(f.app, 'Contents/Info.plist'), target = join(f.app, `Contents/${kind === 'case' ? 'INFO.PLIST' : 'alias'}`);
    if (kind === 'symlink') await symlink('Info.plist', target);
    else if (kind === 'hardlink') await link(source, target);
    else {
      // A case-insensitive host cannot represent a separate alias. Exercise the
      // same fixed path policy through two exact evidence names on those hosts.
      const expected = [...f.value.application.files, { ...f.value.application.files[0], path: 'Contents/INFO.PLIST' }];
      await assert.rejects(createCandidateArchive({ app: f.app, destination: join(f.root, 'archive'), expectedFiles: expected })); continue;
    }
    await assert.rejects(createCandidateArchive({ app: f.app, destination: join(f.root, 'archive'), expectedFiles: f.value.application.files }));
    await assert.rejects(lstat(join(f.root, 'archive')), { code: 'ENOENT' });
  }
});
test('changed original file content leaves a partial exclusive archive and cannot retry/adopt it', async t => {
  const f = await fixture(t), file = join(f.app, 'Contents/Info.plist'), old = await readFile(file);
  await writeFile(file, Buffer.alloc(old.length, 120));
  await mkdir(f.output);
  const destination = join(f.output, 'CodeSwitchOS.app.tar.gz');
  await assert.rejects(createCandidateArchive({ app: f.app, destination, expectedFiles: f.value.application.files }));
  assert.ok((await lstat(destination)).isFile());
  await writeFile(file, old);
  await assert.rejects(createCandidateArchive({ app: f.app, destination, expectedFiles: f.value.application.files }), { code: 'EEXIST' });
  assert.deepEqual(await inspectReleaseCandidate(f.output), { status: 'incomplete_or_unknown', publicationAvailable: false, executionAvailable: false, retryAvailable: false });
});
test('lost successful reply recovers only read-only unsigned status and never overwrites the original destination', async t => {
  const f = await fixture(t); await createReleaseCandidate(f);
  const before = await readFile(join(f.output, 'candidate.json'));
  await assert.rejects(createReleaseCandidate(f), { code: 'EEXIST' });
  assert.deepEqual(await readFile(join(f.output, 'candidate.json')), before);
  assert.equal((await inspectReleaseCandidate(f.output)).requestId, requestId);
  await writeFile(join(f.output, 'manifest-signing-input.bin'), 'corrupted');
  await assert.rejects(inspectReleaseCandidate(f.output));
});
test('stale passive resource, changed source and changed evidence references refuse before output effects', async t => {
  for (const change of ['resource', 'resource-path', 'source', 'evidence']) {
    const f = await fixture(t);
    if (change === 'resource') {
      const path = join(f.app, 'Contents/Resources/resources/release-compatibility.json'), value = JSON.parse(await readFile(path)); value.application.buildUuid = '03'.repeat(16); await writeFile(path, JSON.stringify(value));
    } else if (change === 'resource-path') await rename(join(f.app, 'Contents/Resources/resources/release-compatibility.json'), join(f.app, 'Contents/Resources/release-compatibility.json'));
    else await writeFile(join(f.root, change === 'source' ? 'source.txt' : 'qualification.log'), 'changed');
    await assert.rejects(createReleaseCandidate(f)); await assert.rejects(lstat(f.output), { code: 'ENOENT' });
  }
});
test('exact schema2 byte order matches the shared native fixture and metadata cannot smuggle credentials or unsafe numbers', async () => {
  const caps = { version: { patch: 3, major: 1, minor: 2 }, schemaMin: 1, schemaMax: 9 }, artifact = { sha256: 'b'.repeat(64), sizeBytes: 42 };
  const value = unsignedManifest(release(), caps, artifact, 'c'.repeat(64));
  const expected = '{"schema":2,"generation":1,"issuedAtMs":1000,"expiresAtMs":2000,"channel":"local_beta","releaseSequence":1,"version":{"major":1,"minor":2,"patch":3},"artifact":{"platform":"macos_aarch64","format":"macos_app_tar_gz","minimumMacos":{"major":14,"minor":0,"patch":0},"sha256":"' + 'b'.repeat(64) + '","sizeBytes":42,"dataSchema":{"readsMin":1,"readsMax":9,"writes":9},"sourceEvidenceSha256":"' + 'c'.repeat(64) + '"},"rolloutSalt":"' + 'a'.repeat(64) + '","rolloutBasisPoints":10000,"download":{"apiUrl":"https://api.github.com/repos/example/CodeSwitchOS/releases/assets/123"}}';
  assert.equal((await readFile(new URL('../docs/fixtures/release-candidate-signing-v2.json', import.meta.url), 'utf8')).trimEnd(), expected);
  assert.equal(canonicalManifestBytes(value).toString(), `CodeSwitchOS\0publisher-release-manifest\0v2\0${expected}`);
  for (const changed of [{ keyId: 'injected' }, { generation: 2 ** 53 }, { expiresAtMs: 1000 }, { rolloutBasisPoints: 10001 }, { channel: 'unknown' }]) {
    assert.throws(() => unsignedManifest({ ...release(), ...changed }, caps, artifact, 'c'.repeat(64)));
  }
  for (const apiUrl of ['https://token@api.github.com/repos/a/b/releases/assets/1', 'https://api.github.com/repos/a/b/releases/assets/1?token=secret',
    'https://api.github.com/repos/a/b/releases/assets/01', 'https://api.github.com/repos/a/b/releases/assets/18446744073709551616', 'http://api.github.com/repos/a/b/releases/assets/1']) {
    assert.throws(() => unsignedManifest({ ...release(), download: { apiUrl } }, caps, artifact, 'c'.repeat(64)));
  }
});
test('candidate channel and sequence must match the exact pre-sign bundle identity', async t => {
  for (const change of ['channel', 'sequence', 'missing', 'development', 'uuid']) {
    const f = await fixture(t), path = join(f.app, 'Contents/Resources/resources/release-identity.json');
    if (change === 'channel') f.release.channel = 'stable';
    else if (change === 'sequence') f.release.releaseSequence += 1;
    else if (change === 'missing') await rm(path);
    else if (change === 'development') await writeFile(path, JSON.stringify({ format: 0, status: 'development-unprovisioned' }));
    else { const value = JSON.parse(await readFile(path)); value.helperBuildUuid = '03'.repeat(16); await writeFile(path, JSON.stringify(value)); }
    await assert.rejects(createReleaseCandidate(f)); await assert.rejects(lstat(f.output), { code: 'ENOENT' });
  }
});
test('output inside the bundle is refused and incomplete or forged status never grants execution', async t => {
  const f = await fixture(t);
  await assert.rejects(createReleaseCandidate({ ...f, output: join(f.app, 'candidate') }));
  await assert.rejects(lstat(join(f.app, 'candidate')), { code: 'ENOENT' });
  await mkdir(f.output); await writeFile(join(f.output, 'candidate.json'), JSON.stringify({ format: 1, status: 'unsigned_candidate', requestId, files: [], publicationAvailable: true, executionAvailable: true }));
  await assert.rejects(inspectReleaseCandidate(f.output));
});
