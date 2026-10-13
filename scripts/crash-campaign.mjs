import { createHash } from 'node:crypto';
import { isDeepStrictEqual } from 'node:util';
import { mkdir, readFile, realpath, lstat, writeFile } from 'node:fs/promises';
import { basename, dirname, resolve, relative, join } from 'node:path';
import { tmpdir } from 'node:os';
import { fileURLToPath } from 'node:url';
import { runCommand } from './qualification-run.mjs';
import { sourceSnapshot, unchanged } from './release-evidence.mjs';

const rootDefault = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const json = value => `${JSON.stringify(value, null, 2)}\n`;
const writeNew = (path, value) => writeFile(path, json(value), { flag: 'wx', mode: 0o600 });
const domains = Object.freeze({
  reviewer: {
    prefix: 'Reviewer-reservation crash evidence: ', directory: 'codeswitch-reviewer-reservation-',
    seed: 'CODESWITCH_REVIEWER_RESERVATION_CRASH_SEED', count: 'CODESWITCH_REVIEWER_RESERVATION_CRASH_TRIALS',
    cargo: ['-p', 'codeswitch-storage', '--lib', 'request_claims::reviewer_namespace::import::tests::reservation_campaign::seeded_reviewer_reservation_crash_campaign'],
    child: 'request_claims::reviewer_namespace::import::tests::reservation_campaign::reviewer_reservation_crash_child', timeout: 30,
    points: ['identity_chosen', 'prepared_validated', 'companions_staged', 'root_staged', 'before_commit', 'committed', 'ack_sent'],
  },
  claims: {
    prefix: 'Request-claim crash evidence: ', directory: 'codeswitch-request-claims-',
    seed: 'CODESWITCH_REQUEST_CLAIM_CRASH_SEED', count: 'CODESWITCH_REQUEST_CLAIM_CRASH_TRIALS',
    cargo: ['-p', 'codeswitch-storage', '--lib', 'request_claims::tests::campaign::seeded_request_claim_crash_campaign'],
    child: 'request_claims::tests::campaign::request_claim_crash_child', timeout: 10,
    points: ['transaction_opened', 'event_staged', 'events_staged', 'projection_staged', 'before_commit', 'committed', 'ack_sent'],
  },
  capture: {
    prefix: 'Capture crash evidence: ', directory: 'codeswitch-capture-campaign-',
    seed: 'CODESWITCH_CAPTURE_CAMPAIGN_SEED', count: 'CODESWITCH_CAPTURE_CAMPAIGN_TRIALS',
    cargo: ['-p', 'codeswitch-orchestrator', '--features', 'fixture-dispatch', '--test', 'capture_archive', 'crash_campaign::seeded_capture_crash_campaign'],
    child: 'crash_campaign::capture_crash_campaign_child', timeout: 30,
    points: ['intent', 'manifest', 'partial', 'last-chunk', 'authenticated', 'committed', 'ack_sent'],
  },
  files: {
    prefix: 'File-entry crash evidence: ', directory: 'codeswitch-file-entry-campaign-',
    seed: 'CODESWITCH_FILE_ENTRY_CRASH_SEED', count: 'CODESWITCH_FILE_ENTRY_CRASH_TRIALS',
    cargo: ['-p', 'codeswitch-orchestrator', '--lib', 'file_operations::crash_campaign::seeded_file_entry_crash_campaign'],
    child: 'file_operations::crash_campaign::file_entry_crash_child', timeout: 30,
    points: ['intent', 'writer_reserved', 'running', 'effect_synced', 'result_committed', 'writer_released', 'ack_sent'],
  },
});

export function campaignPlan(seed = 20261009, trials = 7) {
  if (!Number.isSafeInteger(seed) || seed < 0 || !Number.isInteger(trials) || trials < 7 || trials > 1024) throw Error('Use a nonnegative safe-integer seed and 7–1024 trials per domain.');
  return Object.entries(domains).map(([name, domain]) => ({
    name, seed, trials,
    command: ['/usr/bin/env', `${domain.seed}=${seed}`, `${domain.count}=${trials}`, 'node', 'scripts/native.mjs', 'cargo', 'test', ...domain.cargo, '--offline', '--locked', '--', '--ignored', '--exact', '--nocapture', '--test-threads=1'],
  }));
}

// A zero-exit process or claimed total alone cannot establish fault coverage.
export function validateCampaignSummary(name, value, seed, trials) {
  const domain = domains[name];
  if (!domain || value?.schemaVersion !== 1 || value.seed !== seed || value.trials !== trials || value.passed !== trials || !Array.isArray(value.results) || value.results.length !== trials) throw Error('Campaign summary does not match its exact requested seed/trials.');
  const counts = Object.fromEntries(domain.points.map(point => [point, 0]));
  const requests = new Set();
  for (const [index, trial] of value.results.entries()) {
    const id = name === 'capture' ? trial.request : trial.originalRequest;
    if (trial.trial !== index || !Object.hasOwn(counts, trial.point) || typeof id !== 'string' || !/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/.test(id) || /^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(id) || requests.has(id) || trial.exitSignal !== 9 || trial.receivedAcks !== Number(trial.point === 'ack_sent')) throw Error('Fault trial lacks a distinct original identity, exact boundary, SIGKILL or acknowledgment evidence.');
    if (name === 'claims' && (trial.recoveredOriginalEventCount !== 1 || !Number.isInteger(trial.priorClaims) || trial.priorClaims < 1 || trial.priorClaims > 4 || trial.historicalRetries !== 2 + Number(trial.committedBeforeRecovery) || trial.committedBeforeRecovery !== ['committed', 'ack_sent'].includes(trial.point))) throw Error('Request claim recovery invariants are not established.');
    if (name === 'reviewer') {
      const committed = ['committed', 'ack_sent'].includes(trial.point);
      if (typeof trial.job !== 'string' || !/^[\da-f]{8}(?:-[\da-f]{4}){3}-[\da-f]{12}$/.test(trial.job) || /^0{8}-0{4}-0{4}-0{4}-0{12}$/.test(trial.job) || trial.job === id || trial.coldReopens !== 3 || trial.committedBeforeRecovery !== committed || trial.historicalRetries !== (committed ? 3 : 0) || trial.freshRecoveries !== 0 || trial.reservedAttempts !== Number(committed) || trial.quotaReservations !== Number(committed) || trial.globalSlotOccupied !== committed || trial.admissionCapacity !== Number(committed) || trial.protectedOriginals !== (committed ? 3 : 0)) throw Error('Reviewer original identity, atomic quota/slot/admission or history-only cold recovery is not established.');
    }
    if (name === 'capture') {
      const recoverable = ['last-chunk', 'authenticated', 'committed', 'ack_sent'].includes(trial.point);
      if (trial.coldReopens !== 3 || trial.recoverable !== recoverable || trial.committedBeforeRecovery !== ['committed', 'ack_sent'].includes(trial.point) || trial.originalEvents !== Number(recoverable) || !/^[\da-f]{64}$/.test(trial.originalSha256) || (recoverable ? !/^[\da-f]{64}$/.test(trial.recoveredReceiptSha256) : trial.recoveredReceiptSha256 !== null)) throw Error('Capture cold recovery or original evidence invariants are not established.');
    }
    if (name === 'files') {
      const boundary = domain.points.indexOf(trial.point);
      const effect = boundary >= 3, committed = boundary >= 4, released = boundary >= 5;
      const digest = value => typeof value === 'string' && /^[\da-f]{64}$/.test(value);
      if (trial.coldReopens !== 3 || trial.historicalRetries !== 3 || trial.redispatches !== 0 || trial.effectPresent !== effect || trial.resultCommitted !== committed || trial.writerReleaseObserved !== released || trial.originalObservations !== (boundary < 2 ? 1 : boundary < 4 ? 2 : 3) || (effect ? !digest(trial.effectSha256) : trial.effectSha256 !== null) || (trial.point === 'ack_sent' ? !digest(trial.acknowledgedResultSha256) : trial.acknowledgedResultSha256 !== null)) throw Error('File-operation original effect, zero replay, exact receipt or writer fence is not established.');
    }
    requests.add(id); counts[trial.point]++;
  }
  if (!value.coverage || Object.keys(value.coverage).length !== domain.points.length || domain.points.some(point => counts[point] < 1 || value.coverage[point] !== counts[point])) throw Error('Every declared boundary must have matching nonzero coverage.');
  return { trials, distinctRequests: requests.size, coverage: counts };
}

export function validateOriginalPlan(name, value, seed, trials) {
  const domain = domains[name];
  if (!domain || value?.schemaVersion !== 1 || value.seed !== seed || value.trials !== trials || value.childTest !== domain.child || value.childBoundaryTimeoutSeconds !== domain.timeout || JSON.stringify(value.points) !== JSON.stringify(domain.points)) throw Error('Original native plan does not match the fixed requested campaign.');
  if (name !== 'claims' && (!Array.isArray(value.schedule) || value.schedule.length !== trials || value.schedule.some(p => !domain.points.includes(p)))) throw Error('Original fault schedule is incomplete.');
}

async function readBounded(path) {
  const stat = await lstat(path);
  if (!stat.isFile() || stat.isSymbolicLink() || stat.size > 32 * 1024 * 1024) throw Error('Evidence must be a bounded regular file.');
  const bytes = await readFile(path);
  if (bytes.length !== stat.size) throw Error('Evidence changed during inspection.');
  return bytes;
}
export function originalFixturePath(name, log) {
  const domain = domains[name];
  if (!domain) throw Error('Unknown campaign domain.');
  const paths = log.split(/\r?\n/).map(line => line.replace(/^test [a-z_][a-z_\d:]* \.\.\. /, '')).filter(line => line.startsWith(domain.prefix)).map(line => line.slice(domain.prefix.length));
  if (paths.length !== 1) throw Error('One retained original fixture directory is required.');
  return paths[0];
}
export function validateTrialReceipt(trial, summary) {
  // Rust serializes the original struct in declaration order and the summary
  // Value map in sorted order. JSON object order is not receipt identity.
  if (!isDeepStrictEqual(trial, summary)) throw Error('Individual trial receipt disagrees with the campaign summary.');
}
async function collect(name, log, output, seed, trials) {
  const domain = domains[name];
  const path = originalFixturePath(name, log), canonical = await realpath(path), parent = await realpath(tmpdir());
  const info = await lstat(path);
  if (!info.isDirectory() || info.isSymbolicLink() || dirname(canonical) !== parent || !basename(canonical).startsWith(`${domain.directory}${seed}-`)) throw Error('Fixture evidence must be the exact synthetic temporary directory.');
  const files = ['plan.json', 'summary.json', ...Array.from({ length: trials }, (_, n) => `trial-${String(n).padStart(4, '0')}.json`)];
  const retained = [];
  await mkdir(output);
  let summary, plan;
  for (const name of files) {
    const bytes = await readBounded(join(canonical, name));
    if (name === 'summary.json') summary = JSON.parse(bytes);
    if (name === 'plan.json') plan = JSON.parse(bytes);
    retained.push({ path: join(canonical, name), saved: name, sha256: hash(bytes), bytes: bytes.length });
    await writeFile(join(output, name), bytes, { flag: 'wx', mode: 0o600 });
  }
  const validated = validateCampaignSummary(name, summary, seed, trials);
  validateOriginalPlan(name, plan, seed, trials);
  for (let n = 0; n < trials; n++) {
    const trial = JSON.parse(await readFile(join(output, files[n + 2])));
    validateTrialReceipt(trial, summary.results[n]);
    if (name !== 'claims' && trial.point !== plan.schedule[n]) throw Error('Fault trial does not match its frozen schedule.');
  }
  return { ...validated, originalFixtureDirectory: canonical, retained, retention: 'Synthetic databases, blobs, inputs and child logs remain in the original directory. Only plan/summary/trial receipts are copied here; preserve that directory for independent replay.' };
}

export async function runCampaign({ root = rootDefault, output, seed = 20261009, trials = 7, signal, report = () => {} }) {
  const plan = campaignPlan(seed, trials);
  root = await realpath(root);
  output = resolve(root, output ?? '');
  const path = relative(root, output);
  if (!path.startsWith(`docs/verification/`) || path.split('/').includes('..') || await realpath(dirname(output)) !== dirname(output)) throw Error('Choose a fresh directory under an existing canonical docs/verification parent.');
  await mkdir(output, { mode: 0o700 });
  const before = await sourceSnapshot(root);
  await writeNew(join(output, 'source-before.json'), before);
  await writeNew(join(output, 'plan.json'), { schemaVersion: 1, seed, trialsPerDomain: trials, plan, scope: 'Reviewer storage reservation, request claims, native capture publication and original Explorer create-file lifecycle only. No aggregate number closes missing reviewer transport/output, handoff, deletion, migration or remote-action fault coverage; installed UI and other file operations remain separate.' });
  const results = [];
  let stable = true;
  for (const item of plan) {
    if (signal?.aborted || !stable) {
      const record = { name: item.name, status: 'not-run', reason: 'Interrupted or source changed.' };
      await writeNew(join(output, `${item.name}.result.json`), record);
      results.push(record); continue;
    }
    report(`Running ${item.name} crash campaign (${trials} trials)`);
    const logPath = join(output, `${item.name}.log`);
    const startedAt = new Date().toISOString();
    const result = await runCommand(item.command, { root, logPath, signal });
    const record = { name: item.name, command: item.command, startedAt, finishedAt: new Date().toISOString(), ...result, status: 'failed' };
    try {
      const bytes = await readBounded(logPath);
      record.logSha256 = hash(bytes);
      const log = bytes.toString('utf8');
      if (result.exitCode !== 0 || result.signal || result.interrupted || result.spawnError || !/^test result: ok\. 1 passed; 0 failed;/m.test(log)) throw Error('The exact nonempty fault campaign did not complete successfully.');
      record.evidence = await collect(item.name, log, join(output, `${item.name}-receipts`), seed, trials);
      unchanged(before, await sourceSnapshot(root));
      record.status = 'passed';
    } catch (error) { record.reason = error.message; }
    try { unchanged(before, await sourceSnapshot(root)); }
    catch (error) { stable = false; record.status = 'failed'; record.sourceError = error.message; }
    await writeNew(join(output, `${item.name}.result.json`), record);
    results.push(record); report(`${item.name}: ${record.status}`);
  }
  const after = await sourceSnapshot(root);
  try { unchanged(before, after); } catch { stable = false; }
  await writeNew(join(output, 'source-after.json'), after);
  const result = { schemaVersion: 1, status: stable && results.every(r => r.status === 'passed') ? 'passed' : 'failed', sourceStable: stable, results, passedFaultTrials: stable ? results.reduce((n, r) => n + (r.status === 'passed' ? r.evidence.trials : 0), 0) : 0, fullProductFaultCoverage: false };
  await writeNew(join(output, 'result.json'), result);
  return result;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2), options = {};
  for (let i = 0; i < args.length; i += 2) {
    if (!['--output', '--seed', '--trials'].includes(args[i]) || options[args[i]] !== undefined || !args[i + 1]) throw Error('Use --output fresh-directory [--seed integer] [--trials trials-per-domain].');
    options[args[i]] = args[i + 1];
  }
  if (!options['--output']) throw Error('A fresh evidence directory is required.');
  const controller = new AbortController();
  const stop = () => controller.abort();
  process.on('SIGINT', stop); process.on('SIGTERM', stop);
  try {
    const result = await runCampaign({ output: options['--output'], seed: options['--seed'] === undefined ? undefined : Number(options['--seed']), trials: options['--trials'] === undefined ? undefined : Number(options['--trials']), signal: controller.signal, report: text => process.stdout.write(`${text}\n`) });
    process.exitCode = result.status === 'passed' ? 0 : 1;
  } finally { process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop); }
}
