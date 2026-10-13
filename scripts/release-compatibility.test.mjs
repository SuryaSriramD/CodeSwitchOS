import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, readFile, writeFile, rm, symlink, link } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { initializeCompatibilityResource, parseCapabilities, produceCompatibilityResource, readCapabilities } from './release-compatibility.mjs';

function fixture(kind, version = 4) {
  const bytes = Buffer.alloc(512), put = (at, v) => bytes.writeUInt32LE(v, at), wide = (at, v) => bytes.writeBigUInt64LE(BigInt(v), at);
  put(0, 0xfeedfacf); put(4, 0x0100000c); put(12, 2); put(16, 2); put(20, 176);
  put(32, 0x1b); put(36, 24); bytes.fill(kind === 'application' ? 1 : 2, 40, 56);
  put(56, 0x19); put(60, 152); bytes.write('__DATA_CONST', 64); wide(96, 256); wide(104, 256); put(120, 1);
  bytes.write(kind === 'application' ? '__csapp' : '__csrun', 128); bytes.write('__DATA_CONST', 144); wide(168, 128); put(176, 256);
  bytes.write(`CSWBUILD-CAPS-V${version}`, 256); bytes[272] = kind === 'application' ? 1 : 2; bytes[274] = version;
  if (kind === 'application') { put(276, 1); put(280, 7); put(284, 2); }
  wide(288, 4088); bytes[296] = 5; bytes.write('0.1.0', 297);
  if (kind === 'application') { put(329, 2); put(333, 3); wide(337, 12); if (version >= 2) wide(345, 6); if (version >= 3) wide(353, 6); if (version >= 4) wide(361, 6); }
  return bytes;
}
const parse = (bytes, kind = 'application') => parseCapabilities(bytes.length, kind, async (at, length) => { if (at + length > bytes.length) throw Error('bounded'); return bytes.subarray(at, at + length); });
test('passive binary parser binds independent app/helper UUIDs and explicit unsupported activation', async () => {
  const app = await parse(fixture('application')), helper = await parse(fixture('helper'), 'helper');
  assert.equal(app.buildUuid, '01'.repeat(16)); assert.equal(helper.buildUuid, '02'.repeat(16));
  assert.deepEqual(app.runnerProtocols, [3, 4, 5, 6, 7, 8, 9, 10, 11]); assert.equal(app.schemaMax, 7); assert.equal(app.indexedRecordFormat, 2);
  assert.equal(helper.schemaMax, 0); assert.equal(app.ordinaryActivationSupported, false); assert.equal(helper.ordinaryActivationSupported, false);
  assert.equal(app.defaultJournalFormat, 2); assert.equal(app.activatedJournalFormat, 3); assert.deepEqual(app.recognizedJournalFormats, [2, 3]);
  const retained = fixture('application'); retained.writeUInt32LE(0x10000000, 192); assert.deepEqual(await parse(retained), app);
});
test('v11 exact protocol set refuses older, incomplete and unknown future helpers', async () => {
  for (const kind of ['application', 'helper']) {
    for (const mask of [504n, 1016n, 2040n, 8184n]) {
      const bytes = fixture(kind); bytes.writeBigUInt64LE(mask, 288);
      await assert.rejects(parse(bytes, kind));
    }
  }
});
test('architecture, load-command, range and section bounds fail closed before large allocations', async () => {
  for (const [at, value] of [[0, 0xcafebabe], [4, 0x01000007], [12, 6], [16, 1025], [20, 1024 ** 2 + 1], [36, 16], [60, 144], [120, 2], [176, 32], [192, 1]]) {
    const bytes = fixture('application'); bytes.writeUInt32LE(value, at); await assert.rejects(parse(bytes), undefined, `field ${at}`);
  }
  let calls = 0; await assert.rejects(parseCapabilities(1024 ** 3 + 1, 'application', async () => { calls++; })); assert.equal(calls, 0);
});
test('missing/duplicate identities and foreign capability sections are rejected', async () => {
  let bytes = fixture('application'); bytes.fill(0, 40, 56); await assert.rejects(parse(bytes));
  bytes = fixture('application'); bytes.fill(0, 128, 144); await assert.rejects(parse(bytes));
  bytes = fixture('application'); bytes.writeUInt32LE(3, 16); bytes.writeUInt32LE(200, 20); bytes.writeUInt32LE(0x1b, 208); bytes.writeUInt32LE(24, 212); bytes.fill(3, 216, 232); await assert.rejects(parse(bytes));
  await assert.rejects(parse(fixture('helper')));
});
test('unknown flags, reserved bytes, versions and active ordinary claims are not accepted', async () => {
  for (const [at, value] of [[16, 2], [17, 1], [18, 5], [19, 1], [32, 0], [40, 33], [41, 118], [73, 1], [127, 1]]) {
    const bytes = fixture('application'); bytes[256 + at] = value; await assert.rejects(parse(bytes), undefined, `stamp ${at}`);
  }
});
async function files(t) {
  const root = await mkdtemp(join(tmpdir(), 'codeswitch-compatibility-')); t.after(() => rm(root, { recursive: true, force: true }));
  const application = join(root, 'app'), helper = join(root, 'helper');
  await writeFile(application, fixture('application'), { mode: 0o755 }); await writeFile(helper, fixture('helper'), { mode: 0o755 });
  return { root, application, helper, version: { major: 0, minor: 1, patch: 0 } };
}
test('exclusive resource generation matches actual artifacts and reset removes stale claims', async t => {
  const f = await files(t), path = join(f.root, 'apps/desktop/src-tauri/resources/release-compatibility.json');
  await initializeCompatibilityResource(f.root, true); assert.equal(JSON.parse(await readFile(path)).format, 0);
  const value = await produceCompatibilityResource(f); assert.deepEqual(JSON.parse(await readFile(path)), value);
  await initializeCompatibilityResource(f.root, true); assert.equal(JSON.parse(await readFile(path)).format, 0);
  await assert.rejects(produceCompatibilityResource({ ...f, version: { major: 2, minor: 0, patch: 0 } }));
  assert.equal(JSON.parse(await readFile(path)).format, 0);
});
test('symlink/hardlink artifacts never become packaging compatibility inputs', async t => {
  for (const hard of [false, true]) {
    const f = await files(t), alias = join(f.root, 'alias');
    if (hard) await link(f.application, alias); else await symlink(f.application, alias);
    await assert.rejects(readCapabilities(alias, 'application'));
  }
});
test('missing binary never silently reuses a previously generated resource', async t => {
  const f = await files(t); await produceCompatibilityResource(f); await initializeCompatibilityResource(f.root, true); await rm(f.helper);
  await assert.rejects(produceCompatibilityResource(f));
  assert.equal(JSON.parse(await readFile(join(f.root, 'apps/desktop/src-tauri/resources/release-compatibility.json'))).format, 0);
});

test('request-index support is explicit; legacy schema and helper cannot supply it', async () => {
  const current = await parse(fixture('application'));
  assert.deepEqual(current.recognizedRequestClaimArchiveFormats, [1, 2]);
  assert.deepEqual((await parse(fixture('helper'), 'helper')).recognizedRequestClaimArchiveFormats, []);
  const old = await parse(fixture('application', 1));
  assert.equal(old.schemaMax, current.schemaMax);
  assert.equal(Object.hasOwn(old, 'recognizedRequestClaimArchiveFormats'), false);
  const next = fixture('application'); next.writeBigUInt64LE(6n, 345);
  assert.deepEqual((await parse(next)).recognizedRequestClaimArchiveFormats, [1, 2]);
  for (const mask of [0n, 1n, 4n, 8n, 0xffffffffffffffffn]) {
    const wrong = fixture('application'); wrong.writeBigUInt64LE(mask, 345); await assert.rejects(parse(wrong));
  }
  const helper = fixture('helper'); helper.writeBigUInt64LE(2n, 345); await assert.rejects(parse(helper, 'helper'));
  const mismatched = fixture('application', 1); mismatched[274] = 2; await assert.rejects(parse(mismatched));
});
test('resource format distinguishes explicit canonical and request readers from legacy unknown support', async t => {
  const f = await files(t); assert.equal((await produceCompatibilityResource(f)).format, 4);
  await writeFile(f.application, fixture('application', 3)); await writeFile(f.helper, fixture('helper', 3));
  assert.equal((await produceCompatibilityResource(f)).format, 3);
  await writeFile(f.application, fixture('application', 2)); await writeFile(f.helper, fixture('helper', 2));
  const requestOnly = await produceCompatibilityResource(f); assert.equal(requestOnly.format, 2);
  assert.equal(Object.hasOwn(requestOnly.application, 'recognizedCanonicalChatEvidenceFormats'), false);
  await writeFile(f.application, fixture('application', 1)); await writeFile(f.helper, fixture('helper', 1));
  const legacy = await produceCompatibilityResource(f); assert.equal(legacy.format, 1);
  assert.equal(Object.hasOwn(legacy.application, 'recognizedRequestClaimArchiveFormats'), false);
});


test('canonical evidence readers require V3 and exact native masks on each binary', async () => {
  assert.deepEqual((await parse(fixture('application'))).recognizedCanonicalChatEvidenceFormats, [1, 2]);
  assert.deepEqual((await parse(fixture('helper'), 'helper')).recognizedCanonicalChatEvidenceFormats, []);
  for (const version of [1, 2]) {
    for (const kind of ['application', 'helper']) {
      const bytes = fixture(kind, version), old = await parse(bytes, kind);
      assert.equal(Object.hasOwn(old, 'recognizedCanonicalChatEvidenceFormats'), false);
      bytes.writeBigUInt64LE(2n, 353); await assert.rejects(parse(bytes, kind));
    }
  }
  const originalReader = fixture('application'); originalReader.writeBigUInt64LE(2n, 353);
  assert.deepEqual((await parse(originalReader)).recognizedCanonicalChatEvidenceFormats, [1]);
  for (const mask of [0n, 1n, 4n, 8n, 0xffffffffffffffffn]) {
    const bytes = fixture('application'); bytes.writeBigUInt64LE(mask, 353); await assert.rejects(parse(bytes));
  }
  const helper = fixture('helper'); helper.writeBigUInt64LE(2n, 353); await assert.rejects(parse(helper, 'helper'));
  for (const version of [1, 2]) {
    const bytes = fixture('application'); bytes[274] = version; await assert.rejects(parse(bytes));
  }
});

test('memory-aware admission readers require V4 with no inference from older capability fields', async () => {
  assert.deepEqual((await parse(fixture('application'))).recognizedConversationAdmissionFormats, [1, 2]);
  assert.deepEqual((await parse(fixture('helper'), 'helper')).recognizedConversationAdmissionFormats, []);
  for (const version of [1, 2, 3]) {
    for (const kind of ['application', 'helper']) {
      const bytes = fixture(kind, version), old = await parse(bytes, kind);
      assert.equal(Object.hasOwn(old, 'recognizedConversationAdmissionFormats'), false);
      bytes.writeBigUInt64LE(2n, 361); await assert.rejects(parse(bytes, kind));
    }
    const mismatched = fixture('application'); mismatched[274] = version;
    await assert.rejects(parse(mismatched));
  }
  const one = fixture('application'); one.writeBigUInt64LE(2n, 361);
  assert.deepEqual((await parse(one)).recognizedConversationAdmissionFormats, [1]);
  for (const mask of [0n, 1n, 4n, 8n, 0xffffffffffffffffn]) {
    const bytes = fixture('application'); bytes.writeBigUInt64LE(mask, 361); await assert.rejects(parse(bytes));
  }
  const helper = fixture('helper'); helper.writeBigUInt64LE(2n, 361); await assert.rejects(parse(helper, 'helper'));
});

test('provider-current combinations require explicit V4 application reader bits', async () => {
  for (const [mask, expected] of [[6n, [1, 2]], [10n, [1, 3]], [18n, [1, 4]], [30n, [1, 2, 3, 4]]]) {
    const bytes = fixture('application'); bytes.writeBigUInt64LE(mask, 361);
    const actual = await parse(bytes);
    assert.deepEqual(actual.recognizedConversationAdmissionFormats, expected);
    assert.equal(actual.ordinaryActivationSupported, false);
    assert.ok(bytes.subarray(369, 384).every(value => value === 0));
  }
  for (const mask of [32n, 34n, 62n]) {
    const bytes = fixture('application'); bytes.writeBigUInt64LE(mask, 361); await assert.rejects(parse(bytes));
  }
  for (const mask of [10n, 18n, 30n]) {
    const bytes = fixture('helper'); bytes.writeBigUInt64LE(mask, 361); await assert.rejects(parse(bytes, 'helper'));
  }
});
