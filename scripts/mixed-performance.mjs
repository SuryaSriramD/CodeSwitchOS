import { createHash, randomUUID } from 'node:crypto';
import { createReadStream } from 'node:fs';
import { lstat, mkdir, readFile, realpath, statfs, writeFile } from 'node:fs/promises';
import { arch, homedir, platform, release, tmpdir } from 'node:os';
import { basename, dirname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { nativeEnvironment } from './native-environment.mjs';
import { runCommand } from './qualification-run.mjs';
import { sourceSnapshot, unchanged } from './release-evidence.mjs';

const rootDefault = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const GIB = 1024 ** 3;
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const validSha = value => typeof value === 'string' && /^[a-f0-9]{64}$/.test(value);
const ensure = (ok, message) => { if (!ok) throw Error(message); };
const writeNew = (path, value) => writeFile(path, `${JSON.stringify(value, null, 2)}\n`, { flag: 'wx', mode: 0o600 });
const positive = value => Number.isSafeInteger(value) && value > 0;
export const metrics = Object.freeze({
  reopenedStoreNativeProjectReadModelAndSerialization: 2_000_000_000,
  warmNativeProjectReadModelAndSerialization: 2_000_000_000,
  nativeActivityStorageSearch_broad: 300_000_000,
  nativeActivityStorageSearch_ties: 300_000_000,
  nativeActivityStorageSearch_archivedRare: 300_000_000,
  nativeActivityStorageSearch_absent: 300_000_000,
  nativeGitDiscoverOpenFirst100AndSerialization: 2_000_000_000,
});
const unsupported = ['savedChatSearchMeasured', 'nativeCheckpointAssemblyMeasured', 'desktopProjectOpenGateProven', 'desktopSearchGateProven', 'desktopGitGraphGateProven', 'mergeHeavyGitMeasured', 'coldCacheMeasured'];
const embeddedPaths = ['Cargo.lock', 'crates/orchestrator/examples/mixed_project_performance.rs', 'crates/orchestrator/src/project_activity.rs', 'crates/orchestrator/src/projects.rs', 'crates/orchestrator/src/direct_chat.rs', 'crates/orchestrator/src/service.rs', 'crates/orchestrator/src/execution.rs', 'crates/storage/src/lib.rs', 'crates/workspace/src/source_control.rs', 'crates/workspace/src/source_control_history.rs', 'crates/workspace/src/source_control_process.rs'];
export const limitations = Object.freeze([
  'Optimized synthetic native backend only; installed UI and authenticated providers are separate gates.',
  'Reopened Store connections use warm OS caches. Search covers native project activity, not ordinary saved chat.',
  'The auditor checks recorded exact-result flags and original sample consistency; it does not reconstruct database results or BM25 rankings.',
  'Runtime provenance embeds selected inputs; the full source snapshot and Cargo artifact record are additional evidence, not a reproducible-build attestation.',
  'Fixture limits are checked between synchronous calls; an individual blocked call is not forcibly preempted.',
]);

// A successful process exit and a claimed p95 never substitute for the rows.
export function auditSamples(report, rows) {
  ensure(report?.schemaVersion === 1 && report.warmupsPerMetric === 5 && report.measuredSamplesPerMetric === 100, 'Unexpected sample recipe.');
  ensure(Array.isArray(rows) && rows.length === 735 && Array.isArray(report.metrics) && report.metrics.length === 7, 'The complete 735-row workload is required.');
  const seen = new Set();
  const recomputed = [];
  for (const [name, thresholdNs] of Object.entries(metrics)) {
    const recorded = report.metrics.filter(m => m.name === name);
    ensure(recorded.length === 1, 'Missing or duplicate metric summary.');
    const metric = recorded[0], selected = rows.filter(row => row.metric === name);
    ensure(selected.length === 105 && validSha(metric.resultSha256) && positive(metric.serializedBytes), 'Missing metric rows or result identity.');
    for (const [index, row] of selected.entries()) {
      const key = `${name}/${row.index}`;
      ensure(row.index === index && row.warmup === (index < 5) && row.exactResultMatches === true && !Object.hasOwn(row, 'error') && Number.isSafeInteger(row.durationNs) && row.durationNs >= 0 && row.serializedBytes === metric.serializedBytes && !seen.has(key), 'Sample identity, ordering or exact-result evidence is invalid.');
      seen.add(key);
    }
    const durations = selected.slice(5).map(row => row.durationNs);
    const p95Ns = [...durations].sort((a, b) => a - b)[94];
    ensure(JSON.stringify(metric.samplesNs) === JSON.stringify(durations) && metric.p95Ns === p95Ns && metric.thresholdNs === thresholdNs && metric.strictlyBelowThreshold === (p95Ns < thresholdNs), 'Claimed metric disagrees with original rows or fixed threshold.');
    recomputed.push({ name, warmups: 5, samples: 100, p95Ns, thresholdNs, passed: p95Ns < thresholdNs });
  }
  const f = report.fixture, b = report.bounds;
  ensure(f?.nativeActivityEvents === 10_000 && f.nativeBookkeepingRuns === 20 && f.realGitCommits === 120 && f.shadowProjectEvents === 32 && Array.isArray(f.gitObjectIds) && f.gitObjectIds.length === 120 && new Set(f.gitObjectIds).size === 120 && f.gitObjectIds.every(id => /^[a-f0-9]{40}$/.test(id)) && positive(f.databaseBytes) && f.databaseBytes < 10 * GIB, 'Fixture cardinality or storage bounds changed.');
  ensure(b?.setupSeconds === 2700 && b.totalSeconds === 3600 && b.maxDatabaseBytes === 10 * GIB && b.minimumStartFreeBytes === 12 * GIB && b.minimumRemainingFreeBytes === 2 * GIB, 'Fixture budget changed.');
  ensure(positive(report.seedNsIncludingValidation) && positive(report.totalNs) && report.seedNsIncludingValidation <= 2700e9 && report.totalNs <= 3600e9 && report.totalNs >= report.seedNsIncludingValidation && report.measuredStateUnchanged === true, 'Setup/runtime budget or read-only invariant failed.');
  ensure(unsupported.every(name => report.limitations?.[name] === false), 'Unsupported desktop or provider qualification claim.');
  const expectedSearch = { broad: [9960, 100], ties: [100, 100], archivedRare: [1, 1], absent: [0, 0] };
  ensure(Array.isArray(report.search) && report.search.length === 4, 'Search coverage changed.');
  for (const [name, [matches, returned]] of Object.entries(expectedSearch)) {
    const values = report.search.filter(s => s.name === name), value = values[0];
    ensure(values.length === 1 && value.matchingOriginalEvents === matches && value.returnedEvents === returned && Array.isArray(value.eventIds) && value.eventIds.length === returned && new Set(value.eventIds).size === returned && value.eventIds.every(id => typeof id === 'string' && id.length > 0), 'Search cardinality or original result identities changed.');
  }
  const passed = recomputed.every(metric => metric.passed);
  ensure(report.thresholdsMet === passed && report.status === (passed ? 'complete' : 'thresholdExceeded'), 'Aggregate report disagrees with observed thresholds.');
  return { passed, rows: rows.length, metrics: recomputed, setupNsIncludingValidation: report.seedNsIncludingValidation, totalNs: report.totalNs, databaseBytes: f.databaseBytes, limitations };
}

export function optimizedArtifact(log, root) {
  const records = log.split(/\r?\n/).flatMap(line => { try { return [JSON.parse(line)]; } catch { return []; } });
  const artifacts = records.filter(r => r.reason === 'compiler-artifact' && r.target?.name === 'mixed_project_performance' && r.target.kind?.includes('example'));
  ensure(artifacts.length === 1, 'Cargo must identify one exact benchmark artifact.');
  const value = artifacts[0];
  ensure(value.manifest_path === join(root, 'crates/orchestrator/Cargo.toml') && value.target.src_path === join(root, 'crates/orchestrator/examples/mixed_project_performance.rs') && value.profile?.opt_level === '3' && value.profile.debug_assertions === false && typeof value.executable === 'string' && basename(value.executable) === 'mixed_project_performance' && records.some(r => r.reason === 'build-finished' && r.success === true), 'Artifact is not the successful optimized benchmark build.');
  return value;
}
export function auditProvenance(provenance, snapshot, binarySha256, host = { platform: platform(), architecture: arch() }) {
  ensure(provenance?.debugAssertions === false && provenance.executableSha256 === binarySha256 && validSha(binarySha256), 'Runtime optimized binary identity disagrees.');
  const architecture = { arm64: 'aarch64', x64: 'x86_64' }[host.architecture];
  ensure(host.platform === 'darwin' && architecture && provenance.os === 'macos' && provenance.architecture === architecture, 'Benchmark target does not match the recorded native macOS host.');
  const embedded = provenance.embeddedSelectedSourceSha256;
  ensure(embedded && Object.keys(embedded).length === embeddedPaths.length && embeddedPaths.every(path => Object.hasOwn(embedded, path)), 'Missing selected compile-time source identities.');
  for (const [path, digest] of Object.entries(embedded)) ensure(validSha(digest) && snapshot.inputs.some(input => input.kind === 'file' && input.path === path && input.sha256 === digest), 'Embedded source differs from frozen source.');
}
async function fileHash(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}
async function bounded(path, limit = 32 * 1024 * 1024) {
  const stat = await lstat(path);
  ensure(stat.isFile() && !stat.isSymbolicLink() && stat.size <= limit, 'Evidence must be a bounded regular file.');
  const bytes = await readFile(path);
  ensure(bytes.length === stat.size, 'Evidence changed while reading.');
  return bytes;
}
const available = async path => { const s = await statfs(path, { bigint: true }); return s.bavail * s.bsize; };

export async function runPerformance({ root = rootDefault, output, report = () => {} }) {
  ensure(platform() === 'darwin', 'This qualification harness records the macOS native workload.');
  root = await realpath(root);
  output = resolve(root, output ?? '');
  const rel = relative(root, output);
  ensure(rel.startsWith('docs/verification/') && !rel.split('/').includes('..') && await realpath(dirname(output)) === dirname(output), 'Use a fresh directory under an existing canonical verification parent.');
  await mkdir(output, { mode: 0o700 });
  let before, binary, binarySha256, fixture, result = { status: 'failed', limitations };
  try {
    before = await sourceSnapshot(root);
    await writeNew(join(output, 'source-before.json'), before);
    const temporary = await realpath(tmpdir());
    fixture = join(temporary, `codeswitch-optimized-performance-${randomUUID()}`);
    const startFree = await available(temporary);
    await writeNew(join(output, 'plan.json'), { schemaVersion: 1, startedAt: new Date().toISOString(), sourceSha256: before.sha256, sourceIdentitySha256: before.identitySha256, fixturePath: fixture, availableBytes: String(startFree), host: { platform: platform(), release: release(), architecture: arch() }, events: 10000, metrics, limits: { minimumStartFreeBytes: 12 * GIB, setupSeconds: 2700, totalSeconds: 3600 }, limitations });
    ensure(startFree >= BigInt(12 * GIB), 'Fixture volume has less than 12 GiB available; no files removed.');
    const buildCommand = ['node', 'scripts/native.mjs', 'cargo', 'build', '--release', '--offline', '--locked', '-p', 'codeswitch-orchestrator', '--example', 'mixed_project_performance', '--message-format=json'];
    report('Building optimized native fixture');
    const buildStart = new Date().toISOString();
    const build = await runCommand(buildCommand, { root, logPath: join(output, 'build.log') });
    const buildLog = await bounded(join(output, 'build.log'));
    await writeNew(join(output, 'build.json'), { command: buildCommand, startedAt: buildStart, finishedAt: new Date().toISOString(), ...build, logSha256: sha(buildLog) });
    ensure(build.exitCode === 0 && !build.signal && !build.interrupted && !build.spawnError, 'Optimized build did not complete.');
    const artifact = optimizedArtifact(buildLog.toString('utf8'), root);
    binary = await realpath(artifact.executable);
    const env = await nativeEnvironment({ root, cwd: root, home: homedir(), platform: platform(), environment: process.env });
    const target = await realpath(env.CARGO_TARGET_DIR);
    const binaryRel = relative(target, binary);
    ensure(!binaryRel.startsWith('..') && !binaryRel.startsWith('/') && binaryRel.split('/').includes('release') && basename(dirname(binary)) === 'examples', 'Cargo artifact is outside the configured release example tree.');
    binarySha256 = await fileHash(binary);
    const afterBuild = await sourceSnapshot(root);
    await writeNew(join(output, 'source-after-build.json'), afterBuild);
    unchanged(before, afterBuild);
    ensure(await available(temporary) >= BigInt(12 * GIB), 'Less than 12 GiB remains before the fixture run.');
    const command = ['/usr/bin/env', 'CODESWITCH_VERIFY_MIXED_PERFORMANCE=1', '/usr/bin/time', '-l', binary, '--output', fixture];
    await writeNew(join(output, 'run-start.json'), { startedAt: new Date().toISOString(), artifact, binary, binarySha256, command, sourceSha256: before.sha256, fixturePath: fixture });
    report('Running unchanged 10,000-event workload');
    const run = await runCommand(command, { root, logPath: join(output, 'run.log') });
    const retained = [];
    for (const name of ['provenance.json', 'samples.jsonl', 'report.json', 'failure.json']) {
      try {
        const bytes = await bounded(join(fixture, name));
        await writeFile(join(output, name), bytes, { flag: 'wx', mode: 0o600 });
        retained.push({ original: join(fixture, name), saved: name, bytes: bytes.length, sha256: sha(bytes) });
      } catch (error) { if (error.code !== 'ENOENT') throw error; }
    }
    await writeNew(join(output, 'run.json'), { ...run, finishedAt: new Date().toISOString(), logSha256: await fileHash(join(output, 'run.log')), retained, fixturePath: fixture, retention: 'Synthetic database and Git repository remain at the original path; no cleanup was performed.' });
    ensure(run.exitCode === 0 && !run.signal && !run.interrupted && !run.spawnError, 'Fixture did not complete successfully; original partial evidence retained.');
    const provenance = JSON.parse(await bounded(join(output, 'provenance.json')));
    auditProvenance(provenance, before, binarySha256);
    const rows = (await bounded(join(output, 'samples.jsonl'))).toString('utf8').trimEnd().split('\n').map(line => JSON.parse(line));
    const audit = auditSamples(JSON.parse(await bounded(join(output, 'report.json'))), rows);
    await writeNew(join(output, 'audit.json'), audit);
    ensure(audit.passed, 'Optimized native thresholds not met.');
    result = { status: 'passed', audit, limitations };
  } catch (error) { result.reason = error.message; }
  try {
    const after = await sourceSnapshot(root);
    await writeNew(join(output, 'source-after.json'), after);
    ensure(before, 'No original source snapshot.');
    unchanged(before, after);
    result.sourceStable = true;
    if (binary) ensure(binarySha256 && await fileHash(binary) === binarySha256, 'Benchmark artifact changed after build.');
  } catch (error) { result.status = 'failed'; result.integrityError = error.message; result.sourceStable = false; }
  await writeNew(join(output, 'result.json'), { ...result, finishedAt: new Date().toISOString(), fixturePath: fixture ?? null, binarySha256: binarySha256 ?? null });
  return result;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  ensure(args.length === 2 && args[0] === '--output', 'Usage: node scripts/mixed-performance.mjs --output docs/verification/NEW_DIRECTORY');
  const result = await runPerformance({ output: args[1], report: message => process.stdout.write(`${message}\n`) });
  process.stdout.write(`Optimized native qualification: ${result.status}\n`);
  process.exitCode = result.status === 'passed' ? 0 : 1;
}
