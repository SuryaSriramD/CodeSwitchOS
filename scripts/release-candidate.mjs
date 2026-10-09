// An unsigned release-workspace handoff. Never executes either bundled binary.
import { constants } from 'node:fs';
import { lstat, mkdir, open, readlink, realpath } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { basename, dirname, isAbsolute, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createCandidateArchive } from './release-candidate-archive.mjs';
import { readCapabilities } from './release-compatibility.mjs';
import { releaseIdentity } from './release-identity.mjs';
import { validateChecks, validateSnapshot } from './release-evidence.mjs';

const MAX_JSON = 32 * 1024 ** 2, MAX_ARTIFACT = 2 * 1024 ** 3 + 10000 * 1024 + 10240;
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const equal = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const stamp = s => [s.dev, s.ino, s.mode, s.nlink, s.size, s.mtimeNs, s.ctimeNs].join(':');
const fail = () => new Error('Release candidate input is missing, changed or unsupported; the reserved output is not reusable.');
const safeRelative = path => typeof path === 'string' && path.length > 0 && !isAbsolute(path) && !path.includes('\\') && !path.split('/').some(p => !p || p === '.' || p === '..');
const inside = (root, path) => root === path || safeRelative(relative(root, path));
const hex = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const uuid = value => typeof value === 'string' && /^[a-f0-9]{8}-[a-f0-9]{4}-[1-5][a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(value);
const integer = (value, min, max = Number.MAX_SAFE_INTEGER) => Number.isSafeInteger(value) && value >= min && value <= max;
const keys = (value, expected) => value && typeof value === 'object' && !Array.isArray(value) && equal(Object.keys(value).sort(), [...expected].sort());
const version = v => keys(v, ['major', 'minor', 'patch']) && ['major', 'minor', 'patch'].every(k => integer(v[k], 0, 0xffffffff));
const orderedVersion = v => ({ major: v.major, minor: v.minor, patch: v.patch });

async function readBounded(path, limit, bytes = true) {
  const file = await open(path, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
  try {
    const before = await file.stat({ bigint: true });
    if (!before.isFile() || before.nlink !== 1n || before.size > BigInt(limit)) throw fail();
    const hash = createHash('sha256'), parts = []; let at = 0;
    while (at < Number(before.size)) {
      const part = Buffer.alloc(Math.min(64 * 1024, Number(before.size) - at));
      const { bytesRead } = await file.read(part, 0, part.length, at);
      if (!bytesRead) throw fail();
      const data = part.subarray(0, bytesRead); hash.update(data); if (bytes) parts.push(data); at += bytesRead;
    }
    if (stamp(before) !== stamp(await file.stat({ bigint: true })) || stamp(before) !== stamp(await lstat(path, { bigint: true }))) throw fail();
    return { bytes: bytes ? Buffer.concat(parts) : undefined, sha256: hash.digest('hex'), size: at, mode: Number(before.mode & 0o777n) };
  } finally { await file.close(); }
}
async function namedRoot(path) {
  if (!isAbsolute(path) || await realpath(path) !== path) throw fail();
  const value = await lstat(path, { bigint: true });
  if (!value.isDirectory() || value.isSymbolicLink()) throw fail();
  return value;
}
async function originalDirectory(file, path, original) {
  const held = await file.stat({ bigint: true }), named = await namedRoot(path);
  // Child creation changes directory timestamps, but never its original identity.
  if (held.dev !== original.dev || held.ino !== original.ino || held.mode !== original.mode ||
      held.dev !== named.dev || held.ino !== named.ino || held.mode !== named.mode) throw fail();
}
async function exclusiveFile(directory, name, bytes) {
  const file = await open(join(directory, name), constants.O_WRONLY | constants.O_CREAT | constants.O_EXCL | constants.O_NOFOLLOW, 0o600);
  try { await file.writeFile(bytes); await file.sync(); }
  finally { await file.close(); }
  const result = await readBounded(join(directory, name), MAX_JSON);
  if (result.sha256 !== sha(bytes)) throw fail();
  return result.sha256;
}

// Reuses existing snapshot/check shape rules, but reads bounded exact inputs.
// This does NOT recapture Git/toolchain identity or rerun recorded check outcomes.
async function evidenceAt(path, root) {
  const raw = await readBounded(path, MAX_JSON), value = JSON.parse(raw.bytes);
  if (value.schema !== 2 || value.source?.schema !== 2) throw fail();
  validateSnapshot(value.source);
  const app = value.application;
  if (!app || !Array.isArray(app.files) || !app.files.length || app.files.length > 10000 || sha(JSON.stringify(app.files)) !== app.sha256 ||
      app.strictVerification !== 'passed' || !Array.isArray(app.signature) || !app.signature.length || app.signature.some(v => typeof v !== 'string' || v.length > 4096) ||
      app.signatureVerification?.status !== 'passed' || !equal(app.signatureVerification.command, ['/usr/bin/codesign', '--verify', '--deep', '--strict', app.path])) throw fail();
  validateChecks(value.checks); validateChecks(value.installedAcceptance, { applicationSha256: app.sha256 });
  if (value.source.inputs.length > 10000 || value.checks.length + value.installedAcceptance.length > 1024) throw fail();
  let sourceBytes = 0, evidenceBytes = 0;
  for (const input of value.source.inputs) {
    const full = join(root, input.path);
    if (input.kind === 'symlink') {
      const before = await lstat(full, { bigint: true });
      if (!before.isSymbolicLink() || before.size > 4096n || sha(await readlink(full)) !== input.sha256 || stamp(before) !== stamp(await lstat(full, { bigint: true }))) throw fail();
    } else {
      if ((sourceBytes += input.bytes) > 8 * 1024 ** 3 || !inside(root, await realpath(full))) throw fail();
      const actual = await readBounded(full, Math.min(input.bytes, 1024 ** 3), false);
      if (actual.size !== input.bytes || actual.mode !== input.mode || actual.sha256 !== input.sha256) throw fail();
    }
  }
  const references = [...value.checks, ...value.installedAcceptance].flatMap(c => c.evidence ?? []);
  if (references.length > 4096) throw fail();
  for (const reference of references) {
    if (!hex(reference.sha256) || !safeRelative(reference.path)) throw fail();
    const full = join(root, reference.path);
    if (!inside(root, await realpath(full))) throw fail();
    const actual = await readBounded(full, Math.min(MAX_JSON, 64 * 1024 ** 2 - evidenceBytes), false);
    if ((evidenceBytes += actual.size) > 64 * 1024 ** 2 || actual.sha256 !== reference.sha256) throw fail();
  }
  return { raw, value };
}

export function unsignedManifest(release, capabilities, artifact, sourceEvidenceSha256) {
  if (!keys(release, ['requestId', 'generation', 'issuedAtMs', 'expiresAtMs', 'channel', 'releaseSequence', 'minimumMacos', 'rolloutSalt', 'rolloutBasisPoints', 'download']) ||
      !uuid(release.requestId) || !integer(release.generation, 1) || !integer(release.releaseSequence, 1) || !integer(release.issuedAtMs, 1) ||
      !integer(release.expiresAtMs, release.issuedAtMs + 1) || release.expiresAtMs - release.issuedAtMs > 31 * 86400000 ||
      !['local_beta', 'stable'].includes(release.channel) || !version(release.minimumMacos) || release.minimumMacos.major < 14 ||
      !hex(release.rolloutSalt) || !integer(release.rolloutBasisPoints, 0, 10000) || !keys(release.download, ['apiUrl'])) throw fail();
  const url = release.download.apiUrl;
  const match = typeof url === 'string' && url.length <= 512 && /^https:\/\/api\.github\.com\/repos\/([A-Za-z0-9-]{1,39})\/([A-Za-z0-9_.-]{1,100})\/releases\/assets\/([1-9][0-9]*)$/.exec(url);
  if (!match || ['.', '..'].includes(match[2]) || BigInt(match[3]) > 18446744073709551615n || !version(capabilities.version) ||
      !integer(capabilities.schemaMin, 1) || !integer(capabilities.schemaMax, capabilities.schemaMin) || !hex(artifact.sha256) ||
      !integer(artifact.sizeBytes, 1, MAX_ARTIFACT) || !hex(sourceEvidenceSha256)) throw fail();
  // Exact Rust ReleaseManifest/ReleaseArtifact serde field order; no signature/key.
  return { schema: 2, generation: release.generation, issuedAtMs: release.issuedAtMs, expiresAtMs: release.expiresAtMs,
    channel: release.channel, releaseSequence: release.releaseSequence, version: orderedVersion(capabilities.version),
    artifact: { platform: 'macos_aarch64', format: 'macos_app_tar_gz', minimumMacos: orderedVersion(release.minimumMacos), sha256: artifact.sha256,
      sizeBytes: artifact.sizeBytes, dataSchema: { readsMin: capabilities.schemaMin, readsMax: capabilities.schemaMax, writes: capabilities.schemaMax }, sourceEvidenceSha256 },
    rolloutSalt: release.rolloutSalt, rolloutBasisPoints: release.rolloutBasisPoints, download: { apiUrl: url } };
}
export function canonicalManifestBytes(payload) {
  const bytes = Buffer.concat([Buffer.from('CodeSwitchOS\0publisher-release-manifest\0v2\0'), Buffer.from(JSON.stringify(payload))]);
  if (bytes.length > 16 * 1024) throw fail();
  return bytes;
}
async function capabilitiesAt(app, release) {
  const application = await readCapabilities(join(app, 'Contents/MacOS/codeswitch-desktop'), 'application');
  const helper = await readCapabilities(join(app, 'Contents/MacOS/codeswitch-runner-sidecar'), 'helper');
  const resource = JSON.parse((await readBounded(join(app, 'Contents/Resources/resources/release-compatibility.json'), 16 * 1024)).bytes);
  const expected = { format: 1, platform: 'macos_aarch64', application, helper };
  if (!equal(resource, expected) || !equal(application.version, helper.version) || !equal(application.runnerProtocols, helper.runnerProtocols)) throw fail();
  const identity = JSON.parse((await readBounded(join(app, 'Contents/Resources/resources/release-identity.json'), 4096)).bytes);
  if (!equal(identity, releaseIdentity({ format: 1, releaseSequence: release.releaseSequence, channel: release.channel, version: application.version }, application, helper))) throw fail();
  return expected;
}

const artifacts = ['CodeSwitchOS.app.tar.gz', 'release-evidence.json', 'manifest-payload.json', 'manifest-signing-input.bin', 'candidate-intent.json'];
export async function createReleaseCandidate({ app, evidence, sourceRoot, output, release }) {
  // No output effects until every input and handoff field has been checked.
  await namedRoot(sourceRoot); await namedRoot(app);
  const initial = await evidenceAt(evidence, sourceRoot), capabilities = await capabilitiesAt(app, release);
  if (initial.value.application.path !== app) throw fail();
  unsignedManifest(release, capabilities.application, { sha256: '0'.repeat(64), sizeBytes: 1 }, initial.raw.sha256);
  if (!isAbsolute(output) || !/^[A-Za-z0-9][A-Za-z0-9._-]{0,127}$/.test(basename(output)) || inside(app, output)) throw fail();
  await namedRoot(dirname(output));
  await mkdir(output, { mode: 0o700 }); // EEXIST, including a lost earlier reply, is a refusal.
  const identity = await namedRoot(output), directory = await open(output, constants.O_RDONLY | constants.O_DIRECTORY | constants.O_NOFOLLOW);
  try {
    await originalDirectory(directory, output, identity);
    const intentBytes = Buffer.from(`${JSON.stringify({ format: 1, requestId: release.requestId, release, capabilities,
      sourceEvidenceSha256: initial.raw.sha256, applicationEvidenceSha256: initial.value.application.sha256,
      publicationAvailable: false, executionAvailable: false }, null, 2)}\n`);
    const intentSha256 = await exclusiveFile(output, artifacts[4], intentBytes);
    await directory.sync(); await originalDirectory(directory, output, identity);
    const archive = await createCandidateArchive({ app, destination: join(output, artifacts[0]), expectedFiles: initial.value.application.files });
    const final = await evidenceAt(evidence, sourceRoot);
    if (final.raw.sha256 !== initial.raw.sha256 || !equal(await capabilitiesAt(app, release), capabilities)) throw fail();
    const payload = unsignedManifest(release, capabilities.application, archive, initial.raw.sha256);
    const manifestBytes = Buffer.from(`${JSON.stringify(payload, null, 2)}\n`), signingBytes = canonicalManifestBytes(payload);
    const files = [{ name: artifacts[0], sha256: archive.sha256, sizeBytes: archive.sizeBytes }];
    for (const [name, bytes] of [[artifacts[1], initial.raw.bytes], [artifacts[2], manifestBytes], [artifacts[3], signingBytes]]) {
      await originalDirectory(directory, output, identity);
      files.push({ name, sha256: await exclusiveFile(output, name, bytes), sizeBytes: bytes.length });
    }
    files.push({ name: artifacts[4], sha256: intentSha256, sizeBytes: intentBytes.length });
    const archiveAgain = await readBounded(join(output, artifacts[0]), MAX_ARTIFACT, false);
    if (archiveAgain.sha256 !== archive.sha256 || archiveAgain.size !== archive.sizeBytes) throw fail();
    await originalDirectory(directory, output, identity);
    const result = { format: 1, requestId: release.requestId, status: 'unsigned_candidate', files, archive, capabilities,
      sourceEvidenceSha256: initial.raw.sha256, applicationEvidenceSha256: initial.value.application.sha256,
      publicationAvailable: false, executionAvailable: false,
      gates: ['publisher_signature_and_native_trust', 'bundle_team_and_identifier_verification', 'notarization_and_stapling', 'public_asset_identity',
        'installed_acceptance', 'native_installation_provenance', 'all_writer_quiescence', 'live_backup_and_previous_bundle', 'replacement_and_launch_health'],
      qualification: 'Exact recorded source inputs, evidence references and archive bytes were compared. Recorded outcomes, Git/toolchain freshness and historical signatures were not rerun. No key, release or installation authority is created.' };
    // Last record is completion evidence only, not a native approval/capability.
    await exclusiveFile(output, 'candidate.json', Buffer.from(`${JSON.stringify(result, null, 2)}\n`));
    await directory.sync(); await originalDirectory(directory, output, identity);
    return result;
  } finally { await directory.close(); }
}

export async function inspectReleaseCandidate(directory) {
  await namedRoot(directory);
  const path = join(directory, 'candidate.json');
  let raw;
  try { raw = await readBounded(path, MAX_JSON); }
  catch (error) {
    if (error.code !== 'ENOENT') throw fail();
    let intent;
    try { intent = JSON.parse((await readBounded(join(directory, artifacts[4]), MAX_JSON)).bytes); }
    catch (failure) { if (failure.code !== 'ENOENT') throw fail(); }
    if (intent && (intent.format !== 1 || !uuid(intent.requestId) || intent.publicationAvailable !== false || intent.executionAvailable !== false)) throw fail();
    return { status: 'incomplete_or_unknown', ...(intent ? { requestId: intent.requestId } : {}), publicationAvailable: false, executionAvailable: false, retryAvailable: false };
  }
  const value = JSON.parse(raw.bytes);
  if (value.format !== 1 || value.status !== 'unsigned_candidate' || !uuid(value.requestId) || value.publicationAvailable !== false || value.executionAvailable !== false ||
      !Array.isArray(value.files) || !equal(value.files.map(f => f.name), artifacts)) throw fail();
  for (const item of value.files) {
    if (!hex(item.sha256) || !integer(item.sizeBytes, 1, item.name === artifacts[0] ? MAX_ARTIFACT : MAX_JSON)) throw fail();
    const actual = await readBounded(join(directory, item.name), item.name === artifacts[0] ? MAX_ARTIFACT : MAX_JSON, false);
    if (actual.sha256 !== item.sha256 || actual.size !== item.sizeBytes) throw fail();
  }
  return { status: 'unsigned_candidate', requestId: value.requestId, files: value.files, publicationAvailable: false, executionAvailable: false, retryAvailable: false,
    qualification: 'Unauthenticated local history with matching file hashes only; no restart adoption or signing/install authority.' };
}

const invoked = process.argv[1] && await realpath(resolve(process.argv[1])).catch(() => undefined);
if (invoked === await realpath(fileURLToPath(import.meta.url))) {
  try {
    const [command, ...args] = process.argv.slice(2), options = {};
    for (let at = 0; at < args.length; at += 2) {
      if (!args[at]?.startsWith('--') || !args[at + 1] || options[args[at].slice(2)] !== undefined) throw fail();
      options[args[at].slice(2)] = args[at + 1];
    }
    let result;
    if (command === 'inspect' && keys(options, ['output'])) result = await inspectReleaseCandidate(resolve(options.output));
    else if (command === 'create' && keys(options, ['app', 'evidence', 'source-root', 'output', 'release'])) result = await createReleaseCandidate({
      app: resolve(options.app), evidence: resolve(options.evidence), sourceRoot: resolve(options['source-root']), output: resolve(options.output),
      release: JSON.parse((await readBounded(resolve(options.release), 16 * 1024)).bytes) });
    else throw fail();
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
  } catch { process.stderr.write('Release candidate refused; preserve any reserved directory for read-only inspection. No retry/adoption, signing or publication was performed.\n'); process.exitCode = 1; }
}
