// Preparation only: direct execution of already-built157 tests, never Cargo.
import { createHash } from 'node:crypto';
import { spawn } from 'node:child_process';
import { createReadStream } from 'node:fs';
import { lstat, mkdir, open, readFile, realpath, rmdir, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { freemem, loadavg } from 'node:os';
import { sourceSnapshot, unchanged } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';

const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const reference = `${root}/docs/verification/product-completion-20261008/baseline-candidate157`;
const output = `${root}/docs/verification/product-completion-20261008/diagnostic-native-attempt158-drift-followup1`;
const target = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const binary = `${target}/debug/deps/codeswitch_orchestrator-215471f29cbe98bd`;
const helper = `${target}/aarch64-apple-darwin/debug/codeswitch-runner`;
const cwd = `${root}/crates/orchestrator`;
const sourceHash = '228145bc858d799e3c3f5498be207836b43d97b99ad456191de18b5b654e24ae';
const sourceIdentity = '34052b92bf0b6f2cbaaa12c6a2264b0c952ed018043cfb28063f1667af8537a0';
const startup = 'ordinary_history::append::send_origin::startup::tests::';
const cases = [
  ['project-legacy', 'service::projects::tests::pre_inventory_catalog_ack_recovers_unchanged_without_reclassifying_legacy_rows', 600],
  ['project-capacity', 'service::projects::tests::registration_validates_directory_and_capacity_without_creating_files', 1800],
  ['startup-batch', `${startup}output_tests::genuine_native_batch_publishes_format_two_and_lost_ack_never_releases_or_recreates_it`, 600],
  ['startup-frame', `${startup}output_tests::native_frame_source_freezes_exact_input_and_rejects_crossed_original_receipts_without_release`, 600],
  ['startup-bookkeeping', `${startup}output_tests::only_the_same_live_batch_can_prepare_original_bookkeeping`, 600],
  ['startup-stop', `${startup}responses_tests::original_stop_closes_retained_local_tls_and_foreign_control_cannot_substitute`, 600],
  ['startup-revocation', `${startup}responses_tests::responses_input_revocation_or_replaced_transmission_cannot_reuse_armed_listener`, 600],
  ['startup-cleanup', `${startup}retained_cleanup_tests::successful_negative_cleanup_keeps_original_after_account_or_core_revocation`, 600],
  ['startup-drift', `${startup}same_process_account_or_configuration_drift_retains_stage_and_sends_no_frame`, 600],
  ['decision-concurrency', 'supervisor_instructions::tests::concurrent_exact_decision_commands_commit_one_original_record', 600],
].map(([id, name, seconds]) => ({ id, name, externalCeilingMs: seconds * 1000 })).filter(test => test.id === 'startup-drift');
const json = value => `${JSON.stringify(value, null, 2)}\n`;
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const writeNew = (path, value) => writeFile(path, json(value), { flag: 'wx', mode: 0o600 });
const readJson = async path => JSON.parse(await readFile(path, 'utf8'));
const now = () => new Date().toISOString();
const self = fileURLToPath(import.meta.url);
const exists = async path => {
  try { await lstat(path); return true; }
  catch (error) { if (error.code === 'ENOENT') return false; throw error; }
};
async function identity(path) {
  const s = await lstat(path, { bigint: true });
  if (!s.isFile() || s.isSymbolicLink() || !(s.mode & 0o111n)) throw Error('Expected regular executable');
  if (await realpath(path) !== path) throw Error('Executable path must be canonical');
  return Object.fromEntries(['dev', 'ino', 'mode', 'size', 'mtimeNs', 'ctimeNs'].map(k => [k, s[k].toString()]));
}
const equal = (a, b) => JSON.stringify(a) === JSON.stringify(b);
async function hashExecutable(path) {
  const before = await identity(path);
  const h = createHash('sha256');
  for await (const part of createReadStream(path, { highWaterMark: 1024 * 1024 })) h.update(part);
  const after = await identity(path);
  if (!equal(before, after)) throw Error('Executable changed while hashing');
  return { path, identity: after, sha256: h.digest('hex') };
}
function validateLaunch(p) {
  for (const key of ['full157Closed', 'soleNativeLane', 'priorChildrenSettled', 'noSourceIntegrationSince157', 'runtimeEnvironmentReviewed']) {
    if (p[key] !== true) throw Error(`Lead precondition missing: ${key}`);
  }
  if (!/^[a-f0-9]{64}$/.test(p.binarySha256 ?? '') || !/^[a-f0-9]{64}$/.test(p.helperSha256 ?? '')) throw Error('Expected binary/helper hashes required');
  if (!p.environment || Object.keys(p.environment).some(k => !['PATH', 'CARGO_TARGET_DIR', 'CARGO_NET_OFFLINE', 'CARGO_BUILD_JOBS', 'MACOSX_DEPLOYMENT_TARGET', 'CODESWITCH_RUNNER_TEST_HELPER', 'CARGO_MANIFEST_DIR', 'CARGO_MANIFEST_PATH', 'DYLD_FALLBACK_LIBRARY_PATH'].includes(k))) throw Error('Only reviewed runtime environment keys are supported');
  const required = { CARGO_TARGET_DIR: target, CARGO_NET_OFFLINE: 'true', CARGO_BUILD_JOBS: '1', MACOSX_DEPLOYMENT_TARGET: '14.0', CODESWITCH_RUNNER_TEST_HELPER: helper, CARGO_MANIFEST_DIR: cwd, CARGO_MANIFEST_PATH: `${cwd}/Cargo.toml` };
  for (const [key, value] of Object.entries(required)) if (p.environment[key] !== value) throw Error(`Required runtime environment mismatch: ${key}`);
  if (typeof p.environment.PATH !== 'string' || !p.environment.PATH.startsWith('/Users/suryasriramduvvuri/.cargo/bin:')) throw Error('Original native wrapper PATH prefix required');
  if (Object.values(p.environment).some(v => typeof v !== 'string' || !v || v.includes('\0'))) throw Error('Invalid environment value');
}
async function init(launchPath) {
  if (!launchPath) throw Error('init requires the lead launch-record path');
  const launch = await readJson(launchPath); validateLaunch(launch);
  const final157 = await readJson(`${reference}/result.json`);
  if (!final157.finishedAt || final157.sourceStable !== true) throw Error('Completed source-stable157 result required; success is not required');
  const before157 = await readJson(`${reference}/source-before.json`);
  const after157 = await readJson(`${reference}/source-after.json`);
  unchanged(before157, after157);
  if (before157.sha256 !== sourceHash || before157.identitySha256 !== sourceIdentity) throw Error('Unexpected157 reference source');
  if (await realpath(dirname(output)) !== dirname(output)) throw Error('Evidence parent must be canonical');
  await mkdir(output, { mode: 0o700 });
  await writeNew(`${output}/launch-record.json`, launch);
  await writeFile(`${output}/harness.mjs`, await readFile(self), { flag: 'wx', mode: 0o600 });
  const source = await sourceSnapshot(root); unchanged(before157, source);
  await writeNew(`${output}/source-before.json`, source);
  const executables = { binary: await hashExecutable(binary), helper: await hashExecutable(helper) };
  if (executables.binary.sha256 !== launch.binarySha256 || executables.helper.sha256 !== launch.helperSha256) throw Error('Executable differs from lead frozen hash');
  await writeNew(`${output}/plan.json`, {
    schema: 1, createdAt: now(), sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256,
    harnessSha256: sha(await readFile(self)), launchRecordSha256: sha(await readFile(`${output}/launch-record.json`)), referenceResultSha256: sha(await readFile(`${reference}/result.json`)), executables, cases,
    launchMode: 'Direct existing test binary, crate cwd, one independently invoked exact test at a time; no Cargo or compilation.',
    executionBoundary: 'Root invokes each case only after checking the previous result and owned-child settlement. No automatic next case, retries, background polling or approval loop.',
    limits: ['External ceilings only recover hangs and never alter in-test deadlines.', 'Direct child close and empty process group do not prove separately grouped/reparented descendant settlement.', 'No compiled runtime or provider is qualified by these diagnostics.', 'Cargo runtime environment is reconstructed from reviewed wrapper/fixture requirements; full historical inherited environment was not captured.'],
  });
  process.stdout.write('Initialized diagnostic158; no test executed. Invoke one case explicitly.\n');
}
async function loadPlan(checkExecutables = true) {
  const plan = await readJson(`${output}/plan.json`);
  if (plan.harnessSha256 !== sha(await readFile(self))) throw Error('Harness drift; use the frozen harness');
  if (!equal(plan.cases, cases) || plan.sourceSha256 !== sourceHash || plan.sourceIdentitySha256 !== sourceIdentity) throw Error('Frozen diagnostic scope/source plan drift');
  if (plan.launchRecordSha256 !== sha(await readFile(`${output}/launch-record.json`))) throw Error('Launch environment/identity record drift');
  if (await exists(`${output}/result.json`)) throw Error('Diagnostics already finalized');
  if (checkExecutables) for (const value of Object.values(plan.executables)) if (!equal(value.identity, await identity(value.path))) throw Error('Executable identity changed; stop before another test');
  return plan;
}
function groupAfterClose(pid) {
  if (!Number.isSafeInteger(pid) || pid <= 1) return { state: 'unknown', reason: 'No confirmed child group' };
  try { process.kill(-pid, 0); return { state: 'present', reason: 'At least one process remains in the dedicated group' }; }
  catch (error) { return error.code === 'ESRCH' ? { state: 'absent' } : { state: 'unknown', errorCode: error.code ?? 'UNKNOWN' }; }
}
async function executeCase(test, log, onSpawn) {
  const launch = await readJson(`${output}/launch-record.json`); validateLaunch(launch);
  const args = [test.name, '--exact', '--nocapture', '--test-threads=1'];
  await log.write(json({ command: [binary, ...args], cwd, externalCeilingMs: test.externalCeilingMs, environment: launch.environment }));
  const child = spawn(binary, args, { cwd, env: { ...process.env, ...launch.environment }, detached: true, shell: false, stdio: ['ignore', log.fd, log.fd] });
  const started = process.hrtime.bigint();
  let closed = false, timedOut = false, parentInterrupted = false, spawnError, terminal;
  const signalAttempts = [];
  const signalChild = signal => {
    if (closed || !child.pid) return;
    signalAttempts.push({ at: now(), signal, pid: child.pid, accepted: child.kill(signal) });
  };
  let grace, finalWait, recoveryStarted = false, beginRecovery;
  const forward = () => { parentInterrupted = true; beginRecovery(); };
  const completion = new Promise(resolve => {
    child.once('error', error => { spawnError = error.code ?? 'SPAWN_ERROR'; });
    child.once('close', (exitCode, signal) => { closed = true; resolve({ exitCode, signal, directChildClosed: true }); });
    beginRecovery = () => {
      if (recoveryStarted || closed) return;
      recoveryStarted = true;
      signalChild('SIGTERM');
      grace = setTimeout(() => {
        signalChild('SIGKILL');
        finalWait = setTimeout(() => {
          child.unref();
          resolve({ exitCode: null, signal: null, directChildClosed: false });
        }, 10000);
      }, 5000);
    };
    terminal = setTimeout(() => { timedOut = true; beginRecovery(); }, test.externalCeilingMs);
  });
  process.on('SIGINT', forward); process.on('SIGTERM', forward);
  let childEvidenceError;
  try { await onSpawn({ pid: child.pid ?? null, createdProcessGroupId: child.pid ?? null, spawnedAt: now(), directOnlySignals: true }); }
  catch (error) { childEvidenceError = error.code ?? 'CHILD_EVIDENCE_WRITE_FAILED'; beginRecovery(); }
  const outcome = await completion;
  clearTimeout(terminal); clearTimeout(grace); clearTimeout(finalWait);
  process.off('SIGINT', forward); process.off('SIGTERM', forward);
  return { ...outcome, pid: child.pid ?? null, timedOut, parentInterrupted, spawnError: spawnError ?? null, childEvidenceError: childEvidenceError ?? null, signalAttempts, durationMs: Number((process.hrtime.bigint() - started) / 1000000n), processGroup: outcome.directChildClosed ? groupAfterClose(child.pid) : { state: 'unknown' } };
}
function results(bytes, test, outcome) {
  const text = bytes.toString('utf8');
  const summaries = [...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; \d+ measured; \d+ filtered out; finished in [^\r\n]+$/gm)].map(m => ({ result: m[1], passed: Number(m[2]), failed: Number(m[3]), ignored: Number(m[4]) }));
  const named = text.includes(`\ntest ${test.name} ... `);
  // A helper invocation can print a completed zero-test summary. Retain those
  // without mistaking them for an additional primary test result.
  const nonempty = summaries.filter(v => v.passed + v.failed + v.ignored > 0);
  const primary = nonempty.length === 1 ? nonempty[0] : null;
  const completeExact = named && primary !== null && primary.passed + primary.failed === 1 && primary.ignored === 0;
  let status = 'incomplete';
  if (!outcome.timedOut && !outcome.parentInterrupted && outcome.directChildClosed && !outcome.signal && !outcome.spawnError && !outcome.childEvidenceError && outcome.processGroup.state === 'absent' && completeExact) {
    status = outcome.exitCode === 0 && primary.result === 'ok' && primary.passed === 1 ? 'passed' : 'failed';
  }
  return { status, completeExact, summaries, primarySummary: primary, zeroTestSummaries: summaries.filter(v => v.passed + v.failed + v.ignored === 0).length, exactNamedCaseSeen: named };
}
async function oneCase(id) {
  const plan = await loadPlan(false);
  const test = plan.cases.find(v => v.id === id);
  if (!test) throw Error('Select one exact planned case ID');
  const index = plan.cases.findIndex(v => v.id === id);
  for (const previous of plan.cases.slice(0, index)) if (!await exists(`${output}/${previous.id}.result.json`)) throw Error('Earlier selected case not recorded; retain declared order');
  if (await exists(`${output}/${id}.started.json`)) throw Error('Case already attempted; automatic retry is forbidden');
  await mkdir(`${output}/active-case`, { mode: 0o700 });
  const startedAt = now();
  await writeNew(`${output}/${id}.started.json`, { ...test, startedAt, phase: 'prelaunch verification; no child yet', cwd, command: [binary, test.name, '--exact', '--nocapture', '--test-threads=1'], host: { loadAverage: loadavg(), freeMemoryBytes: freemem() } });
  try {
    const current = { binary: await identity(binary), helper: await identity(helper) };
    for (const key of ['binary', 'helper']) if (!equal(current[key], plan.executables[key].identity)) throw Error('Executable identity drift before launch');
    const source = await sourceSnapshot(root);
    await writeNew(`${output}/${id}.source-prelaunch.json`, source);
    unchanged(await readJson(`${output}/source-before.json`), source);
    // Source/toolchain work finishes before the test or its operational timer starts.
    await writeNew(`${output}/${id}.prelaunch.json`, { verifiedAt: now(), sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256, executableIdentities: current, testStarted: false });
  } catch (error) {
    await writeNew(`${output}/${id}.result.json`, { ...test, startedAt, finishedAt: now(), status: 'incomplete', phase: 'prelaunch blocked', error: error.message, childStarted: false, activityFenceRetained: true });
    process.stdout.write(`${id}: blocked before launch; activity fence retained\n`);
    process.exitCode = 2;
    return;
  }
  const log = await open(`${output}/${id}.log`, 'wx', 0o600);
  let outcome;
  try { outcome = await executeCase(test, log, value => writeNew(`${output}/${id}.child.json`, value)); }
  finally { await log.sync(); await log.close(); }
  const bytes = await readFile(`${output}/${id}.log`);
  const record = { ...test, startedAt, finishedAt: now(), ...outcome, ...results(bytes, test, outcome), logSha256: sha(bytes), logBytes: bytes.length, logFinal: false, logDigestMeaning: 'Observed bytes at direct-child return; separately grouped child/descriptor settlement is lead-owned.', descendantsSettled: 'not-established-by-this-runner', furtherCase: 'No automatic continuation; root must verify prior owned-child settlement before invoking another case.' };
  await writeNew(`${output}/${id}.result.json`, record);
  if (outcome.directChildClosed && outcome.processGroup.state === 'absent' && !outcome.timedOut && !outcome.parentInterrupted && !outcome.signal && !outcome.spawnError && !outcome.childEvidenceError && record.completeExact && !(id.startsWith('startup-') && record.status !== 'passed')) await rmdir(`${output}/active-case`);
  // Retain the fence on timeout, abnormal/incomplete output, surviving group,
  // or failed startup: provider helpers use independent process groups.
  // Lead recovery must preserve a settlement record before removing that fence.
  process.stdout.write(`${id}: ${record.status}; no next case launched\n`);
  process.exitCode = record.status === 'passed' ? 0 : record.status === 'failed' ? 1 : 2;
}
async function finish() {
  const plan = await loadPlan(false);
  if (await exists(`${output}/active-case`)) throw Error('Activity fence retained; root must establish and separately record settlement before finalization');
  const outcomes = [], notRun = [], finalCaseEvidence = [];
  for (const test of plan.cases) {
    if (await exists(`${output}/${test.id}.result.json`)) {
      const original = await readJson(`${output}/${test.id}.result.json`);
      outcomes.push(original); // Never rewrite the original case observation.
      if (typeof original.logSha256 === 'string') {
        try {
          const bytes = await readFile(`${output}/${test.id}.log`);
          const digest = sha(bytes);
          finalCaseEvidence.push({ id: test.id, readAt: now(), finalLogSha256: digest, finalLogBytes: bytes.length, originalLogSha256: original.logSha256, originalLogBytes: original.logBytes, stable: digest === original.logSha256 && bytes.length === original.logBytes });
        } catch (error) {
          finalCaseEvidence.push({ id: test.id, readAt: now(), stable: false, error: error.code ?? 'FINAL_LOG_READ_FAILED' });
        }
      } else finalCaseEvidence.push({ id: test.id, stable: null, reason: 'No completed child/log observation, such as a blocked prelaunch.' });
    } else notRun.push(test.id);
  }
  await writeNew(`${output}/final-case-evidence.json`, finalCaseEvidence);
  const evidenceStable = finalCaseEvidence.every(v => v.stable === true);
  const after = await sourceSnapshot(root);
  await writeNew(`${output}/source-after.json`, after);
  let sourceStable = true, sourceError;
  try { unchanged(await readJson(`${output}/source-before.json`), after); }
  catch (error) { sourceStable = false; sourceError = error.message; }
  const executables = { binary: await hashExecutable(binary), helper: await hashExecutable(helper) };
  const executableStable = equal(plan.executables, executables);
  await writeNew(`${output}/executables-after.json`, executables);
  const result = { schema: 1, finishedAt: now(), sourceStable, sourceError, executableStable, evidenceStable, status: !evidenceStable ? 'evidence-unstable-or-incomplete' : sourceStable && executableStable && !notRun.length && outcomes.every(v => v.status === 'passed') ? 'passed' : 'incomplete-or-failed', outcomes, finalCaseEvidence, notRun, scope: 'Exact diagnostic cases only; not a completed qualification run or installed acceptance.', descendantsSettled: 'Lead-owned per-case verification; never inferred from direct child/group absence.' };
  await writeNew(`${output}/result.json`, result);
  process.stdout.write(`diagnostic158: ${result.status}\n`);
  process.exitCode = result.status === 'passed' ? 0 : 1;
}
const [mode, value, ...extra] = process.argv.slice(2);
if (extra.length) throw Error('Usage: native158.mjs init launch-record.json | case exact-id | finish');
if (mode === 'init') await init(value);
else if (mode === 'case') await oneCase(value);
else if (mode === 'finish' && value === undefined) await finish();
else throw Error('Usage: native158.mjs init launch-record.json | case exact-id | finish');
