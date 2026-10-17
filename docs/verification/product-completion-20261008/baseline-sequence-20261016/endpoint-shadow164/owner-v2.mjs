// BASE-03: disabled run-only preparation; compiled source/binary already preserved by lead.
import { spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { closeSync, constants, lstatSync, mkdirSync, openSync, readFileSync,
  realpathSync, statSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { constants as osConstants } from 'node:os';
import { performance } from 'node:perf_hooks';
import { fileURLToPath } from 'node:url';
const BASE = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/target/completion164/endpoint-shadow-feasibility';
const EVIDENCE = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/verification/product-completion-20261008/baseline-sequence-20261016/endpoint-shadow164';
const NATIVE = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/docs/verification/product-completion-20261008/integrated-native-attempt162';
const SOURCE_SHA = 'fd0087ed06ae9b435c37d6092d44019f8063c269663106e68a8946f3ee49f19e';
const BINARY_SHA = 'dc17a5bef4f6319d839ac1df8cebe44a9d3a85323c9f71d266d2b185832fe711';
const COMPILE_SHA = '297cfb03a06995a5a8abab49f04f532c05035acb7bb62de4d588af304423e626';
const LIMITS = Object.freeze({ runMs: 5000, termMs: 1000, killObservationMs: 1000 });
const json = value => `${JSON.stringify(value, null, 2)}\n`;
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const ownPath = fileURLToPath(import.meta.url);
const assert = (ok, message) => { if (!ok) throw new Error(message); };
function record(path) {
  const st = statSync(path); assert(st.isFile(), `Not a file: ${path}`);
  const bytes = readFileSync(path);
  return { path, realpath: realpathSync(path), bytes: bytes.length, sha256: digest(bytes), mode: st.mode & 0o777 };
}
function pinned(path, sha) { const value = record(path); assert(value.sha256 === sha, `Digest mismatch: ${path}`); return value; }
function exclusive(path, value) { writeFileSync(path, json(value), { flag: 'wx', mode: 0o600 }); }
function smallJson(path) { assert(statSync(path).size <= 1048576, `Oversized JSON: ${path}`); return JSON.parse(readFileSync(path, 'utf8')); }
function safeDirectory(path) {
  const st = lstatSync(path);
  assert(st.isDirectory() && !st.isSymbolicLink() && realpathSync(path) === path, `Unsafe directory: ${path}`);
  assert((st.mode & 0o077) === 0 && st.uid === process.getuid(), `Directory must be private and owned: ${path}`);
}
function freshDirectory(path) { mkdirSync(path, { mode: 0o700 }); safeDirectory(path); }
function inputs(configPath) {
  const config = smallJson(configPath);
  assert(config.schemaVersion === 1 && config.launchEnabled === true, 'Launch disabled; lead activation required');
  assert(config.review && typeof config.review.path === 'string' && config.review.path.startsWith('/') && /^[0-9a-f]{64}$/.test(config.review.sha256), 'Missing independent owner review');
  const compile = pinned(join(EVIDENCE, 'compile.json'), COMPILE_SHA);
  const compiled = smallJson(compile.path);
  assert(compiled.exitCode === 0 && compiled.sourceSha256 === SOURCE_SHA && compiled.binarySha256 === BINARY_SHA, 'Compile prerequisite not satisfied');
  const binary = pinned(join(EVIDENCE, 'shadow-feasibility'), BINARY_SHA);
  assert((binary.mode & 0o111) !== 0 && !lstatSync(binary.path).isSymbolicLink(), 'Expected compiled executable');
  return { owner: record(ownPath), config: record(configPath), review: pinned(config.review.path, config.review.sha256),
    source: pinned(join(BASE, 'shadow_feasibility.c'), SOURCE_SHA), savedSource: pinned(join(EVIDENCE, 'shadow_feasibility.c'), SOURCE_SHA),
    binary, compile, compileLogs: ['compile.stdout.log', 'compile.stderr.log'].map(name => record(join(EVIDENCE, name))),
    native162Result: pinned(join(NATIVE, 'result.json'), '8347a0a43a66e6b1c3d42733ee63a4cb511b762b2b0896c14efabe49c3a55762'),
    native162Settlement: pinned(join(NATIVE, 'settlement.json'), 'a203805f2b02ca73c8312ffe4cc126e3fd49c5b91df1ed919824f5a4e90eaf91'),
    node: record(process.execPath), nodeVersion: process.version, platform: process.platform, architecture: process.arch };
}
function validateRuntime(stdoutPath, stderrPath) {
  assert(statSync(stdoutPath).size <= 1048576 && statSync(stderrPath).size <= 1048576, 'Oversized retained diagnostic logs');
  const text = readFileSync(stdoutPath, 'utf8');
  assert(text.endsWith('\n'), 'Partial diagnostic output');
  const rows = text.trimEnd().split('\n').map(line => JSON.parse(line));
  assert(rows.length >= 2 && rows.length <= 1024, 'Invalid diagnostic record count');
  const finals = rows.filter(row => row.event === 'result');
  assert(finals.length === 1 && rows.at(-1) === finals[0], 'Expected exactly one final record at end');
  const final = finals[0];
  const observations = rows.slice(0, -1);
  assert(observations.every(row => row.event === 'observation' && typeof row.stage === 'string' &&
    Number.isInteger(row.result) && Number.isInteger(row.errno) && typeof row.expected === 'boolean'), 'Malformed observation');
  const firstFailure = observations.find(row => !row.expected) ?? null;
  const matrices = ['occupied', 'released'].map(phase => {
    const stages = [0, 1].flatMap(reuse => ['wildcard', 'loopback', 'assigned_ipv4'].map(role => `${phase}.reuse${reuse}.${role}.bind`));
    return { phase, cases: stages.map(stage => ({ stage, rows: observations.filter(row => row.stage === stage) })) };
  });
  const accepted = final.passed === true && final.occupiedPassed === 6 && final.releasedPassed === 6 &&
    final.firstFailure === '' && final.errno === 0 && final.operationResult === 0 && final.cleanupUnknown === false &&
    final.scope === 'single_process_only' && Number.isInteger(final.port) && final.port > 0 && final.port <= 65535 &&
    Number.isInteger(final.assignedIpv4HostOrder) && final.assignedIpv4HostOrder > 0 && !firstFailure &&
    matrices.every(matrix => matrix.cases.every(item => item.rows.length === 1 && item.rows[0].expected === true &&
      (matrix.phase === 'occupied' ? item.rows[0].result === -1 && item.rows[0].errno === osConstants.errno.EADDRINUSE : item.rows[0].result === 0))) &&
    statSync(stderrPath).size === 0;
  // Use this pinned macOS Node runtime's errno constant; preserve every raw C record.
  return { accepted, final, firstFailure, observations: observations.length,
    matrixCounts: matrices.map(matrix => ({ phase: matrix.phase, seen: matrix.cases.filter(item => item.rows.length === 1).length })) };
}

function ownChild(argv, stage, timeoutMs, signalState) {
  return new Promise((resolveOutcome, reject) => {
    let start = performance.now(), deadline = start + timeoutMs;
    const events = [];
    let child = null, done = false, timer = null, reason = null, phase = 'initial';
    let firstProblem = null, spawnError = null, actualExit = null, closed = false;
    let outFd = null, errFd = null;
    const event = (kind, details = {}) => events.push({ kind, elapsedMs: performance.now() - start, ...details });
    const fail = (kind, details = {}) => { if (!firstProblem) firstProblem = { kind, elapsedMs: performance.now() - start, ...details }; event(kind, details); };
    const live = () => child && child.pid !== undefined && child.exitCode === null && child.signalCode === null && !closed;
    const finish = () => {
      if (done) return; done = true; clearTimeout(timer); signalState.notify = null;
      resolveOutcome({ argv, pid: child?.pid ?? null, elapsedMs: performance.now() - start, closed, actualExit,
        firstProblem, spawnError, interruption: signalState.first, events, terminalKnown: closed && actualExit !== null,
        forced: phase !== 'initial', timedOut: reason === 'timeout' });
    };
    const schedule = (fn, at) => { clearTimeout(timer); timer = setTimeout(fn, Math.max(0, at - performance.now())); };
    const send = signal => {
      if (!live()) { event('signal_not_sent', { signal, reason: 'child no longer live or no owned handle' }); return; }
      try { event('signal_sent', { signal, accepted: child.kill(signal) }); }
      catch (error) { fail('signal_error', { signal, code: error.code ?? null }); }
    };
    const stop = why => {
      if (done || phase !== 'initial') return;
      reason = why; phase = 'term'; fail(why);
      // The prelaunch intent durably records this exact escalation. Live events stay in memory
      // so an evidence-volume stall cannot delay signalling this exact unreaped child.
      send('SIGTERM');
      const termDeadline = performance.now() + LIMITS.termMs;
      schedule(() => {
        if (done) return; phase = 'kill'; send('SIGKILL');
        schedule(() => { if (!done) { fail('terminal_observation_expired'); finish(); } }, performance.now() + LIMITS.killObservationMs);
      }, termDeadline);
    };
    try {
      outFd = openSync(join(stage, 'stdout.log'), constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY, 0o600);
      errFd = openSync(join(stage, 'stderr.log'), constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY, 0o600);
      assert(!signalState.first, 'Owner interrupted before launch');
      start = performance.now(); deadline = start + timeoutMs;
      child = spawn(argv[0], argv.slice(1), { cwd: stage, shell: false, detached: false,
        stdio: ['ignore', outFd, errFd], env: { PATH: '/usr/bin:/bin', LANG: 'C', LC_ALL: 'C',
          TMPDIR: stage } });
      event('spawn_requested', { pid: child.pid ?? null });
      child.on('spawn', () => { event('spawned'); if (signalState.first) stop('interrupted'); });
      child.on('error', error => {
        spawnError = { code: error.code ?? null, syscall: error.syscall ?? null };
        fail('child_error', spawnError);
      });
      child.on('exit', (code, signal) => { actualExit = { code, signal }; event('exit', actualExit); });
      child.on('close', (code, signal) => {
        closed = true;
        if (actualExit === null && Number.isInteger(code)) actualExit = { code, signal };
        event('close', { code, signal });
        if (performance.now() >= deadline && phase === 'initial') { reason = 'timeout'; fail('timeout'); }
        finish();
      });
      signalState.notify = () => stop('interrupted');
      schedule(() => stop('timeout'), deadline);
      if (signalState.first) stop('interrupted');
    } catch (error) {
      if (child) { fail('owner_launch_error', { message: error.message }); stop('owner_launch_error'); }
      else reject(error);
    } finally {
      for (const fd of [outFd, errFd]) if (fd !== null) {
        try { closeSync(fd); } catch (error) { fail('parent_log_close_error', { code: error.code ?? null }); }
      }
    }
  });
}

async function main() {
  const [configArg, ...extra] = process.argv.slice(2);
  assert(extra.length === 0 && configArg?.startsWith('/'), 'Usage: node owner-v2.mjs ABSOLUTE_CONFIG');
  assert(process.platform === 'darwin', 'Reviewed macOS host required');
  const configPath = resolve(configArg), stage = join(EVIDENCE, 'runtime');
  const state = { first: null, notify: null };
  const onSignal = signal => { state.first ??= signal; state.notify?.(); };
  const intHandler = () => onSignal('SIGINT'), termHandler = () => onSignal('SIGTERM');
  process.on('SIGINT', intHandler); process.on('SIGTERM', termHandler);
  let claimed = false, childOutcome = null;
  try {
    const before = inputs(configPath);
    freshDirectory(stage); claimed = true;
    const argv = [before.binary.path];
    exclusive(join(stage, 'intent.json'), { schemaVersion: 1, createdUtc: new Date().toISOString(), ownerPid: process.pid,
      inputs: before, argv, limits: LIMITS, scope: 'Fixed one-process shadow topology; no custody or production claim.',
      recovery: 'No result is incomplete. Never adopt or signal a numeric PID. No repeat in this directory.',
      escalation: 'After5000ms or interruption: remember first outcome; TERM exact live child; wait1000ms; KILL only if still live; observe close1000ms. No evidence-volume writes during live cleanup.' });
    assert(!state.first, 'Owner interrupted before launch');
    const child = await ownChild(argv, stage, LIMITS.runMs, state); childOutcome = child;
    const errors = [], logs = [];
    let after = null, diagnostic = null;
    try { after = inputs(configPath); if (JSON.stringify(before) !== JSON.stringify(after)) errors.push('inputs_changed'); }
    catch (error) { errors.push(`input_readback:${error.message}`); }
    for (const name of ['stdout.log', 'stderr.log']) {
      try { logs.push(record(join(stage, name))); } catch (error) { errors.push(`log_readback:${error.message}`); }
    }
    try { diagnostic = validateRuntime(join(stage, 'stdout.log'), join(stage, 'stderr.log')); }
    catch (error) { errors.push(`diagnostic:${error.message}`); }
    const interrupted = state.first !== null;
    const abnormal = !child.terminalKnown || child.actualExit?.signal !== null || !Number.isInteger(child.actualExit?.code) || child.actualExit.code < 0;
    const incomplete = interrupted || child.forced || child.timedOut || abnormal || child.spawnError !== null;
    const passed = !incomplete && child.firstProblem === null && child.actualExit.code === 0 && errors.length === 0 && diagnostic?.accepted === true;
    const result = { schemaVersion: 1, status: passed ? 'passed' : incomplete ? 'incomplete' : 'failed',
      completedUtc: new Date().toISOString(), ownerPid: process.pid, child, interrupted, ownerSignal: state.first,
      inputsAfter: after, logs, diagnostic, errors,
      outerAcceptance: 'Require actual owner terminal exit, no known late interruption and lead settlement; this file alone never qualifies.' };
    // Synchronous exclusive publication and listener removal share this JS turn.
    exclusive(join(stage, 'result.json'), result);
    process.exitCode = passed ? 0 : incomplete ? 70 : 1;
    process.removeListener('SIGINT', intHandler); process.removeListener('SIGTERM', termHandler);
    if (!child.terminalKnown) process.exit(70);
  } catch (error) {
    if (claimed) {
      try { exclusive(join(stage, 'refusal.json'), { schemaVersion: 1, status: 'not-run-or-incomplete',
        error: error.message, interrupted: state.first, recovery: 'No acceptance; preserve intent/logs and settle any original owner.' }); } catch { /* Preserve first evidence. */ }
    }
    process.exitCode = state.first ? 70 : 78;
    process.removeListener('SIGINT', intHandler); process.removeListener('SIGTERM', termHandler);
    process.stderr.write(`Shadow feasibility refused: ${error.message}\n`);
    if (childOutcome && !childOutcome.terminalKnown) process.exit(70);
  }
}
await main();
