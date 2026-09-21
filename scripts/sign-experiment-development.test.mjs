import test from 'node:test';
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, writeFile, readFile, readdir, rm, symlink, stat } from 'node:fs/promises';
import { realpathSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parseArguments, parsePlist, parseIdentities, validateProfile, signDevelopment, runCommand } from './sign-experiment-development.mjs';

const fingerprint = 'A'.repeat(40), other = 'B'.repeat(40), team = 'TEAM000001', prefix = 'PREFIX0001';
const group = `${prefix}.dev.codeswitchos.desktop`, device = '00000000-0000-0000-0000-000000000001';
const now = Date.parse('2026-09-16T12:00:00Z');
const identities = [{ fingerprint, label: 'Apple Development: Synthetic Test' }];
const certificateInfo = () => ({ fingerprint, team, validFrom: now - 1000, validTo: now + 1000 });
function profile() { return {
  Platform: ['OSX'], CreationDate: new Date(now - 1000), ExpirationDate: new Date(now + 1000),
  TeamIdentifier: [team], ApplicationIdentifierPrefix: [prefix], ProvisionedDevices: [device],
  Entitlements: { 'com.apple.application-identifier': group, 'com.apple.developer.team-identifier': team, 'keychain-access-groups': [`${prefix}.*`], 'get-task-allow': true },
  DeveloperCertificates: [Buffer.from('synthetic public certificate')],
}; }
function validate(value, extra = {}) { return validateProfile(value, { identities, device, now, certificateInfo, ...extra }); }
function encode(value) {
  const escape = text => text.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');
  if (typeof value === 'string') return `<string>${escape(value)}</string>`;
  if (typeof value === 'boolean') return `<${value}/>`;
  if (Buffer.isBuffer(value)) return `<data>${value.toString('base64')}</data>`;
  if (value instanceof Date) return `<date>${value.toISOString().replace('.000Z', 'Z')}</date>`;
  if (Array.isArray(value)) return `<array>${value.map(encode).join('')}</array>`;
  return `<dict>${Object.entries(value).map(([key, child]) => `<key>${escape(key)}</key>${encode(child)}`).join('')}</dict>`;
}
const plist = value => Buffer.from(`<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0">${encode(value)}</plist>\n`);
const info = { CFBundleIdentifier: 'dev.codeswitchos.desktop', CFBundleExecutable: 'codeswitch-desktop', CFBundlePackageType: 'APPL' };
const result = stdout => ({ stdout: Buffer.isBuffer(stdout) ? stdout : Buffer.from(stdout), stderr: Buffer.alloc(0) });

async function fixture(t) {
  const root = await mkdtemp(join(realpathSync(tmpdir()), 'codeswitch-signing-test-'));
  t.after(() => rm(root, { recursive: true, force: true }));
  const app = join(root, 'input', 'CodeSwitchOS.app'), output = join(root, 'output', 'CodeSwitchOS.app'), profilePath = join(root, 'local.provisionprofile');
  await mkdir(join(app, 'Contents', 'MacOS'), { recursive: true }); await mkdir(join(app, 'Contents', 'Resources'));
  await mkdir(join(root, 'output')); await writeFile(join(app, 'Contents/Info.plist'), plist(info));
  for (const name of ['codeswitch-desktop', 'codeswitch-runner-sidecar']) await writeFile(join(app, 'Contents/MacOS', name), Buffer.from(`synthetic ${name}`), { mode: 0o755 });
  await writeFile(join(app, 'Contents/Resources/icon.icns'), 'synthetic icon'); await writeFile(profilePath, 'synthetic CMS');
  const calls = []; let entitlements; let currentProfile = profile();
  const run = async (program, args, options) => {
    calls.push({ program, args: [...args], options });
    if (program === '/usr/bin/plutil') return result(options.input);
    if (program === '/usr/bin/lipo') return result('arm64\n');
    if (program === '/usr/bin/security' && args[0] === 'cms') { assert.equal(options.input.toString(), 'synthetic CMS'); return result(plist(currentProfile)); }
    if (program === '/usr/bin/security' && args[0] === 'find-identity') return result(`  1) ${fingerprint} "Apple Development: Synthetic Test"\n     1 valid identities found\n`);
    if (program === '/usr/sbin/system_profiler') return result(JSON.stringify({ SPHardwareDataType: [{ provisioning_UDID: device, platform_UUID: 'different-hardware-uuid' }] }));
    if (program === '/usr/bin/codesign') {
      if (args[0] === '--force' && args.includes('--entitlements')) entitlements = await readFile(args[args.indexOf('--entitlements') + 1]);
      if (args[0] === '--display') return result(args.at(-1).endsWith('codeswitch-runner-sidecar') ? '' : entitlements);
      return result('');
    }
    throw new Error('Unexpected synthetic command');
  };
  return { root, app, output, profilePath, calls, run, setProfile: value => { currentProfile = value; }, options: { app, output, profile: profilePath }, deps: { run, platform: 'darwin', now: () => now, certificateInfo } };
}

test('CLI requires explicit paths, supports optional exact fingerprint, rejects duplicate/unknown/ad-hoc identities', () => {
  assert.deepEqual(parseArguments(['--app', '/a', '--profile', '/p', '--output', '/o']), { app: '/a', profile: '/p', output: '/o' });
  assert.equal(parseArguments(['--app', '/a', '--profile', '/p', '--output', '/o', '--identity', fingerprint]).identity, fingerprint);
  for (const args of [[], ['--app', '/a', '--app', '/b'], ['--foo', 'x'], ['--app', '/a', '--profile', '/p', '--output', '/o', '--identity', '-']]) assert.throws(() => parseArguments(args));
});

test('bounded plist parser preserves date/data/entities and rejects duplicate keys, external entities, depth and bytes', () => {
  const original = profile(); original.Name = '<synthetic & profile>'; const decoded = parsePlist(plist(original));
  assert.equal(decoded.Name, original.Name); assert.deepEqual(decoded.DeveloperCertificates, original.DeveloperCertificates); assert.deepEqual(decoded.ExpirationDate, original.ExpirationDate);
  for (const content of [
    '<dict><key>x</key><true/><key>x</key><false/></dict>',
    '<dict><key>x</key><string>&external;</string></dict>',
    '<dict><key>x</key><real>NaN</real></dict>',
    `<dict><key>x</key>${'<array>'.repeat(34)}${'</array>'.repeat(34)}</dict>`,
  ]) assert.throws(() => parsePlist(Buffer.from(`<plist version="1.0">${content}</plist>`)));
  assert.throws(() => parsePlist(Buffer.alloc(4 * 1024 * 1024 + 1)));
  assert.throws(() => parsePlist(Buffer.from('<!DOCTYPE plist [<!ENTITY external SYSTEM "file:///private">]><plist version="1.0"><dict/></plist>')));
});

test('valid profile derives app prefix separately from team and includes only exact three main entitlements', () => {
  const selected = validate(profile()); assert.equal(selected.team, team); assert.equal(selected.applicationIdentifier, group);
  assert.deepEqual(selected.entitlements, { 'com.apple.application-identifier': group, 'com.apple.developer.team-identifier': team, 'keychain-access-groups': [group] });
  assert.equal(Object.hasOwn(selected.entitlements, 'get-task-allow'), false);
});

test('profile metadata rejects wrong platform, app, team, group, dates and unregistered device', () => {
  const cases = [p => { p.Platform = ['iOS', 'xrOS']; }, p => { p.Platform = ['OSX', 'iOS']; }, p => { p.ExpirationDate = new Date(now); }, p => { p.CreationDate = new Date(now + 1); }, p => { p.Entitlements['com.apple.application-identifier'] = `${prefix}.*`; }, p => { p.Entitlements['com.apple.developer.team-identifier'] = 'WRONG00001'; }, p => { p.Entitlements['keychain-access-groups'] = ['OTHER00001.*']; }, p => { p.ProvisionedDevices = ['another-device']; }, p => { p.ProvisionsAllDevices = true; }, p => { p.ApplicationIdentifierPrefix = [prefix, team]; }, p => { p.TeamIdentifier = ['too short']; }];
  for (const change of cases) { const value = profile(); change(value); assert.throws(() => validate(value)); }
});

test('identity selection requires exact valid local Apple Development profile certificate and fails ambiguous choices', () => {
  assert.deepEqual(parseIdentities(Buffer.from(`1) ${fingerprint} "Apple Development: Synthetic"\n2) ${other} "Developer ID Application: Other"\n3) ${other} "Apple Development: Revoked" (CSSMERR_TP_CERT_REVOKED)\n`)), [{ fingerprint, label: 'Apple Development: Synthetic' }]);
  assert.throws(() => validate(profile(), { identities: [] }));
  assert.throws(() => validate(profile(), { identity: other }));
  assert.throws(() => validate(profile(), { certificateInfo: () => ({ fingerprint, team: 'WRONG00001', validFrom: now - 1, validTo: now + 1 }) }));
  assert.throws(() => validate(profile(), { certificateInfo: () => ({ fingerprint, team, validFrom: now - 1, validTo: now }) }));
  const p = profile(); p.DeveloperCertificates.push(Buffer.from('second synthetic certificate'));
  const extra = { identities: [...identities, { fingerprint: other, label: 'Apple Development: Second' }], certificateInfo: bytes => ({ fingerprint: bytes.toString().startsWith('second') ? other : fingerprint, team, validFrom: now - 1, validTo: now + 1 }) };
  assert.throws(() => validate(p, extra)); assert.equal(validate(p, { ...extra, identity: other }).identity.fingerprint, other);
});

test('complete synthetic flow copies exact input, embeds exact profile, signs helper first with no entitlements and verifies main exactly', async t => {
  const f = await fixture(t); const original = await readFile(join(f.app, 'Contents/MacOS/codeswitch-desktop')); let resolved;
  const output = await signDevelopment(f.options, { ...f.deps, onResolved: value => { resolved = value; } });
  assert.equal(resolved.identity.fingerprint, fingerprint); assert.equal(output.signatureVerified, true);
  assert.equal(output.keychainAcceptanceObserved, false); assert.equal(output.profileTrustVerified, false); assert.equal(output.executionAvailable, false);
  assert.deepEqual(await readFile(join(f.app, 'Contents/MacOS/codeswitch-desktop')), original);
  assert.deepEqual(await readFile(join(f.output, 'Contents/MacOS/codeswitch-desktop')), original);
  assert.equal((await readFile(join(f.output, 'Contents/embedded.provisionprofile'))).toString(), 'synthetic CMS');
  const signs = f.calls.filter(call => call.program === '/usr/bin/codesign' && call.args[0] === '--force');
  assert.equal(signs.length, 2); assert.equal(signs[0].args.at(-1), join(f.output, 'Contents/MacOS/codeswitch-runner-sidecar'));
  assert.equal(signs[0].args.includes('--entitlements'), false); assert.equal(signs[1].args.includes('--entitlements'), true);
  assert.ok(signs.every(call => !call.args.includes('--deep') && !call.args.some(arg => arg.startsWith('--preserve-metadata'))));
  const checks = f.calls.filter(call => call.args[0] === '--verify'); assert.equal(checks.length, 2); assert.ok(checks[1].args.includes('--deep'));
  assert.ok(checks.every(call => call.args.includes('--strict') && call.args.some(arg => arg.includes(fingerprint))));
  assert.deepEqual(await readdir(join(f.root, 'output')), ['CodeSwitchOS.app']);
});

test('foreign profile fails before output creation or any signing', async t => {
  const f = await fixture(t), p = profile(); p.Platform = ['iOS']; f.setProfile(p);
  await assert.rejects(signDevelopment(f.options, f.deps), /macOS-only/);
  assert.equal(f.calls.some(call => call.args[0] === '--force'), false); await assert.rejects(stat(f.output), { code: 'ENOENT' });
});

test('separate fresh output and fixed app layout reject overwrite, input alias, nested code and symlinks', async t => {
  const f = await fixture(t);
  await assert.rejects(signDevelopment({ ...f.options, output: f.app }, f.deps), /separate/);
  await mkdir(f.output); await assert.rejects(signDevelopment(f.options, f.deps), /already exists/); await rm(f.output, { recursive: true });
  await writeFile(join(f.app, 'Contents/MacOS/other-helper'), 'other'); await assert.rejects(signDevelopment(f.options, f.deps), /Unsupported bundle/); await rm(join(f.app, 'Contents/MacOS/other-helper'));
  await symlink('/outside', join(f.app, 'Contents/Resources/link')); await assert.rejects(signDevelopment(f.options, f.deps), /Unsupported bundle/);
  assert.equal(f.calls.some(call => call.args[0] === '--force'), false);
});

test('oversized profile is rejected without allocation/signing', async t => {
  const f = await fixture(t); const file = await import('node:fs/promises').then(fs => fs.open(f.profilePath, 'w')); await file.truncate(2 * 1024 * 1024 + 1); await file.close();
  await assert.rejects(signDevelopment(f.options, f.deps), /size is unsupported/); assert.equal(f.calls.some(call => call.args[0] === '--force'), false);
});

test('unexpected original helper entitlements fail before copy', async t => {
  const f = await fixture(t); const run = async (program, args, options) => args[0] === '--display' ? result(plist({ 'keychain-access-groups': [group] })) : f.run(program, args, options);
  await assert.rejects(signDevelopment(f.options, { ...f.deps, run }), /entitlement-free/); await assert.rejects(stat(f.output), { code: 'ENOENT' });
});

test('post-sign extra main entitlement is rejected and retained output is never reported verified', async t => {
  const f = await fixture(t); const run = async (program, args, options) => {
    if (args[0] === '--display' && args.at(-1) === f.output) return result(plist({ ...validate(profile()).entitlements, 'com.apple.security.get-task-allow': true }));
    return f.run(program, args, options);
  };
  await assert.rejects(signDevelopment(f.options, { ...f.deps, run }), /exactly match/);
  assert.ok((await stat(f.output)).isDirectory()); assert.deepEqual(await readdir(join(f.root, 'output')), ['CodeSwitchOS.app']);
});

test('unexpected signed helper entitlements prevent main signing', async t => {
  const f = await fixture(t); const run = async (program, args, options) => args[0] === '--display' && args.at(-1).startsWith(f.output) ? result(plist({ unexpected: true })) : f.run(program, args, options);
  await assert.rejects(signDevelopment(f.options, { ...f.deps, run }), /unexpectedly has entitlements/);
  assert.equal(f.calls.filter(call => call.args[0] === '--force').length, 1);
});

test('source drift at resolved identity checkpoint rejects copy without signing', async t => {
  const f = await fixture(t); let mutate;
  // The metadata callback is synchronous; create a deterministic same-thread source mutation.
  const fs = await import('node:fs'); mutate = () => fs.appendFileSync(join(f.app, 'Contents/MacOS/codeswitch-desktop'), 'drift');
  await assert.rejects(signDevelopment(f.options, { ...f.deps, onResolved: mutate }), /changed before copy/);
  assert.equal(f.calls.some(call => call.args[0] === '--force'), false);
});

test('cancelled flow never signs; failure after helper signature keeps output and never signs main', async t => {
  const f = await fixture(t); const controller = new AbortController(); controller.abort();
  await assert.rejects(signDevelopment(f.options, { ...f.deps, signal: controller.signal }), /interrupted/); assert.equal(f.calls.length, 0);
  const run = async (program, args, options) => { if (args[0] === '--verify') throw new Error('synthetic verify failure'); return f.run(program, args, options); };
  await assert.rejects(signDevelopment(f.options, { ...f.deps, run }), /synthetic verify failure/);
  assert.equal(f.calls.filter(call => call.args[0] === '--force').length, 1); assert.ok((await stat(f.output)).isDirectory());
  assert.deepEqual(await readdir(join(f.root, 'output')), ['CodeSwitchOS.app']);
});

test('bounded command runner uses synthetic Node children for output, timeout and cancellation limits', async () => {
  const okay = await runCommand(process.execPath, ['-e', 'process.stdout.write("ok")']); assert.equal(okay.stdout.toString(), 'ok');
  await assert.rejects(runCommand(process.execPath, ['-e', 'process.stdout.write("x".repeat(2048))'], { outputLimit: 128 }), /exceeded its bound/);
  await assert.rejects(runCommand(process.execPath, ['-e', 'setInterval(()=>{},1000)'], { timeoutMs: 30 }), /exceeded its bound/);
  const controller = new AbortController(); const child = runCommand(process.execPath, ['-e', 'setInterval(()=>{},1000)'], { signal: controller.signal }); controller.abort(); await assert.rejects(child, /interrupted/);
});
