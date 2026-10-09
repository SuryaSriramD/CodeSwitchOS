// Pre-sign passive release identity. No tool invocation, signing, installed app
// discovery, Store access, rollout allocation or release publication occurs.
import { constants } from 'node:fs';
import { open, lstat, mkdir, rename, rm } from 'node:fs/promises';
import { dirname, isAbsolute, join } from 'node:path';
import { randomUUID } from 'node:crypto';
import { readCapabilities } from './release-compatibility.mjs';
const MAX = 4096;
const fail = () => new Error('Release identity is unprovisioned or does not match the exact built application and helper.');
const keys = (value, names) => value && typeof value === 'object' && !Array.isArray(value) && Object.keys(value).length === names.length && names.every(n => Object.hasOwn(value, n));
const version = v => keys(v, ['major', 'minor', 'patch']) && Object.values(v).every(n => Number.isInteger(n) && n >= 0 && n <= 0xffffffff);
const sameVersion = (a, b) => version(a) && version(b) && ['major', 'minor', 'patch'].every(n => a[n] === b[n]);
const uuid = v => typeof v === 'string' && /^[0-9a-f]{32}$/.test(v) && !/^0+$/.test(v);
export const identityResourcePath = root => join(root, 'apps/desktop/src-tauri/resources/release-identity.json');
export function releaseIdentity(descriptor, application, helper) {
  if (!keys(descriptor, ['format', 'releaseSequence', 'channel', 'version']) || descriptor.format !== 1 ||
      !Number.isSafeInteger(descriptor.releaseSequence) || descriptor.releaseSequence < 1 || !['local_beta', 'stable'].includes(descriptor.channel) ||
      !sameVersion(descriptor.version, application.version) || !sameVersion(descriptor.version, helper.version) ||
      !uuid(application.buildUuid) || !uuid(helper.buildUuid) || JSON.stringify(application.runnerProtocols) !== JSON.stringify(helper.runnerProtocols)) throw fail();
  return { format: 1, releaseSequence: descriptor.releaseSequence, channel: descriptor.channel,
    version: { major: descriptor.version.major, minor: descriptor.version.minor, patch: descriptor.version.patch }, platform: 'macos_aarch64',
    applicationBuildUuid: application.buildUuid, helperBuildUuid: helper.buildUuid };
}
const stamp = s => [s.dev, s.ino, s.mode, s.nlink, s.size, s.mtimeNs, s.ctimeNs].join(':');
export async function readReleaseIdentityDescriptor(path) {
  if (!isAbsolute(path)) throw fail();
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await file.stat({ bigint: true });
    if (!before.isFile() || before.nlink !== 1n || before.size < 1n || before.size > BigInt(MAX)) throw fail();
    const bytes = Buffer.alloc(Number(before.size));
    let at = 0;
    while (at < bytes.length) { const { bytesRead } = await file.read(bytes, at, bytes.length - at, at); if (!bytesRead) throw fail(); at += bytesRead; }
    if (stamp(before) !== stamp(await file.stat({ bigint: true })) || stamp(before) !== stamp(await lstat(path, { bigint: true }))) throw fail();
    // Descriptors are authored packaging inputs; exact keys/type checks occur in
    // releaseIdentity. No document is ever interpreted as native verification.
    return JSON.parse(bytes);
  } finally { await file.close(); }
}
async function publish(path, value) {
  await mkdir(dirname(path), { recursive: true });
  const parent = await lstat(dirname(path), { bigint: true });
  if (!parent.isDirectory() || parent.isSymbolicLink()) throw fail();
  const temporary = join(dirname(path), `.release-identity-${randomUUID()}`);
  const bytes = Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
  if (bytes.length > MAX) throw fail();
  try {
    const file = await open(temporary, 'wx', 0o644);
    try { await file.writeFile(bytes); await file.sync(); } finally { await file.close(); }
    const current = await lstat(dirname(path), { bigint: true });
    if (parent.dev !== current.dev || parent.ino !== current.ino || !current.isDirectory() || current.isSymbolicLink()) throw fail();
    await rename(temporary, path);
  } finally { await rm(temporary, { force: true }); }
}
export async function initializeReleaseIdentityResource(root, reset = false) {
  const path = identityResourcePath(root);
  if (!reset) {
    try { const s = await lstat(path); if (!s.isFile() || s.isSymbolicLink() || s.nlink !== 1 || s.size > MAX) throw fail(); return; }
    catch (e) { if (e.code !== 'ENOENT') throw e; }
  }
  await publish(path, { format: 0, status: 'development-unprovisioned' });
}
export async function produceReleaseIdentityResource({ root, application, helper, descriptor }) {
  // Reset first, so a failed explicit preparation cannot silently preserve a
  // prior release's identity in the package. The caller runs this before signing.
  await initializeReleaseIdentityResource(root, true);
  if (descriptor === undefined) return undefined;
  const app = await readCapabilities(application, 'application'), runner = await readCapabilities(helper, 'helper');
  const value = releaseIdentity(descriptor, app, runner);
  await publish(identityResourcePath(root), value);
  return value;
}
