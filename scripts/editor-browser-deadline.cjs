'use strict';
const fs = require('node:fs/promises');
const path = require('node:path');

// Each operation keeps its original promise observed after the caller times out.
// Losing a race never means the underlying operation or owned resource stopped.
class FixtureDeadline {
 constructor({ milliseconds, now = () => Number(process.hrtime.bigint()) / 1e6, timers = globalThis, onExpire = () => {} }) {
  this.now = now; this.timers = timers; this.started = now(); this.milliseconds = milliseconds;
  this.controller = new AbortController(); this.resources = new Map(); this.pending = new Set(); this.stage = 'starting';
  this.onExpire = onExpire; this.active = true;
  this.timer = timers.setTimeout(() => this.expire(), milliseconds);
 }
 get signal() { return this.controller.signal; }
 elapsed() { return this.now() - this.started; }
 expire() {
  if (!this.active || this.signal.aborted) return;
  const error = new Error(`Editor fixture deadline exceeded during ${this.stage}`);
  error.code = 'EDITOR_FIXTURE_DEADLINE';
  this.controller.abort(error);
  this.expiration = Promise.resolve().then(() => this.onExpire(error)).catch(error => { this.checkpointError = String(error); });
 }
 check() {
  if (!this.active && !this.signal.aborted) throw new Error('Fixture acceptance phase has finished');
  if (this.active && this.elapsed() >= this.milliseconds) this.expire();
  if (this.signal.aborted) throw this.signal.reason;
 }
 run(stage, operation) {
  try { this.check(); } catch (error) { return Promise.reject(error); }
  this.stage = stage;
  return new Promise((resolve, reject) => {
   let finished = false;
   const complete = (fn, value) => {
    if (finished) return;
    finished = true; this.signal.removeEventListener('abort', aborted); fn(value);
   };
   const aborted = () => complete(reject, this.signal.reason);
   this.signal.addEventListener('abort', aborted, { once: true });
   let pending;
   try { this.check(); pending = operation(); } catch (error) { complete(reject, error); return; }
   const identity = Symbol(stage); this.pending.add(identity);
   Promise.resolve(pending).then(value => {
    this.pending.delete(identity);
    try { this.check(); complete(resolve, value); } catch (error) { complete(reject, error); }
   }, error => { this.pending.delete(identity); complete(reject, error); });
  });
 }
 acquire(name, operation) {
  return this.run(name, () => {
   const entry = { name, status: 'acquiring' };
   this.resources.set(name, entry);
   entry.acquisition = Promise.resolve().then(() => { this.check(); return operation(); }).then(value => {
    entry.value = value; entry.status = 'open';
    // Finalization opens cleanup only after its bounded failure checkpoint.
    if (this.cleaning) void this.close(entry);
    return value;
   }, error => { entry.status = 'acquisition-failed'; entry.error = String(error); throw error; });
   return entry.acquisition;
  });
 }
 close(entry) {
  if (!entry.closing) entry.closing = entry.acquisition.then(async value => {
   entry.status = 'closing';
   try { await value.close(); entry.status = 'closed'; }
   catch (error) { entry.status = 'close-failed'; entry.error = String(error); }
  }, () => {}).catch(error => { entry.status = 'close-failed'; entry.error = String(error); });
  return entry.closing;
 }
 resourceState() { return [...this.resources.values()].map(({ name, status, error }) => ({ name, status, ...(error ? { error } : {}) })); }
 async cleanup(milliseconds) {
  this.cleaning = true;
  const result = await bounded(() => Promise.all([...this.resources.values()].map(entry => this.close(entry))), milliseconds, this.timers);
  return { outcome: result.status, resources: this.resourceState() };
 }
 wrap(object, methods) {
  return new Proxy(object, { get: (target, key) => {
   const value = Reflect.get(target, key, target);
   return typeof value !== 'function' ? value : methods.includes(key)
    ? (...args) => this.run(`page.${key}`, () => Reflect.apply(value, target, args))
    : value.bind(target);
  } });
 }
 finish() {
  try { this.check(); } finally { this.active = false; this.timers.clearTimeout(this.timer); }
 }
}

function bounded(operation, milliseconds, timers = globalThis) {
 return new Promise(resolve => {
  let done = false;
  const finish = value => { if (!done) { done = true; timers.clearTimeout(timer); resolve(value); } };
  const timer = timers.setTimeout(() => finish({ status: 'pending' }), milliseconds);
  Promise.resolve().then(operation).then(value => finish({ status: 'settled', value }), error => finish({ status: 'rejected', error: String(error) }));
 });
}

// Unique files retain the first failure independently of later finalization.
async function writeEvidence(filename, value) {
 const bytes = JSON.stringify(value, null, 2) + '\n';
 const handle = await fs.open(filename, 'wx', 0o600);
 try { await handle.writeFile(bytes); await handle.sync(); }
 finally { await handle.close(); }
 const directory = await fs.open(path.dirname(filename), 'r');
 try { await directory.sync(); } finally { await directory.close(); }
}
// Mirror only acceptance conditions that are already decidable before cleanup.
// Final source identity and resource settlement still use the unchanged final predicate.
function knownFailureChecks(report) {
 const phase = name => report.phases.find(item => item.phase === name);
 const checks = {
  harness: !report.harnessError, deadline: !report.deadlineExceeded, source: !report.sourceError,
  pageErrors: !report.pageErrors.length, requests: !report.requests.length,
  ...Object.fromEntries(['initial', 'bind_json', 'register_packages', 'yaml_activate', 'stop_restart'].map(name => [name, phase(name)?.ok === true])),
  json_diagnostics: phase('json_diagnostics')?.markers?.some(item => item.message === 'Value expected'),
  prettier_format: phase('prettier_format')?.after === 'const answer = { value: 1 };\n',
  yaml_diagnostics: phase('yaml_diagnostics')?.markers?.some(item => item.message.includes('integer')),
  schema_refresh: phase('schema_refresh')?.cleared === true,
 };
 return Object.entries(checks).filter(([, passed]) => !passed).map(([name]) => name);
}
async function checkpointBeforeCleanup(report, checkpoint, timers = globalThis) {
 report.failedChecks = knownFailureChecks(report);
 if (report.failedChecks.length) report.failureCheckpoint = await bounded(checkpoint, 2000, timers);
}
module.exports = { FixtureDeadline, bounded, writeEvidence, knownFailureChecks, checkpointBeforeCleanup };
