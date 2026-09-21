import { spawn } from 'node:child_process';
import { createHash, X509Certificate } from 'node:crypto';
import { constants } from 'node:fs';
import { chmod, lstat, mkdir, open, readdir, realpath, rm, writeFile } from 'node:fs/promises';
import { basename, dirname, join, resolve, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const APP = 'dev.codeswitchos.desktop';
const MAIN = 'Contents/MacOS/codeswitch-desktop';
const HELPER = 'Contents/MacOS/codeswitch-runner-sidecar';
const PROFILE_LIMIT = 2 * 1024 * 1024;
const DECODED_LIMIT = 4 * 1024 * 1024;
const BUNDLE_LIMIT = 2 * 1024 * 1024 * 1024;
const TEAM = /^[A-Z0-9]{10}$/;
const SHA1 = /^[A-F0-9]{40}$/;
const fail = message => { throw new Error(message); };
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const dictionary = value => value && typeof value === 'object' && !Array.isArray(value) && !Buffer.isBuffer(value) && !(value instanceof Date);
const strings = (value, maximum) => Array.isArray(value) && value.length > 0 && value.length <= maximum && value.every(item => typeof item === 'string' && item.length <= 256 && !/[\x00-\x1f\x7f]/.test(item));

export function parseArguments(args) {
  const result = {};
  for (let i = 0; i < args.length; i++) {
    const key = args[i];
    if (!['--app', '--profile', '--identity', '--output'].includes(key) || result[key.slice(2)] !== undefined || !args[i + 1] || args[i + 1].startsWith('--')) fail('Use --app, --profile, --output and optional --identity once each.');
    result[key.slice(2)] = args[++i];
  }
  if (!result.app || !result.profile || !result.output) fail('Required: --app <CodeSwitchOS.app> --profile <macOS.provisionprofile> --output <new CodeSwitchOS.app>.');
  if (result.identity && !SHA1.test(result.identity.toUpperCase())) fail('--identity must be an exact 40-character signing-certificate SHA-1, not a name or ad-hoc identity.');
  return result;
}

/** Bounded XML plist reader. No DTD/entity resolution or external resource access. */
export function parsePlist(bytes) {
  if (!Buffer.isBuffer(bytes) || bytes.length > DECODED_LIMIT) fail('Property list exceeds its byte bound.');
  let text;
  try { text = new TextDecoder('utf-8', { fatal: true }).decode(bytes); } catch { fail('Property list must be UTF-8 XML.'); }
  text = text.replace(/^\s*<\?xml version="1\.0" encoding="UTF-8"\?>/, '').replace(/^\s*<!DOCTYPE plist PUBLIC "-\/\/Apple\/\/DTD PLIST 1\.0\/\/EN" "http:\/\/www\.apple\.com\/DTDs\/PropertyList-1\.0\.dtd">/, '');
  let offset = 0, nodes = 0;
  function space() { while (/\s/.test(text[offset] ?? '') && offset < text.length) offset++; }
  function take(value) { space(); if (!text.startsWith(value, offset)) fail('Unsupported or malformed property list.'); offset += value.length; }
  function scalar(tag) {
    space(); if (text.startsWith(`<${tag}/>`, offset)) { offset += tag.length + 3; return ''; }
    take(`<${tag}>`); const end = text.indexOf(`</${tag}>`, offset);
    if (end < 0) fail('Unterminated property list value.');
    let value = text.slice(offset, end); offset = end + tag.length + 3;
    if (value.includes('<') || /&(?!amp;|lt;|gt;|quot;|apos;|#\d+;|#x[0-9A-Fa-f]+;)/.test(value)) fail('Unsupported property list entity.');
    value = value.replace(/&([^;]+);/g, (_, entity) => {
      const named = { amp: '&', lt: '<', gt: '>', quot: '"', apos: "'" };
      if (named[entity]) return named[entity];
      const code = entity.startsWith('#x') ? Number.parseInt(entity.slice(2), 16) : Number(entity.slice(1));
      if (!Number.isInteger(code) || code === 0 || code > 0x10ffff || code >= 0xd800 && code <= 0xdfff) fail('Invalid XML character.');
      return String.fromCodePoint(code);
    });
    return value;
  }
  function value(depth = 0) {
    if (++nodes > 8192 || depth > 32) fail('Property list nesting/count limit exceeded.');
    space();
    if (text.startsWith('<dict/>', offset)) { take('<dict/>'); return Object.create(null); }
    if (text.startsWith('<dict>', offset)) {
      take('<dict>'); const result = Object.create(null);
      for (;;) { space(); if (text.startsWith('</dict>', offset)) break;
        const key = scalar('key'); if (!key || key.length > 256 || Object.hasOwn(result, key)) fail('Duplicate/invalid property list key.');
        result[key] = value(depth + 1);
      }
      take('</dict>'); return result;
    }
    if (text.startsWith('<array/>', offset)) { take('<array/>'); return []; }
    if (text.startsWith('<array>', offset)) {
      take('<array>'); const result = [];
      for (;;) { space(); if (text.startsWith('</array>', offset)) break; result.push(value(depth + 1)); }
      take('</array>'); return result;
    }
    for (const bool of ['true', 'false']) if (text.startsWith(`<${bool}/>`, offset)) { take(`<${bool}/>`); return bool === 'true'; }
    if (text.startsWith('<string', offset)) return scalar('string');
    if (text.startsWith('<integer>', offset)) { const raw = scalar('integer'); if (!/^-?\d+$/.test(raw) || !Number.isSafeInteger(Number(raw))) fail('Invalid plist integer.'); return Number(raw); }
    if (text.startsWith('<date>', offset)) { const raw = scalar('date'); if (!/^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/.test(raw) || !Number.isFinite(Date.parse(raw))) fail('Invalid plist date.'); return new Date(raw); }
    if (text.startsWith('<data', offset)) { const raw = scalar('data').replace(/\s/g, ''); if (!/^(?:[A-Za-z0-9+/]{4})*(?:[A-Za-z0-9+/]{2}==|[A-Za-z0-9+/]{3}=)?$/.test(raw)) fail('Invalid plist data.'); return Buffer.from(raw, 'base64'); }
    fail('Unsupported property list value.');
  }
  take('<plist version="1.0">'); const result = value(); take('</plist>'); space(); if (offset !== text.length || !dictionary(result)) fail('Property list must contain one dictionary.'); return result;
}

export function parseIdentities(bytes) {
  const text = bytes.toString('utf8');
  const found = [...text.matchAll(/^\s*\d+\) ([A-Fa-f0-9]{40}) "(Apple Development: [^"\r\n]+)"\s*$/gm)].map(match => ({ fingerprint: match[1].toUpperCase(), label: match[2] }));
  return [...new Map(found.map(identity => [identity.fingerprint, identity])).values()];
}
function certificateMetadata(bytes) {
  if (!Buffer.isBuffer(bytes) || bytes.length < 1 || bytes.length > 16384) fail('Profile certificate exceeds its bound.');
  const cert = new X509Certificate(bytes);
  const units = cert.subject.split('\n').filter(line => line.startsWith('OU=')).map(line => line.slice(3));
  if (units.length !== 1) fail('Signing certificate must have one team identifier.');
  return { fingerprint: cert.fingerprint.replaceAll(':', '').toUpperCase(), team: units[0], validFrom: Date.parse(cert.validFrom), validTo: Date.parse(cert.validTo) };
}
export function validateProfile(profile, { identities, device, identity, now = Date.now(), certificateInfo = certificateMetadata }) {
  if (!dictionary(profile) || !same(profile.Platform, ['OSX'])) fail('A macOS-only (OSX) provisioning profile is required.');
  if (!(profile.CreationDate instanceof Date) || !(profile.ExpirationDate instanceof Date) || !Number.isFinite(profile.CreationDate.getTime()) || !Number.isFinite(profile.ExpirationDate.getTime()) || profile.CreationDate.getTime() > now || profile.ExpirationDate.getTime() <= now) fail('The provisioning profile is not currently valid.');
  if (!strings(profile.TeamIdentifier, 1) || !TEAM.test(profile.TeamIdentifier[0]) || !strings(profile.ApplicationIdentifierPrefix, 1) || !TEAM.test(profile.ApplicationIdentifierPrefix[0])) fail('Profile team/application prefix is missing or ambiguous.');
  const team = profile.TeamIdentifier[0], applicationIdentifier = `${profile.ApplicationIdentifierPrefix[0]}.${APP}`;
  if (!dictionary(profile.Entitlements) || profile.Entitlements['com.apple.application-identifier'] !== applicationIdentifier || profile.Entitlements['com.apple.developer.team-identifier'] !== team) fail('The profile must authorize this exact macOS application and team.');
  const groups = profile.Entitlements['keychain-access-groups'];
  if (!strings(groups, 32) || !groups.some(group => group === applicationIdentifier || group === `${profile.ApplicationIdentifierPrefix[0]}.*`)) fail('The profile does not allow the private application Keychain group.');
  if (!device || typeof device !== 'string' || device.length > 128 || profile.ProvisionsAllDevices === true || !strings(profile.ProvisionedDevices, 512) || !profile.ProvisionedDevices.some(item => item.toUpperCase() === device.toUpperCase())) fail('The development profile must include this Mac provisioning device identifier.');
  if (!Array.isArray(profile.DeveloperCertificates) || profile.DeveloperCertificates.length < 1 || profile.DeveloperCertificates.length > 16) fail('Profile signing certificates are missing or exceed the bound.');
  const allowed = profile.DeveloperCertificates.map(certificateInfo).filter(cert => cert.team === team && cert.validFrom <= now && cert.validTo > now);
  const choices = identities.filter(local => allowed.some(cert => cert.fingerprint === local.fingerprint));
  const selected = identity ? choices.filter(local => local.fingerprint === identity.toUpperCase()) : choices;
  if (selected.length !== 1) fail('Select one valid profile-authorized Apple Development identity using --identity <certificate SHA-1>.');
  return { identity: selected[0], team, applicationIdentifier, entitlements: { 'com.apple.application-identifier': applicationIdentifier, 'com.apple.developer.team-identifier': team, 'keychain-access-groups': [applicationIdentifier] } };
}

/** Direct argv, bounded output/runtime, terminal close awaited even after cancellation. */
export function runCommand(program, args, { input, signal, timeoutMs = 30000, outputLimit = DECODED_LIMIT } = {}) {
  return new Promise((accept, reject) => {
    if (signal?.aborted) { reject(new Error('Signing operation interrupted.')); return; }
    const environment = { PATH: '/usr/bin:/bin:/usr/sbin:/sbin', LANG: 'C', LC_ALL: 'C' };
    for (const key of ['HOME', 'USER', 'LOGNAME', 'TMPDIR']) if (process.env[key]) environment[key] = process.env[key];
    const child = spawn(program, args, { shell: false, stdio: ['pipe', 'pipe', 'pipe'], env: environment });
    const out = [], err = []; let total = 0, failed = false, escalation;
    const stop = () => { if (failed) return; failed = true; child.kill('SIGTERM'); escalation = setTimeout(() => child.kill('SIGKILL'), 1000); };
    const timer = setTimeout(stop, timeoutMs); signal?.addEventListener('abort', stop, { once: true });
    const collect = list => chunk => { total += chunk.length; if (total > outputLimit) stop(); else list.push(chunk); };
    child.stdout.on('data', collect(out)); child.stderr.on('data', collect(err));
    child.stdin.on('error', error => { if (error.code !== 'EPIPE') stop(); });
    child.once('error', () => { failed = true; });
    child.once('close', code => { clearTimeout(timer); clearTimeout(escalation); signal?.removeEventListener('abort', stop);
      if (failed || code !== 0 || signal?.aborted) reject(new Error('A signing command failed, was interrupted, or exceeded its bound. No verified output was produced.'));
      else accept({ stdout: Buffer.concat(out), stderr: Buffer.concat(err) });
    });
    child.stdin.end(input);
  });
}
function xml(value) { return value.replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;'); }
function entitlementPlist(values) { return Buffer.from(`<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict>${Object.entries(values).map(([key, value]) => `<key>${xml(key)}</key>${Array.isArray(value) ? `<array>${value.map(item => `<string>${xml(item)}</string>`).join('')}</array>` : `<string>${xml(value)}</string>`}`).join('')}</dict></plist>\n`); }
function stamp(stat) { return [stat.dev, stat.ino, stat.mode, stat.nlink, stat.size, stat.mtimeNs, stat.ctimeNs].map(String).join(':'); }
async function canonical(path, directory) {
  const full = resolve(path), stat = await lstat(full);
  if (stat.isSymbolicLink() || (directory ? !stat.isDirectory() : !stat.isFile())) fail('Paths must name existing directories/regular files, not symbolic links.');
  // Resolve common ancestor aliases such as /tmp once, before scope comparisons.
  return realpath(full);
}
async function readBounded(path, limit) {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW);
  try {
    const before = await file.stat({ bigint: true }); if (!before.isFile() || before.nlink !== 1n || before.size > BigInt(limit)) fail('Input file type, link count or size is unsupported.');
    const result = Buffer.alloc(Number(before.size)); let offset = 0;
    while (offset < result.length) { const { bytesRead } = await file.read(result, offset, result.length - offset, offset); if (!bytesRead) fail('Input changed while reading.'); offset += bytesRead; }
    if (stamp(before) !== stamp(await file.stat({ bigint: true }))) fail('Input changed while reading.'); return result;
  } finally { await file.close(); }
}
const allowedFiles = new Set(['Contents/Info.plist', MAIN, HELPER, 'Contents/Resources/icon.icns', 'Contents/_CodeSignature/CodeResources', 'Contents/embedded.provisionprofile']);
const allowedDirectories = new Set(['Contents', 'Contents/MacOS', 'Contents/Resources', 'Contents/_CodeSignature']);
async function inventory(root) {
  const files = []; let bytes = 0;
  async function visit(relative = '') {
    const names = await readdir(join(root, relative)); if (names.length > 16) fail('Unsupported bundle layout.');
    for (const name of names.sort()) {
      const path = relative ? `${relative}/${name}` : name; const stat = await lstat(join(root, path), { bigint: true });
      if (stat.isDirectory() && allowedDirectories.has(path)) await visit(path);
      else if (stat.isFile() && stat.nlink === 1n && allowedFiles.has(path)) {
        bytes += Number(stat.size); if (!Number.isSafeInteger(bytes) || bytes > BUNDLE_LIMIT) fail('Bundle exceeds the 2 GiB copy bound.');
        if ([MAIN, HELPER].includes(path) && !(stat.mode & 0o111n)) fail('Bundle executable mode is missing.');
        files.push({ path, stamp: stamp(stat), size: Number(stat.size), mode: Number(stat.mode & 0o777n) });
      } else fail('Unsupported bundle entry, symlink, hardlink or nested code.');
    }
  }
  await visit(); if (![MAIN, HELPER, 'Contents/Info.plist', 'Contents/Resources/icon.icns'].every(path => files.some(file => file.path === path))) fail('The fixed CodeSwitchOS bundle layout is incomplete.'); return files;
}
async function copyBundle(source, destination, files, check) {
  await mkdir(destination, { mode: 0o700 }); // exclusive, never overwrite an existing path
  for (const directory of ['Contents', 'Contents/MacOS', 'Contents/Resources']) await mkdir(join(destination, directory), { mode: 0o755 });
  for (const item of files) {
    if (item.path.startsWith('Contents/_CodeSignature/') || item.path === 'Contents/embedded.provisionprofile') continue;
    check(); const input = await open(join(source, item.path), constants.O_RDONLY | constants.O_NOFOLLOW);
    try {
      if (stamp(await input.stat({ bigint: true })) !== item.stamp) fail('Source bundle changed before copy.');
      const output = await open(join(destination, item.path), 'wx', item.mode);
      try {
        const buffer = Buffer.alloc(1024 * 1024); let offset = 0;
        while (offset < item.size) {
          check(); const { bytesRead } = await input.read(buffer, 0, Math.min(buffer.length, item.size - offset), offset); if (!bytesRead) fail('Source bundle changed during copy.');
          let written = 0; while (written < bytesRead) { const result = await output.write(buffer, written, bytesRead - written, offset + written); if (!result.bytesWritten) fail('Output copy made no progress.'); written += result.bytesWritten; } offset += bytesRead;
        }
      } finally { await output.close(); }
      if (stamp(await input.stat({ bigint: true })) !== item.stamp) fail('Source bundle changed during copy.');
    } finally { await input.close(); }
  }
  if (!same(files, await inventory(source))) fail('Source bundle changed during copy.');
}

/** Explicit local signing only. Injected runner/certificate parser are for synthetic tests. */
export async function signDevelopment(options, { run = runCommand, certificateInfo, platform = process.platform, now = Date.now, signal, onResolved = () => {} } = {}) {
  if (platform !== 'darwin') fail('This opt-in signing command requires macOS.');
  const deadline = Date.now() + 5 * 60 * 1000;
  const check = () => { if (signal?.aborted || Date.now() >= deadline) fail('Signing operation interrupted or expired; any output remains unverified.'); };
  const command = async (program, args, input, timeoutMs = 30000) => { check(); const result = await run(program, args, { input, signal, timeoutMs: Math.min(timeoutMs, deadline - Date.now()), outputLimit: DECODED_LIMIT }); check(); return result; };
  const plist = async bytes => parsePlist((await command('/usr/bin/plutil', ['-convert', 'xml1', '-o', '-', '--', '-'], bytes)).stdout);
  const app = await canonical(options.app, true), profilePath = await canonical(options.profile, false), outputParent = await canonical(dirname(resolve(options.output)), true), output = join(outputParent, basename(options.output));
  if (basename(app) !== 'CodeSwitchOS.app' || basename(output) !== 'CodeSwitchOS.app' || output === app || output.startsWith(`${app}${sep}`) || app.startsWith(`${output}${sep}`)) fail('Use separate CodeSwitchOS.app input/output paths outside one another.');
  try { await lstat(output); fail('Output already exists; choose a fresh output path.'); } catch (error) { if (error.code !== 'ENOENT') throw error; }
  const files = await inventory(app);
  const info = await plist(await readBounded(join(app, 'Contents/Info.plist'), 65536));
  if (info.CFBundleIdentifier !== APP || info.CFBundleExecutable !== 'codeswitch-desktop' || info.CFBundlePackageType !== 'APPL') fail('This command signs only the fixed CodeSwitchOS application.');
  for (const path of [MAIN, HELPER]) if ((await command('/usr/bin/lipo', ['-archs', join(app, path)])).stdout.toString().trim() !== 'arm64') fail('Both bundle executables must be exactly arm64.');
  const originalHelperEntitlements = (await command('/usr/bin/codesign', ['--display', '--entitlements', '-', '--xml', join(app, HELPER)])).stdout;
  if (originalHelperEntitlements.length && Object.keys(await plist(originalHelperEntitlements)).length) fail('The input sidecar must be entitlement-free.');
  const profileBytes = await readBounded(profilePath, PROFILE_LIMIT);
  const profile = await plist((await command('/usr/bin/security', ['cms', '-D'], profileBytes)).stdout);
  const identities = parseIdentities((await command('/usr/bin/security', ['find-identity', '-v', '-p', 'codesigning'])).stdout);
  let hardware;
  try { hardware = JSON.parse((await command('/usr/sbin/system_profiler', ['SPHardwareDataType', '-json'])).stdout); } catch { fail('Could not read this Mac provisioning identifier.'); }
  if (!Array.isArray(hardware.SPHardwareDataType) || hardware.SPHardwareDataType.length !== 1) fail('Mac provisioning identity is ambiguous.');
  const selected = validateProfile(profile, { identities, device: hardware.SPHardwareDataType[0].provisioning_UDID, identity: options.identity, now: now(), certificateInfo });
  onResolved({ identity: selected.identity, team: selected.team, applicationIdentifier: selected.applicationIdentifier, profileSha256: digest(profileBytes) }); check();
  await copyBundle(app, output, files, check);
  await writeFile(join(output, 'Contents/embedded.provisionprofile'), profileBytes, { flag: 'wx', mode: 0o600 });
  // Entitlements live outside the bundle and contain only this app's private group.
  const entitlementPath = join(outputParent, `.codeswitch-entitlements-${process.pid}-${Date.now()}.plist`);
  await writeFile(entitlementPath, entitlementPlist(selected.entitlements), { flag: 'wx', mode: 0o600 });
  try {
    await chmod(output, 0o755);
    const flags = ['--force', '--sign', selected.identity.fingerprint, '--options', 'runtime', '--timestamp=none'];
    await command('/usr/bin/codesign', [...flags, join(output, HELPER)], undefined, 60000);
    await command('/usr/bin/codesign', ['--verify', '--strict', '-R', `=certificate leaf = H"${selected.identity.fingerprint}"`, join(output, HELPER)]);
    const helperEntitlements = (await command('/usr/bin/codesign', ['--display', '--entitlements', '-', '--xml', join(output, HELPER)])).stdout;
    if (helperEntitlements.length && Object.keys(await plist(helperEntitlements)).length) fail('Signed sidecar unexpectedly has entitlements.');
    await command('/usr/bin/codesign', [...flags, '--entitlements', entitlementPath, output], undefined, 60000);
    await command('/usr/bin/codesign', ['--verify', '--deep', '--strict', '-R', `=identifier "${APP}" and certificate leaf = H"${selected.identity.fingerprint}"`, output]);
    const actual = await plist((await command('/usr/bin/codesign', ['--display', '--entitlements', '-', '--xml', output])).stdout);
    if (Object.keys(actual).length !== 3 || Object.keys(selected.entitlements).some(key => !same(actual[key], selected.entitlements[key]))) fail('Signed main app entitlements do not exactly match the private allowlist.');
    if (!profileBytes.equals(await readBounded(join(output, 'Contents/embedded.provisionprofile'), PROFILE_LIMIT))) fail('Embedded provisioning profile changed.');
    check();
    return { output, profileSha256: digest(profileBytes), signatureVerified: true, profileTrustVerified: false, keychainAcceptanceObserved: false, executionAvailable: false };
  } finally { await rm(entitlementPath, { force: true }); }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const controller = new AbortController(); const stop = () => controller.abort();
  process.on('SIGINT', stop); process.on('SIGTERM', stop);
  try {
    const result = await signDevelopment(parseArguments(process.argv.slice(2)), { signal: controller.signal, onResolved: selected => {
      process.stdout.write(`Selected local identity: ${selected.identity.label} (${selected.identity.fingerprint})\nTeam: ${selected.team}\nPrivate app group: ${selected.applicationIdentifier}\n`);
    } });
    process.stdout.write(`Verified local development signature: ${result.output}\nProfile trust and OS/Keychain acceptance remain unverified. No app was launched.\n`);
  } catch (error) { process.stderr.write(`${error.message}\nAny newly created output bundle is unverified; the input bundle was not signed.\n`); process.exitCode = 1; }
  finally { process.off('SIGINT', stop); process.off('SIGTERM', stop); }
}
