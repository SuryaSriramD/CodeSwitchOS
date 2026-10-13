// Passive packaging metadata only. Never launches the app/helper or signs a bundle.
import { constants } from 'node:fs';
import { lstat, mkdir, open, readFile, rename, rm } from 'node:fs/promises';
import { randomUUID } from 'node:crypto';
import { dirname, isAbsolute, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const LEGACY_MAGIC = Buffer.from('CSWBUILD-CAPS-V1'), REQUEST_CLAIM_MAGIC = Buffer.from('CSWBUILD-CAPS-V2'), CANONICAL_EVIDENCE_MAGIC = Buffer.from('CSWBUILD-CAPS-V3'), MAGIC = Buffer.from('CSWBUILD-CAPS-V4'), STAMP = 128, MAX_FILE = 1024 ** 3;
const bad = () => new Error('Compiled compatibility metadata is missing, invalid or unsupported.');
const exactName = (bytes, value) => bytes.subarray(0, value.length).equals(Buffer.from(value)) && bytes.subarray(value.length).every(v => v === 0);
const bound = (value, maximum) => { if (value > BigInt(maximum)) throw bad(); return Number(value); };
function decodeStamp(bytes, kind, uuid) {
  const count = bytes[40], min = bytes.readUInt32LE(20), max = bytes.readUInt32LE(24), indexed = bytes.readUInt32LE(28), mask = bytes.readBigUInt64LE(32);
  const current = bytes.subarray(0, 16).equals(MAGIC) && bytes[18] === 4, canonicalEvidence = bytes.subarray(0, 16).equals(CANONICAL_EVIDENCE_MAGIC) && bytes[18] === 3, requestClaims = bytes.subarray(0, 16).equals(REQUEST_CLAIM_MAGIC) && bytes[18] === 2, legacy = bytes.subarray(0, 16).equals(LEGACY_MAGIC) && bytes[18] === 1;
  if ((!current && !canonicalEvidence && !requestClaims && !legacy) || bytes[16] !== (kind === 'application' ? 1 : 2) || bytes[17] !== 0 || bytes[19] !== 0 || count < 1 || count > 32 || !bytes.subarray(41 + count, 73).every(v => v === 0) || !bytes.subarray(current ? 113 : canonicalEvidence ? 105 : requestClaims ? 97 : 89).every(v => v === 0) || mask !== 4088n) throw bad();
  const defaultFormat = bytes.readUInt32LE(73), activatedFormat = bytes.readUInt32LE(77), readers = bytes.readBigUInt64LE(81);
  if (kind === 'application' ? min !== 1 || max < min || indexed === 0 || defaultFormat !== 2 || activatedFormat !== 3 || readers !== 12n : min !== 0 || max !== 0 || indexed !== 0 || defaultFormat !== 0 || activatedFormat !== 0 || readers !== 0n) throw bad();
  const claims = current || canonicalEvidence || requestClaims ? bytes.readBigUInt64LE(89) : 0n;
  if (kind === 'application' ? (current || canonicalEvidence || requestClaims) && ((claims & 2n) === 0n || (claims & ~6n) !== 0n) : claims !== 0n) throw bad();
  const canonical = current || canonicalEvidence ? bytes.readBigUInt64LE(97) : 0n;
  if (kind === 'application' ? (current || canonicalEvidence) && ((canonical & 2n) === 0n || (canonical & ~6n) !== 0n) : canonical !== 0n) throw bad();
  const admission = current ? bytes.readBigUInt64LE(105) : 0n;
  if (kind === 'application' ? current && ((admission & 2n) === 0n || (admission & ~30n) !== 0n) : admission !== 0n) throw bad();
  const text = bytes.subarray(41, 41 + count).toString('utf8');
  if (!/^(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})\.(0|[1-9][0-9]{0,9})$/.test(text)) throw bad();
  const [major, minor, patch] = text.split('.').map(Number);
  if ([major, minor, patch].some(n => n > 0xffffffff)) throw bad();
  return { buildUuid: uuid, version: { major, minor, patch }, schemaMin: min, schemaMax: max, indexedRecordFormat: indexed, defaultJournalFormat: defaultFormat, activatedJournalFormat: activatedFormat, recognizedJournalFormats: Array.from({ length: 64 }, (_, bit) => bit).filter(bit => (readers & (1n << BigInt(bit))) !== 0n), ...(current || canonicalEvidence || requestClaims ? { recognizedRequestClaimArchiveFormats: Array.from({ length: 64 }, (_, bit) => bit).filter(bit => (claims & (1n << BigInt(bit))) !== 0n) } : {}), ...(current || canonicalEvidence ? { recognizedCanonicalChatEvidenceFormats: Array.from({ length: 64 }, (_, bit) => bit).filter(bit => (canonical & (1n << BigInt(bit))) !== 0n) } : {}), ...(current ? { recognizedConversationAdmissionFormats: Array.from({ length: 64 }, (_, bit) => bit).filter(bit => (admission & (1n << BigInt(bit))) !== 0n) } : {}), ordinaryActivationSupported: false, runnerProtocols: Array.from({ length: 64 }, (_, bit) => bit).filter(bit => (mask & (1n << BigInt(bit))) !== 0n) };
}
export async function parseCapabilities(length, kind, read) {
  if (!['application', 'helper'].includes(kind) || length < 32 || length > MAX_FILE) throw bad();
  const header = await read(0, 32);
  if (header.readUInt32LE(0) !== 0xfeedfacf || header.readUInt32LE(4) !== 0x0100000c || header.readUInt32LE(12) !== 2) throw bad();
  const count = header.readUInt32LE(16), size = header.readUInt32LE(20);
  if (count === 0 || count > 1024 || size < 8 || size > 1024 ** 2 || 32 + size > length) throw bad();
  const commands = await read(32, size), name = kind === 'application' ? '__csapp' : '__csrun';
  let at = 0, uuid, section;
  for (let n = 0; n < count; n++) {
    if (at + 8 > size) throw bad();
    const tag = commands.readUInt32LE(at), width = commands.readUInt32LE(at + 4);
    if (width < 8 || width % 8 !== 0 || at + width > size) throw bad();
    const command = commands.subarray(at, at + width);
    if (tag === 0x1b) {
      if (width !== 24 || uuid !== undefined || command.subarray(8).every(v => v === 0)) throw bad();
      uuid = command.subarray(8).toString('hex');
    } else if (tag === 0x19) {
      if (width < 72) throw bad();
      const sections = command.readUInt32LE(64);
      if (sections > 1024 || width !== 72 + sections * 80) throw bad();
      const start = bound(command.readBigUInt64LE(40), length), bytes = bound(command.readBigUInt64LE(48), length);
      if (start + bytes > length) throw bad();
      for (let i = 0; i < sections; i++) {
        const s = command.subarray(72 + i * 80, 72 + (i + 1) * 80);
        if (exactName(s.subarray(0, 16), name)) {
          const offset = s.readUInt32LE(48);
          if (section !== undefined || !exactName(command.subarray(8, 24), '__DATA_CONST') || !exactName(s.subarray(16, 32), '__DATA_CONST') || s.readBigUInt64LE(40) !== BigInt(STAMP) || (s.readUInt32LE(64) & ~0x10000000) !== 0 || offset < 32 + size || offset < start || offset + STAMP > start + bytes) throw bad();
          section = offset;
        }
      }
    }
    at += width;
  }
  if (at !== size || uuid === undefined || section === undefined) throw bad();
  return decodeStamp(await read(section, STAMP), kind, uuid);
}
const stamp = s => [s.dev, s.ino, s.mode, s.nlink, s.size, s.mtimeNs, s.ctimeNs].join(':');
export async function readCapabilities(path, kind) {
  if (!isAbsolute(path)) throw bad();
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await file.stat({ bigint: true });
    if (!before.isFile() || before.nlink !== 1n || (before.mode & 0o111n) === 0n) throw bad();
    const result = await parseCapabilities(bound(before.size, MAX_FILE), kind, async (at, length) => {
      const bytes = Buffer.alloc(length); let offset = 0;
      while (offset < length) { const { bytesRead } = await file.read(bytes, offset, length - offset, at + offset); if (!bytesRead) throw bad(); offset += bytesRead; }
      return bytes;
    });
    if (stamp(before) !== stamp(await file.stat({ bigint: true })) || stamp(before) !== stamp(await lstat(path, { bigint: true }))) throw bad();
    return result;
  } finally { await file.close(); }
}
const resourcePath = root => join(root, 'apps/desktop/src-tauri/resources/release-compatibility.json');
async function publish(path, value) {
  await mkdir(dirname(path), { recursive: true });
  if (!(await lstat(dirname(path))).isDirectory() || (await lstat(dirname(path))).isSymbolicLink()) throw bad();
  const temporary = join(dirname(path), `.compatibility-${randomUUID()}`), bytes = Buffer.from(`${JSON.stringify(value, null, 2)}\n`);
  if (bytes.length > 16 * 1024) throw bad();
  try {
    const file = await open(temporary, 'wx', 0o644);
    try { await file.writeFile(bytes); await file.sync(); } finally { await file.close(); }
    await rename(temporary, path);
  } finally { await rm(temporary, { force: true }); }
}
export async function initializeCompatibilityResource(root, reset = false) {
  const path = resourcePath(root);
  if (!reset) {
    try { const existing = await lstat(path); if (!existing.isFile() || existing.isSymbolicLink() || existing.nlink !== 1 || existing.size > 16 * 1024) throw bad(); return; }
    catch (error) { if (error.code !== 'ENOENT') throw error; }
  }
  // Cargo resource discovery needs a file before the app exists. This explicit
  // placeholder is rejected by the native reader and never claims compatibility.
  await publish(path, { format: 0, status: 'not-built' });
}
export async function produceCompatibilityResource({ root, application, helper, version }) {
  const app = await readCapabilities(application, 'application'), runner = await readCapabilities(helper, 'helper');
  if (JSON.stringify(app.version) !== JSON.stringify(version) || JSON.stringify(runner.version) !== JSON.stringify(version) || JSON.stringify(app.runnerProtocols) !== JSON.stringify(runner.runnerProtocols)) throw bad();
  const resource = { format: app.recognizedConversationAdmissionFormats !== undefined || runner.recognizedConversationAdmissionFormats !== undefined ? 4 : app.recognizedCanonicalChatEvidenceFormats !== undefined || runner.recognizedCanonicalChatEvidenceFormats !== undefined ? 3 : app.recognizedRequestClaimArchiveFormats !== undefined || runner.recognizedRequestClaimArchiveFormats !== undefined ? 2 : 1, platform: 'macos_aarch64', application: app, helper: runner };
  await publish(resourcePath(root), resource);
  return resource;
}
if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    const root = fileURLToPath(new URL('../', import.meta.url));
    const application = process.env.CODESWITCH_RELEASE_APPLICATION_ARTIFACT, helper = process.env.CODESWITCH_RELEASE_HELPER_ARTIFACT;
    if (!application || !helper || process.env.CARGO_BUILD_TARGET !== 'aarch64-apple-darwin') throw new Error('Run packaging through the native workspace wrapper.');
    const config = JSON.parse(await readFile(join(root, 'apps/desktop/src-tauri/tauri.conf.json'), 'utf8'));
    if (!/^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/.test(config.version)) throw bad();
    const [major, minor, patch] = config.version.split('.').map(Number);
    await produceCompatibilityResource({ root, application, helper, version: { major, minor, patch } });
    process.stdout.write('Passive app/helper compatibility resource generated; ordinary activation remains unsupported.\n');
  } catch { process.stderr.write('Release compatibility resource generation failed; no bundle should be published.\n'); process.exitCode = 1; }
}
