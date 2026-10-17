// Disabled compile-only preparation. The lead owns the later approved window and cleanup.
import { createHash } from 'node:crypto';
import { closeSync, existsSync, fsyncSync, openSync, writeFileSync } from 'node:fs';
import { mkdir, readFile, realpath } from 'node:fs/promises';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
import { sourceSnapshot, unchanged, validateSnapshot } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output = `${root}/docs/verification/product-completion-20261008/baseline-sequence-20261017/loopback-prerequisite176/window`;
const previous = 'docs/verification/product-completion-20261008/baseline-candidate172';
const priorFence = `${root}/target/completion172/active-native`;
const target = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const command = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-runner', '--test', 'egress_canary', '--no-run', '--offline', '--locked', '--message-format=json-render-diagnostics'];
const expectedTests = ['genuine_local_positive_controls_repeat_every_route_after_self_exec', 'distinct_loopback_guard_requires_successful_positive_controls_before_route_denials'];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const json = value => `${JSON.stringify(value, null, 2)}\n`;
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const assert = (value, message) => { if (!value) throw Error(message); };
function durableNew(name, value) {
  const fd = openSync(`${output}/${name}`, 'wx', 0o600);
  try { writeFileSync(fd, json(value)); fsyncSync(fd); } finally { closeSync(fd); }
  const directory = openSync(output, 'r');
  try { fsyncSync(directory); } finally { closeSync(directory); }
}
async function evidence(path) { const bytes = await readFile(path); return { path: String(path), bytes: bytes.length, sha256: hash(bytes) }; }
async function pinned(path, digest) {
  assert(typeof digest === 'string' && /^[a-f0-9]{64}$/.test(digest), `Missing actual evidence pin: ${path}`);
  const bytes = await readFile(resolve(root, path));
  assert(hash(bytes) === digest, `Changed evidence: ${path}`); return bytes;
}
const configPath = resolve(dirname(fileURLToPath(import.meta.url)), process.argv[2] ?? 'configuration-v2.json');
const configBytes = await readFile(configPath), config = JSON.parse(configBytes);
assert(config.prepareEnabled === true, 'Disabled preparation: actual final172 evidence and lead activation required.');
assert(process.argv.length <= 3, 'Use prepare176-v2.mjs [reviewed-configuration.json].');
const controller = new AbortController(), interruptSignals = [];
const onInt = () => { interruptSignals.push('SIGINT'); controller.abort(); };
const onTerm = () => { interruptSignals.push('SIGTERM'); controller.abort(); };
process.on('SIGINT', onInt); process.on('SIGTERM', onTerm);
let build, source, fatalError, outputCreated = false;
try {
  assert(!existsSync(priorFence), 'Original172 activity fence remains.');
  assert(typeof process.getuid === 'function' && process.getuid() !== 0, 'Compile only as the normal user.');
  assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1' && process.env.CARGO_TARGET_DIR === target, 'Use the existing single-job offline internal Cargo target.');
  const launchPath = 'target/completion176/launch.json';
  const launchBytes = await pinned(launchPath, config.launchRecordSha256), launch = JSON.parse(launchBytes);
  assert(launch.kind === 'loopback176 preparation prerequisites', 'Wrong launch kind.');
  for (const key of ['final172Settled', 'soleNativeLane', 'sourceFrozen', 'noConcurrentHeavyFrontend']) assert(launch[key] === true, `Missing prerequisite: ${key}`);
  const currentInputs = [];
  for (const [path, digest] of Object.entries(config.currentInputs)) {
    const bytes = await pinned(path, digest); currentInputs.push({ path, bytes: bytes.length, sha256: hash(bytes) });
  }
  const testSource = await pinned('crates/runner/tests/egress_canary.rs', config.currentInputs['crates/runner/tests/egress_canary.rs']);
  const names = [...testSource.toString('utf8').matchAll(/#\[test\]\s*fn\s+(\w+)/g)].map(match => match[1]);
  assert(same(names, expectedTests), 'Exact two-test source selection changed.');
  const accepted = JSON.parse(await pinned('docs/verification/product-completion-20261008/integrated-native-attempt171/source-after.json', config.accepted171.sourceAfterSha256));
  validateSnapshot(accepted);
  assert(accepted.sha256 === '7cc573269367f58f9549a79ede9073b7c9466e2a0361ce445e7b2167bb2971ab' && accepted.identitySha256 === '8abe41dce73ceb4035350cb413bbffa82473665d941a7008485562c311647394' && accepted.inputs.length === 2314, 'Accepted171 source identity differs.');
  const predecessor = {}; // Original failed172 remains failed; only independently settled custody permits this separate preparation.
  for (const name of ['source-before.json', 'source-after.json', 'result.json', 'checks.json', 'native.result.json', 'final-process-observation.json', 'settlement.json']) {
    predecessor[name] = JSON.parse(await pinned(`${previous}/${name}`, config.final172[name]));
  }
  const outer = JSON.parse(await pinned('target/completion172/outer-result.json', config.final172['outer-result.json']));
  const before = predecessor['source-before.json'], after = predecessor['source-after.json'];
  validateSnapshot(before); validateSnapshot(after); unchanged(before, after); unchanged(accepted, after);
  const result = predecessor['result.json'], checks = predecessor['checks.json'], native = predecessor['native.result.json'], settled = predecessor['settlement.json'];
  assert(result.schema === 1 && result.status === 'failed' && result.sourceStable === true && result.interrupted === false && result.recoveryRequired === true && typeof result.finishedAt === 'string' && result.checksPath === `${previous}/checks.json`, 'Original failed172 source/recovery outcome differs.');
  assert(same(outer.result, result) && !outer.error && outer.interrupted === false && same(outer.signals, []), 'Final172 outer outcome is unknown or interrupted.');
  const suiteNames = ['format', 'clippy', 'msrv', 'native', 'packaging', 'typecheck', 'frontend', 'ide-services', 'editor-browser', 'build'];
  assert(Array.isArray(checks) && checks.length === 11 && same(checks.slice(0, 10).map(check => check.name), suiteNames), 'Final172 check selection differs.');
  const expectedExits = [0, 0, 0, 101, 0, 0, 0, 0, 70];
  for (const [index, check] of checks.slice(0, 9).entries()) assert(check.status === (expectedExits[index] === 0 ? 'passed' : 'failed') && check.exitCode === expectedExits[index] && check.interrupted === false && check.signal === null && !check.spawnError && !check.processOutcomeUnknown, 'Final172 completed suite outcome differs or is unknown.');
  assert(same(checks[9], { name: 'build', command: ['pnpm', 'build'], scope: 'Desktop frontend production build; no signed application is produced', status: 'not-run', reason: 'Browser fixture ownership is unresolved; reconcile retained owner evidence before another suite.' }), 'Original172 build must remain exactly not-run.');
  assert(same(checks[8].command, ['pnpm', 'test:editor-browser']), 'Original172 browser command differs.');
  assert(same(native, checks[3]) && native.exitCode === 101 && same(native.command, ['node', 'scripts/native.mjs', 'cargo', 'test', '--workspace', '--no-fail-fast', '--locked', '--', '--test-threads=1']), 'Original172 native result differs or lacks a known terminal exit.');
  const nativeLog = await pinned(`${previous}/native.log`, config.final172['native.log']);
  assert(native.evidence.length === 1 && native.evidence[0].path === `${previous}/native.log` && native.evidence[0].sha256 === hash(nativeLog) && same(native.nativeResults, { summaries: 50, passed: 6199, failed: 7, ignored: 23, failedSummaries: 3, valid: false }), 'Original172 native log/outcomes differ.');
  const observedOwners = predecessor['final-process-observation.json'];
  assert(observedOwners.psExit === 0 && same(observedOwners.matches, []) && same(observedOwners.signalsSent, []) && observedOwners.originalGroup === 63650 && observedOwners.recordedOwnerIds.includes(62667), 'Original172 independent owner observation differs.');
  const recovery = settled.browserRecovery;
  assert(recovery?.status === 'settled' && recovery.originalRecoveryRequired === true && recovery.buildRemainsNotRun === true && recovery.actualChildPid === 62667 && recovery.actualParentPid === 62666 && recovery.noBrowserOrServerAcquired === true, 'Original172 browser recovery is not explicitly settled.');
  assert(recovery.reportPath === `${previous}/browser-failure/report.json` && recovery.reportSha256 === config.final172['browser-failure/report.json'] && recovery.ownerResultPath === `${previous}/browser-failure/owner-result.json` && recovery.ownerResultSha256 === config.final172['browser-failure/owner-result.json'], 'Browser recovery evidence identities differ.');
  const browserReport = JSON.parse(await pinned(recovery.reportPath, recovery.reportSha256));
  const browserOwner = JSON.parse(await pinned(recovery.ownerResultPath, recovery.ownerResultSha256));
  assert(browserReport.status === 'failed' && browserReport.passed === false && browserReport.incomplete === true && browserReport.harnessError.startsWith("Error: Cannot find module 'playwright'\n") && browserReport.cleanup?.outcome === 'settled' && same(browserReport.cleanup.resources, []) && browserReport.cleanup.pendingOperations === 0 && same(browserReport.phases, []) && same(browserReport.bootstrap.map(row => row.stage), ['source_capture_started', 'source_capture_completed']) && browserReport.source?.beforeRecorded === true && browserReport.source.sha256 === after.sha256 && browserReport.source.identitySha256 === after.identitySha256, 'Original browser failure/empty cleanup/source evidence differs.');
  assert(browserOwner.status === 'failed' && browserOwner.incomplete === true && browserOwner.childPid === 62667 && browserOwner.childClosed === true && browserOwner.exitCode === 1 && browserOwner.signal === null && browserOwner.interrupted === false && same(browserOwner.signals, []), 'Original browser child terminal evidence differs.');
  const integrity = checks[10];
  assert(integrity.name === 'Source identity remained unchanged' && integrity.status === 'passed' && integrity.evidence.some(item => item.path === `${previous}/source-before.json` && item.sha256 === config.final172['source-before.json']) && integrity.evidence.some(item => item.path === `${previous}/source-after.json` && item.sha256 === config.final172['source-after.json']), 'Final172 source integrity evidence differs.');
  assert((checks.every(check => check.status === 'passed') ? 'passed' : 'failed') === result.status, 'Final172 aggregate outcome differs.');
  assert(settled.actualOuterSession === 71041 && settled.actualOuterExit === 1 && settled.sourceStable === true && settled.sourceSha256 === after.sha256 && settled.sourceIdentitySha256 === after.identitySha256 && settled.processObservation?.psExit === 0 && same(settled.processObservation.matches, []), 'Actual original172 outer/independent owner settlement missing.');
  assert(!controller.signal.aborted && !existsSync(priorFence), 'Interrupted or original172 active before output creation.');
  assert(await realpath(dirname(output)) === dirname(output), 'Evidence parent must be canonical.');
  await mkdir(output, { mode: 0o700 }); outputCreated = true; // Exclusive: never reuse an attempt.
  await mkdir(`${output}/active-native`, { mode: 0o700 }); // Parent retains through window/cleanup settlement.
  durableNew('prepare-owner.json', { at: new Date().toISOString(), pid: process.pid, ppid: process.ppid, scope: 'Compile only; no host change or authorization action exists in this script.', activityFenceRetained: true });
  durableNew('prepare-script.json', await evidence(new URL(import.meta.url)));
  durableNew('configuration.json', config);
  durableNew('prepare-preflight.json', { launchPath, launchSha256: hash(launchBytes), launch, configurationSha256: hash(configBytes), predecessorPins: config.final172, predecessorStatus: result.status, currentInputs, command, expectedTests, qualificationAccepted: false });
  assert(!controller.signal.aborted && !existsSync(priorFence), 'Interrupted or original172 active before build.');
  durableNew('build.started.json', { command, at: new Date().toISOString(), ownerPid: process.pid });
  const outcome = await runCommand(command, { root, logPath: `${output}/build.log`, signal: controller.signal });
  const log = await readFile(`${output}/build.log`);
  const known = Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0 && !outcome.signal && !outcome.interrupted && !outcome.spawnError && !outcome.processOutcomeUnknown;
  build = { command, ...outcome, logBytes: log.length, logSha256: hash(log), complete: known && outcome.exitCode === 0 };
  durableNew('build.result.json', build);
  assert(build.complete && !controller.signal.aborted, 'Compile failed/incomplete; no host change was attempted.');
  const records = log.toString('utf8').split('\n').flatMap(line => { try { return [JSON.parse(line)]; } catch { return []; } });
  const selected = records.filter(x => x.reason === 'compiler-artifact' && x.target?.name === 'egress_canary' && x.target.kind?.includes('test') && x.profile?.test === true && typeof x.executable === 'string');
  const helpers = records.filter(x => x.reason === 'compiler-artifact' && x.target?.name === 'codeswitch-runner' && x.target.kind?.includes('bin') && typeof x.executable === 'string');
  assert(selected.length === 1 && helpers.length === 1, 'Exact test/helper executable identity was not retained by Cargo.');
  const executables = [];
  for (const artifact of [selected[0], helpers[0]]) {
    const path = await realpath(artifact.executable);
    assert(path.startsWith(`${target}/`), 'Unexpected executable outside the fixed internal target.');
    executables.push({ role: artifact === selected[0] ? 'test' : 'helper', ...await evidence(path) });
  }
  durableNew('executables.json', executables);
  source = await sourceSnapshot(root);
  durableNew('source-before.json', source); // After compile, before any later parent-owned host window.
  validateSnapshot(source); unchanged(after, source);
  assert(!controller.signal.aborted && !existsSync(priorFence), 'Interrupted or original172 active after capture.');
} catch (error) { fatalError = error.message; }
finally {
  try {
    if (outputCreated) {
      const result = { kind: 'loopback176 prepare result', at: new Date().toISOString(), status: !fatalError && !controller.signal.aborted ? 'prepared' : 'failed-or-incomplete', interrupted: controller.signal.aborted, interruptSignals, ...(fatalError ? { fatalError } : {}), build: build ?? { status: existsSync(`${output}/build.started.json`) ? 'incomplete' : 'not-run' }, sourceSha256: source?.sha256 ?? null, sourceIdentitySha256: source?.identitySha256 ?? null, aliasAttempted: false, testsExecuted: false, activityFenceRetained: true, qualificationAccepted: false, limitation: 'Compile-only evidence. Lead must retain actual outer exit, independently settle build owners, recheck source/executables before later dispatch and separately settle the approved host window/cleanup before clearing its fence.' };
      durableNew('prepare.result.json', result);
      process.exitCode = result.status === 'prepared' ? 0 : 1;
      process.stdout.write(`${result.status}\n`);
    } else { process.exitCode = 1; process.stderr.write(`Preflight refused: ${fatalError ?? 'Interrupted'}\n`); }
  } catch (publicationError) {
    process.exitCode = 1;
    process.stderr.write(`Final evidence publication failed; original window remains unresolved: ${publicationError.message}\n`);
  } finally {
    process.removeListener('SIGINT', onInt); process.removeListener('SIGTERM', onTerm);
  }
}
