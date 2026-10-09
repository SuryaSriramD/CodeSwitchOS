// Release-workspace packaging only. No extraction, signing, process or network API.
import { constants } from 'node:fs';
import { lstat, open, readdir, realpath } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { basename, isAbsolute, join } from 'node:path';
import { Readable, Writable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { createGzip } from 'node:zlib';
import { archivePath, preflightArchive } from './release-archive-preflight.mjs';

const APP = 'CodeSwitchOS.app', MAX_FILE = 1024 ** 3, MAX_BYTES = 2 * 1024 ** 3;
const MAX_ENTRIES = 10000, MAX_PATH_BYTES = 2 * 1024 ** 2, CHUNK = 64 * 1024;
const fail = () => new Error('Release bundle changed or exceeds the supported archive contract.');
const stamp = s => [s.dev, s.ino, s.mode, s.nlink, s.size, s.mtimeNs, s.ctimeNs].join(':');
const digest = () => createHash('sha256');
const same = (a, b) => stamp(a) === stamp(b);

async function scan(app) {
  if (!isAbsolute(app) || basename(app) !== APP || await realpath(app) !== app) throw fail();
  const entries = [], seen = new Set(); let bytes = 0, paths = 0;
  async function visit(full, path) {
    archivePath(path);
    const stat = await lstat(full, { bigint: true });
    if (seen.has(path.toLowerCase()) || entries.length >= MAX_ENTRIES || (paths += Buffer.byteLength(path)) > MAX_PATH_BYTES ||
        stat.isSymbolicLink() || !(stat.isDirectory() || stat.isFile()) || (stat.mode & 0o7000n) !== 0n ||
        stat.isFile() && (stat.nlink !== 1n || stat.size > BigInt(MAX_FILE))) throw fail();
    seen.add(path.toLowerCase());
    const size = stat.isFile() ? Number(stat.size) : 0;
    if ((bytes += size) > MAX_BYTES) throw fail();
    entries.push({ full, path, stat, size, directory: stat.isDirectory(), mode: Number(stat.mode & 0o777n) });
    if (stat.isDirectory()) for (const name of (await readdir(full)).sort()) await visit(join(full, name), `${path}/${name}`);
  }
  await visit(app, APP);
  if (!entries[0].directory) throw fail();
  return entries;
}

function octal(header, at, width, value) {
  const text = value.toString(8);
  if (!Number.isSafeInteger(value) || value < 0 || text.length >= width) throw fail();
  header.write(text.padStart(width - 1, '0'), at, width - 1, 'ascii');
}
export function ustarHeader({ path, directory, mode, size }) {
  archivePath(path);
  if (typeof directory !== 'boolean' || !Number.isInteger(mode) || mode < 0 || mode > 0o777 ||
      !Number.isSafeInteger(size) || size < 0 || size > MAX_FILE || directory && size !== 0) throw fail();
  let name = path, prefix = '';
  if (Buffer.byteLength(path) > 100) {
    const splits = [...path].flatMap((c, i) => c === '/' && i <= 155 && path.length - i - 1 <= 100 ? [i] : []);
    if (!splits.length) throw fail();
    const split = splits.at(-1); prefix = path.slice(0, split); name = path.slice(split + 1);
  }
  const header = Buffer.alloc(512);
  header.write(name, 0, 100, 'ascii'); header.write(prefix, 345, 155, 'ascii');
  octal(header, 100, 8, mode); octal(header, 108, 8, 0); octal(header, 116, 8, 0);
  octal(header, 124, 12, size); octal(header, 136, 12, 0);
  header.fill(32, 148, 156); header[156] = directory ? 53 : 48;
  header.write('ustar\0', 257, 6, 'ascii'); header.write('00', 263, 2, 'ascii');
  const checksum = header.reduce((sum, value) => sum + value, 0);
  header.write(checksum.toString(8).padStart(6, '0'), 148, 6, 'ascii'); header[154] = 0; header[155] = 32;
  return header;
}

async function writeAll(file, bytes, position) {
  let at = 0;
  while (at < bytes.length) {
    const { bytesWritten } = await file.write(bytes, at, bytes.length - at, position + at);
    if (!bytesWritten) throw fail();
    at += bytesWritten;
  }
}

// Exact evidence file list is required; hashes are comparison evidence only.
// An incomplete destination is deliberately retained. There is no resume/adopt API.
export async function createCandidateArchive({ app, destination, expectedFiles }) {
  await preflightArchive(app);
  const entries = await scan(app), expected = new Map();
  if (!Array.isArray(expectedFiles) || expectedFiles.length > MAX_ENTRIES) throw fail();
  for (const item of expectedFiles) {
    if (!item || item.kind !== 'file' || typeof item.path !== 'string' || expected.has(item.path) ||
        !/^[a-f0-9]{64}$/.test(item.sha256) || !Number.isSafeInteger(item.bytes) || item.bytes < 0 || item.bytes > MAX_FILE ||
        !Number.isInteger(item.mode) || item.mode < 0 || item.mode > 0o777) throw fail();
    archivePath(`${APP}/${item.path}`); expected.set(item.path, item);
  }
  const files = entries.filter(item => !item.directory);
  if (!files.length || files.length !== expected.size) throw fail();
  for (const item of files) {
    const original = expected.get(item.path.slice(APP.length + 1));
    if (!original || original.bytes !== item.size || original.mode !== item.mode) throw fail();
  }
  const root = await open(app, constants.O_RDONLY | constants.O_DIRECTORY | constants.O_NOFOLLOW);
  let output;
  try {
    if (!same(await root.stat({ bigint: true }), entries[0].stat)) throw fail();
    output = await open(destination, constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
    const outputIdentity = await output.stat({ bigint: true });
    const hash = digest(); let size = 0, first = true;
    async function* tar() {
      for (const item of entries) {
        if (!same(item.stat, await lstat(item.full, { bigint: true }))) throw fail();
        yield ustarHeader(item);
        if (item.directory) continue;
        const file = await open(item.full, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
        try {
          if (!same(item.stat, await file.stat({ bigint: true }))) throw fail();
          const content = digest(); let at = 0;
          while (at < item.size) {
            const bytes = Buffer.alloc(Math.min(CHUNK, item.size - at));
            const { bytesRead } = await file.read(bytes, 0, bytes.length, at);
            if (!bytesRead) throw fail();
            at += bytesRead; const part = bytes.subarray(0, bytesRead); content.update(part); yield part;
          }
          if (!same(item.stat, await file.stat({ bigint: true })) || !same(item.stat, await lstat(item.full, { bigint: true })) ||
              content.digest('hex') !== expected.get(item.path.slice(APP.length + 1)).sha256) throw fail();
        } finally { await file.close(); }
        const padding = (512 - item.size % 512) % 512;
        if (padding) yield Buffer.alloc(padding);
      }
      yield Buffer.alloc(1024); // Exactly two terminal blocks; one gzip member.
    }
    const sink = new Writable({ highWaterMark: CHUNK, write(bytes, _encoding, done) {
      if (first) {
        first = false;
        // Normalize OS; no filename/comment/time fields. Header has no CRC.
        if (bytes.length < 10 || bytes[0] !== 31 || bytes[1] !== 139 || bytes[2] !== 8 || bytes[3] !== 0 || bytes.readUInt32LE(4) !== 0) { done(fail()); return; }
        bytes[9] = 255;
      }
      const at = size; size += bytes.length;
      if (size > MAX_BYTES + MAX_ENTRIES * 1024 + 10240) { done(fail()); return; }
      hash.update(bytes); writeAll(output, bytes, at).then(() => done(), done);
    } });
    await pipeline(Readable.from(tar(), { objectMode: false }), createGzip({ level: 9, chunkSize: CHUNK }), sink);
    const after = await scan(app);
    if (after.length !== entries.length || after.some((item, i) => item.path !== entries[i].path || !same(item.stat, entries[i].stat)) ||
        !same(await root.stat({ bigint: true }), entries[0].stat)) throw fail();
    await output.sync();
    const final = await output.stat({ bigint: true }), named = await lstat(destination, { bigint: true });
    if (!final.isFile() || final.nlink !== 1n || final.dev !== outputIdentity.dev || final.ino !== outputIdentity.ino ||
        final.size !== BigInt(size) || !same(final, named)) throw fail();
    return { format: 'codeswitch-ustar-gzip-v1', sha256: hash.digest('hex'), sizeBytes: size, entries: entries.length, expandedBytes: entries.reduce((sum, item) => sum + 512 + Math.ceil(item.size / 512) * 512, 1024),
      deterministicWithin: { node: process.version, zlib: process.versions.zlib }, publicationAvailable: false };
  } finally { if (output) await output.close(); await root.close(); }
}
