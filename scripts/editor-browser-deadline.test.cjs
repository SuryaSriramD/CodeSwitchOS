'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const { EventEmitter } = require('node:events');
const { mkdtemp, readFile, rm } = require('node:fs/promises');
const { tmpdir } = require('node:os');
const { join } = require('node:path');
const { FixtureDeadline, bounded, writeEvidence, knownFailureChecks, checkpointBeforeCleanup } = require('./editor-browser-deadline.cjs');
const { watchFixture } = require('./editor-browser-owner.cjs');
const drain = async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); };
const deferred = () => { let resolve, reject; const promise = new Promise((yes, no) => { resolve = yes; reject = no; }); return { promise, resolve, reject }; };
class Clock {
 time = 0; next = 0; tasks = new Map();
 now = () => this.time;
 setTimeout = (run, delay) => { const id = ++this.next; this.tasks.set(id, { run, at: this.time + delay }); return id; };
 clearTimeout = id => this.tasks.delete(id);
 async advance(ms) {
  this.time += ms;
  for (;;) {
   const due = [...this.tasks].filter(([, task]) => task.at <= this.time).sort((a, b) => a[1].at - b[1].at)[0];
   if (!due) break;
   this.tasks.delete(due[0]); due[1].run(); await drain();
  }
  await drain();
 }
}
function fixture(onExpire = () => {}) {
 const clock = new Clock();
 return { clock, deadline: new FixtureDeadline({ milliseconds: 10, now: clock.now, timers: clock, onExpire }) };
}
for (const stage of ['optimizer_scan', 'optimizer_processing']) test(`never-settling ${stage} retains failure and admits no later navigation`, async () => {
 let checkpoints = 0, navigation = 0;
 const { clock, deadline } = fixture(() => { checkpoints++; });
 const waiting = deadline.run(stage, () => new Promise(() => {}));
 const failed = assert.rejects(waiting, { code: 'EDITOR_FIXTURE_DEADLINE' });
 await clock.advance(10); await failed;
 await assert.rejects(deadline.run('navigation', () => { navigation++; }), { code: 'EDITOR_FIXTURE_DEADLINE' });
 assert.equal(navigation, 0); assert.equal(checkpoints, 1); assert.equal(deadline.pending.size, 1);
 assert.throws(() => deadline.finish(), { code: 'EDITOR_FIXTURE_DEADLINE' });
});
test('a delayed timer cannot admit work or accept a late successful resolution', async () => {
 const { clock, deadline } = fixture(); let calls = 0;
 clock.time = 10; // Deliberately do not run the timer callback.
 await assert.rejects(deadline.run('late dispatch', () => { calls++; }), { code: 'EDITOR_FIXTURE_DEADLINE' });
 assert.equal(calls, 0);
 const other = fixture(), value = deferred();
 const result = other.deadline.run('original', () => value.promise);
 const failed = assert.rejects(result, { code: 'EDITOR_FIXTURE_DEADLINE' });
 other.clock.time = 10; value.resolve('too late'); await failed;
});
test('late optimizer rejection stays observed after timeout', async () => {
 const { clock, deadline } = fixture(), pending = deferred();
 const result = deadline.run('optimizer_processing', () => pending.promise);
 const failed = assert.rejects(result, { code: 'EDITOR_FIXTURE_DEADLINE' });
 await clock.advance(10); await failed; pending.reject(new Error('late rejection')); await drain();
 assert.equal(deadline.pending.size, 0);
});
test('timely stages retain real ordering and the page facade refuses work after a caught timeout', async () => {
 const { clock, deadline } = fixture(); const events = [];
 assert.equal(await deadline.run('scan', () => { events.push('scan'); return 4; }), 4);
 const page = deadline.wrap({ evaluate() { events.push('evaluate'); return Promise.resolve(5); } }, ['evaluate']);
 assert.equal(await page.evaluate(), 5);
 await clock.advance(10); await page.evaluate().catch(() => {}); await page.evaluate().catch(() => {});
 assert.deepEqual(events, ['scan', 'evaluate']);
});
test('late acquired resources remain owned and close exactly once', async () => {
 const { clock, deadline } = fixture(), created = deferred(); let closes = 0;
 const result = deadline.acquire('browser', () => created.promise);
 const failed = assert.rejects(result, { code: 'EDITOR_FIXTURE_DEADLINE' });
 await drain(); await clock.advance(10); await failed;
 const cleaning = deadline.cleanup(5); await drain(); await clock.advance(5);
 assert.equal((await cleaning).outcome, 'pending');
 assert.equal(deadline.resourceState()[0].status, 'acquiring');
 created.resolve({ close: async () => { closes++; } }); await drain();
 assert.equal(deadline.resourceState()[0].status, 'closed'); assert.equal(closes, 1);
 assert.equal((await deadline.cleanup(5)).outcome, 'settled'); assert.equal(closes, 1);
});
test('expiry before the acquisition microtask prevents creation altogether', async () => {
 const { clock, deadline } = fixture(); let created = 0;
 const result = deadline.acquire('browser', () => { created++; return { close: async () => {} }; });
 const failed = assert.rejects(result, { code: 'EDITOR_FIXTURE_DEADLINE' });
 clock.time = 10; await failed; assert.equal(created, 0);
});
test('never-settling and rejected cleanup stay explicit instead of becoming closed', async () => {
 const { clock, deadline } = fixture();
 await deadline.acquire('server', async () => ({ close: () => new Promise(() => {}) }));
 await deadline.acquire('browser', async () => ({ close: async () => { throw new Error('close failed'); } }));
 deadline.finish(); const result = deadline.cleanup(5); await drain(); await clock.advance(5);
 assert.equal((await result).outcome, 'pending');
 assert.deepEqual(deadline.resourceState().map(item => item.status), ['closing', 'close-failed']);
});
test('failure checkpoints persist independently and refuse replacement', async t => {
 const directory = await mkdtemp(join(tmpdir(), 'editor-deadline-unit-')); t.after(() => rm(directory, { recursive: true, force: true }));
 const filename = join(directory, 'failure-checkpoint.json');
 const { clock, deadline } = fixture(() => writeEvidence(filename, { passed: false, reason: 'original deadline', cleanup: 'pending' }));
 await clock.advance(10); await deadline.expiration;
 assert.deepEqual(JSON.parse(await readFile(filename, 'utf8')), { passed: false, reason: 'original deadline', cleanup: 'pending' });
 await assert.rejects(writeEvidence(filename, { passed: true }), { code: 'EEXIST' });
 assert.equal(JSON.parse(await readFile(filename, 'utf8')).passed, false);
});
test('checkpoint rejection and pending final capture do not hide timeout or leak a rejection', async () => {
 const { clock, deadline } = fixture(async () => { throw new Error('disk denied'); });
 await clock.advance(10); await deadline.expiration;
 assert.match(deadline.checkpointError, /disk denied/); assert.equal(deadline.signal.reason.code, 'EDITOR_FIXTURE_DEADLINE');
 const pending = deferred(), capture = bounded(() => pending.promise, 5, clock);
 await drain(); await clock.advance(5); assert.equal((await capture).status, 'pending');
 pending.reject(new Error('late capture failed')); await drain();
});

class Child extends EventEmitter {
 pid = 4242; connected = true; sent = []; killed = [];
 send(message, callback) { this.sent.push(message); callback?.(); }
 kill(signal) { this.killed.push(signal); return true; }
}
function owner(record, onInterrupt) {
 const child = new Child(), clock = new Clock(), writes = [];
 const result = watchFixture(child, { token: 'exact', timers: clock, startupMs: 4, acceptanceMs: 10,
  finalizationMs: 30, recoveryMs: 3, escalationMs: 2, onInterrupt,
  record: record || (async (name, value) => { writes.push({ name, value }); }) });
 const message = value => child.emit('message', { token: 'exact', ...value });
 return { child, clock, result, writes, message };
}
test('owner preserves successful finalization but requires actual child close', async () => {
 const o = owner(); let resolved = false; o.result.then(() => { resolved = true; });
 o.message({ type: 'begin' }); await o.clock.advance(3); o.message({ type: 'finalizing' });
 await o.clock.advance(12); o.message({ type: 'finished', passed: true, cleanupComplete: true });
 await drain(); assert.equal(resolved, false); assert.deepEqual(o.child.killed, []);
 o.child.emit('close', 0, null); const result = await o.result;
 assert.equal(result.status, 'passed'); assert.equal(result.childClosed, true); assert.equal(result.incomplete, false);
});
test('deadline cannot be reset by stage or duplicate begin; stop requests never certify settlement', async () => {
 const o = owner(); o.message({ type: 'begin' }); await o.clock.advance(8);
 o.message({ type: 'stage', stage: 'optimizer_processing' }); o.message({ type: 'begin' });
 await o.clock.advance(2); assert.equal(o.writes.filter(x => x.name === 'owner-failure.json').length, 1);
 await o.clock.advance(3); assert.deepEqual(o.child.killed, ['SIGTERM']);
 await o.clock.advance(2); assert.deepEqual(o.child.killed, ['SIGTERM', 'SIGKILL']);
 await o.clock.advance(2); assert.equal(o.writes.find(x => x.name === 'owner-unsettled.json').value.childClosed, false);
 o.message({ type: 'finalizing' }); o.message({ type: 'finished', passed: true, cleanupComplete: true });
 o.child.emit('close', 0, null); const result = await o.result;
 assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true); assert.match(result.descendants, /unverified/);
});
test('wrong-token messages cannot disarm startup and clean child exit cannot imply descendant settlement', async () => {
 const o = owner(); o.child.emit('message', { token: 'other', type: 'begin' }); await o.clock.advance(4);
 assert.match(o.writes.find(x => x.name === 'owner-failure.json').value.reason, /did not start/);
 o.child.emit('close', 0, null); const result = await o.result;
 assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true);
});
test('owner retains failure when checkpoint storage rejects and rejects late zero exit', async () => {
 const o = owner(async () => { throw new Error('disk unavailable'); });
 o.message({ type: 'begin' }); await o.clock.advance(10); o.child.emit('close', 0, null);
 const result = await o.result; assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true);
 assert.equal(result.checkpointWrites[0].status, 'rejected'); assert.equal(result.finalEvidenceWrite.status, 'rejected');
});
test('unresponsive checkpoint storage is bounded before exact-child stop attempts', async () => {
 const o = owner(() => new Promise(() => {}));
 o.message({ type: 'begin' }); await o.clock.advance(10);
 assert.deepEqual(o.child.sent, []); assert.deepEqual(o.child.killed, []);
 await o.clock.advance(2000); assert.equal(o.child.sent[0].type, 'abort');
 await o.clock.advance(3); assert.deepEqual(o.child.killed, ['SIGTERM']);
 o.child.emit('close', null, 'SIGTERM'); await drain(); await o.clock.advance(2000);
 const result = await o.result;
 assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true);
 assert.ok(result.checkpointWrites.every(value => value.status === 'pending'));
 assert.equal(result.finalEvidenceWrite.status, 'pending');
});
test('finalization has a separate bound and cannot reopen acceptance after finish', async () => {
 const { deadline } = fixture(); deadline.finish(); let calls = 0;
 await assert.rejects(deadline.run('late scenario', () => { calls++; }), /has finished/);
 assert.equal(calls, 0);
 const o = owner(); o.message({ type: 'begin' }); await o.clock.advance(3);
 o.message({ type: 'finalizing' }); await o.clock.advance(30);
 assert.match(o.writes.find(value => value.name === 'owner-failure.json').value.reason, /final evidence/);
 o.child.emit('close', 0, null); assert.equal((await o.result).status, 'failed');
});

function acceptedScenarios() {
 return { phases: [
  ...['initial', 'bind_json', 'register_packages', 'yaml_activate', 'stop_restart'].map(phase => ({ phase, ok: true })),
  { phase: 'json_diagnostics', markers: [{ message: 'Value expected' }] },
  { phase: 'prettier_format', after: 'const answer = { value: 1 };\n' },
  { phase: 'yaml_diagnostics', markers: [{ message: 'Expected integer' }] },
  { phase: 'schema_refresh', cleared: true },
 ], pageErrors: [], requests: [] };
}
test('known scenario failures are checkpointed before a never-settling closer', async t => {
 const directory = await mkdtemp(join(tmpdir(), 'editor-scenario-failure-')); t.after(() => rm(directory, { recursive: true, force: true }));
 const filename = join(directory, 'failure-checkpoint.json');
 const report = acceptedScenarios(); report.phases.find(value => value.phase === 'initial').ok = false;
 const { deadline, clock } = fixture(); const events = [];
 await deadline.acquire('browser', async () => ({ close: () => { events.push('close'); return new Promise(() => {}); } }));
 deadline.finish();
 await checkpointBeforeCleanup(report, async () => { await writeEvidence(filename, { passed: false, failedChecks: report.failedChecks, cleanup: 'pending' }); events.push('durable checkpoint'); }, clock);
 const cleanup = deadline.cleanup(5); await drain();
 assert.deepEqual(events, ['durable checkpoint', 'close']);
 assert.deepEqual(JSON.parse(await readFile(filename, 'utf8')), { passed: false, failedChecks: ['initial'], cleanup: 'pending' });
 await clock.advance(5); assert.equal((await cleanup).outcome, 'pending');
 assert.equal(report.failureCheckpoint.status, 'settled');
});
test('pre-cleanup failures cover the existing acceptance conditions without accepting or changing them', async () => {
 const mutations = [
  ...['initial', 'bind_json', 'register_packages', 'yaml_activate', 'stop_restart'].map(name => [name, report => { report.phases.find(value => value.phase === name).ok = false; }]),
  ['json_diagnostics', report => { report.phases.find(value => value.phase === 'json_diagnostics').markers = []; }],
  ['prettier_format', report => { report.phases.find(value => value.phase === 'prettier_format').after = 'const answer={value:1}'; }],
  ['yaml_diagnostics', report => { report.phases.find(value => value.phase === 'yaml_diagnostics').markers = []; }],
  ['schema_refresh', report => { report.phases.find(value => value.phase === 'schema_refresh').cleared = false; }],
  ['pageErrors', report => { report.pageErrors.push('page failed'); }],
  ['requests', report => { report.requests.push({ status: 404 }); }],
  ['harness', report => { report.harnessError = 'failed'; }],
  ['deadline', report => { report.deadlineExceeded = true; }],
  ['source', report => { report.sourceError = 'unavailable'; }],
 ];
 for (const [expected, mutate] of mutations) {
  const report = acceptedScenarios(); mutate(report); assert.deepEqual(knownFailureChecks(report), [expected]);
  let writes = 0; await checkpointBeforeCleanup(report, async () => { writes++; }); assert.equal(writes, 1);
 }
 const report = acceptedScenarios(); let writes = 0;
 await checkpointBeforeCleanup(report, async () => { writes++; }); assert.equal(writes, 0);
 assert.deepEqual(knownFailureChecks(report), []);
});

test('late acquisition waits for the bounded checkpoint barrier before close', async () => {
 const write = deferred(), created = deferred(); const events = [];
 const { deadline, clock } = fixture(() => write.promise);
 const acquired = deadline.acquire('browser', () => created.promise);
 const expired = assert.rejects(acquired, { code: 'EDITOR_FIXTURE_DEADLINE' });
 await drain(); await clock.advance(10); await expired;
 created.resolve({ close: async () => { events.push('close'); } }); await drain();
 assert.deepEqual(events, []); assert.equal(deadline.resourceState()[0].status, 'open');
 const report = acceptedScenarios(); report.deadlineExceeded = true;
 const barrier = checkpointBeforeCleanup(report, () => write.promise, clock);
 await drain(); assert.deepEqual(events, []);
 write.resolve(); await barrier; events.push('checkpoint settled');
 await deadline.cleanup(5); assert.deepEqual(events, ['checkpoint settled', 'close']);
});
test('owner interruption remains unresolved even when finalization and child exit finish cleanly', async () => {
 let interrupt;
 const o = owner(undefined, callback => { interrupt = callback; return () => {}; });
 o.message({ type: 'begin' }); o.message({ type: 'finalizing' }); interrupt();
 o.message({ type: 'finished', passed: true, cleanupComplete: true }); o.child.emit('close', 0, null);
 const result = await o.result;
 assert.equal(result.interrupted, true); assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true);
 assert.deepEqual(o.child.killed, []); assert.match(result.descendants, /unverified/);
});
test('owner retains uncertainty for missing and negative terminal exit status', async () => {
 for (const exitCode of [null, undefined, -1]) {
  const o = owner(); o.message({ type: 'begin' }); o.message({ type: 'finalizing' });
  o.message({ type: 'finished', passed: true, cleanupComplete: true }); o.child.emit('close', exitCode, null);
  const result = await o.result; assert.equal(result.status, 'failed'); assert.equal(result.incomplete, true);
 }
});
