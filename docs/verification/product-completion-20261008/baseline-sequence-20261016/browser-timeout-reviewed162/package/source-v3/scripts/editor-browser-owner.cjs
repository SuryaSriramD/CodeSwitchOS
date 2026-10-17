'use strict';
const { fork } = require('node:child_process');
const { randomUUID } = require('node:crypto');
const fs = require('node:fs/promises');
const os = require('node:os');
const path = require('node:path');
const { bounded, writeEvidence } = require('./editor-browser-deadline.cjs');

// Own the exact ChildProcess through terminal close. Neither a signal nor its
// exit proves separately grouped Playwright descendants have stopped.
function watchFixture(child, { token, record, timers = globalThis, startupMs = 30000,
 acceptanceMs = 180000, finalizationMs = 120000, recoveryMs = 10000, escalationMs = 2000,
 onInterrupt = () => () => {} }) {
 return new Promise(resolve => {
  let closed = false, began = false, finalizing = false, interrupted = false, final, failure, lastStage = 'child_starting';
  let watchdog, recovery, escalation, pendingTimer;
  const signals = [], persistence = [];
  const save = (name, value) => {
   const snapshot = JSON.parse(JSON.stringify(value));
   const write = bounded(() => record(name, snapshot), 2000, timers);
   persistence.push(write); return write;
  };
  const stop = reason => {
   if (closed || failure) return;
   failure = reason; timers.clearTimeout(watchdog);
   // Retain failure before any stop request; disk failure cannot postpone the
   // bounded stop sequence. The missing checkpoint remains explicit evidence.
   const checkpoint = save('owner-failure.json', { status: 'failed', incomplete: true, reason, lastStage, childPid: child.pid, cleanup: 'pending', descendants: 'unverified' });
   void checkpoint.then(() => {
    if (closed) return;
    if (child.connected) { try { child.send({ token, type: 'abort' }, () => {}); } catch {} }
    recovery = timers.setTimeout(() => {
    if (closed) return;
    signalChild('SIGTERM');
    escalation = timers.setTimeout(() => {
     if (closed) return;
     signalChild('SIGKILL');
     pendingTimer = timers.setTimeout(() => {
      if (!closed) void save('owner-unsettled.json', { status: 'failed', incomplete: true, reason, childPid: child.pid, signals, childClosed: false, descendants: 'unverified' });
      // Do not disconnect/unref a still-owned child or launch a replacement.
     }, escalationMs);
    }, escalationMs);
    }, recoveryMs);
   });
  };
  const signalChild = signal => {
   try { signals.push({ signal, accepted: child.kill(signal) }); }
   catch (error) { signals.push({ signal, accepted: false, error: error.code || 'unknown' }); }
  };
  void save('owner-start.json', { childPid: child.pid ?? null, parentPid: process.pid, command: child.spawnargs ?? [], scope: 'Exact fixture ChildProcess; descendants are not independently observed' });
  const removeInterrupt = onInterrupt(() => { interrupted = true; stop('Owner interrupted'); });
  watchdog = timers.setTimeout(() => stop('Fixture did not start within its separate startup bound'), startupMs);
  child.on('message', message => {
   if (closed || !message || message.token !== token) return;
   if (message.type === 'begin' && !began) {
    began = true; timers.clearTimeout(watchdog);
    if (!failure) watchdog = timers.setTimeout(() => stop('Fixture acceptance deadline elapsed'), acceptanceMs);
   } else if (message.type === 'stage' && typeof message.stage === 'string' && /^[a-zA-Z0-9_.:-]{1,96}$/.test(message.stage)) {
    lastStage = message.stage;
   } else if (message.type === 'failed') {
    stop('Fixture reported failure; bounded recovery pending');
   } else if (message.type === 'finalizing' && began && !finalizing) {
    finalizing = true; timers.clearTimeout(watchdog);
    if (!failure) watchdog = timers.setTimeout(() => stop('Fixture final evidence did not settle'), finalizationMs);
   } else if (message.type === 'finished' && finalizing) {
    final = { passed: message.passed === true, cleanupComplete: message.cleanupComplete === true };
   }
  });
  child.once('error', error => stop(`Fixture spawn/process error: ${error.code || 'unknown'}`));
  child.once('close', async (exitCode, signal) => {
   closed = true;
   for (const timer of [watchdog, recovery, escalation, pendingTimer]) timers.clearTimeout(timer);
   removeInterrupt();
   const incomplete = Boolean(interrupted || !Number.isInteger(exitCode) || exitCode < 0 || signals.length || !final?.cleanupComplete || signal);
   const outcome = { status: !failure && exitCode === 0 && final?.passed && !incomplete ? 'passed' : 'failed',
    incomplete, interrupted, childPid: child.pid ?? null, childClosed: true, exitCode, signal, reason: failure ?? null,
    signals, lastStage, cleanupAcknowledged: final?.cleanupComplete ?? false,
    descendants: incomplete ? 'unverified; lead settlement required before another test lane' : 'fixture cleanup acknowledged; no independent process census' };
   const writes = await Promise.all(persistence);
   if (writes.some(value => value.status !== 'settled')) { outcome.status = 'failed'; outcome.incomplete = true; }
   outcome.checkpointWrites = writes.map(({ status, error }) => ({ status, ...(error ? { error } : {}) }));
   const saved = await save('owner-result.json', outcome);
   if (saved.status !== 'settled') { outcome.status = 'failed'; outcome.incomplete = true; outcome.finalEvidenceWrite = saved; }
   resolve(outcome);
  });
 });
}

async function runOwnedFixture(filename, engine, run) {
 const childMode = process.argv[2] === '--owned-editor-fixture';
 if (childMode) {
  if (!process.send || !process.env.CODESWITCH_EDITOR_OWNER || !path.isAbsolute(process.argv[3] || '')) throw Error('Missing exact fixture owner');
  const token = process.env.CODESWITCH_EDITOR_OWNER;
  const notify = value => { if (process.connected) process.send({ token, ...value }, () => {}); };
  const abort = callback => {
   const listener = value => { if (value?.token === token && value.type === 'abort') callback(); };
   process.on('message', listener); return () => process.removeListener('message', listener);
  };
  try { await run(process.argv[3], notify, abort); }
  finally { if (process.connected) process.disconnect(); }
  return;
 }
 const artifactDir = await fs.mkdtemp(path.join(os.tmpdir(), `codeswitch-editor-${engine}-`));
 console.log(`Evidence: ${artifactDir}`);
 const token = randomUUID();
 const child = fork(filename, ['--owned-editor-fixture', artifactDir], {
  shell: false, stdio: ['ignore', 'inherit', 'inherit', 'ipc'],
  env: { ...process.env, CODESWITCH_EDITOR_OWNER: token },
 });
 const outcome = await watchFixture(child, { token,
  record: (name, value) => writeEvidence(path.join(artifactDir, name), value),
  onInterrupt: callback => {
   process.on('SIGINT', callback); process.on('SIGTERM', callback);
   return () => { process.removeListener('SIGINT', callback); process.removeListener('SIGTERM', callback); };
  },
 });
 console.log(`OWNER ${JSON.stringify(outcome)}`);
 //70 means the exact child is closed but descendant/evidence settlement is
 // unresolved. Qualification must stop before admitting another test suite.
 if (outcome.status !== 'passed') process.exitCode = outcome.incomplete ? 70 : 1;
}
module.exports = { watchFixture, runOwnedFixture };
