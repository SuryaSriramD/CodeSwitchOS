import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { runCommand } from '../../scripts/qualification-run.mjs';
import { sourceSnapshot, unchanged } from '../../scripts/release-evidence.mjs';

const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output = `${root}/docs/verification/product-completion-20261008/baseline-sequence-20261017/loopback-prerequisite176/window`;
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const save = (name, value) => {
  const fd = fs.openSync(`${output}/${name}`, 'wx', 0o600);
  try { fs.writeFileSync(fd, JSON.stringify(value, null, 2) + '\n'); fs.fsyncSync(fd); }
  finally { fs.closeSync(fd); }
};
const command = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-runner', '--test', 'egress_canary', '--offline', '--locked', '--', '--test-threads=1', '--nocapture'];
const intentBytes = fs.readFileSync(`${output}/intent.json`);
assert.equal(hash(intentBytes), '90a96e7d33cd54ce2f9e87b5f9d29def35a464340346f4fbeac0b4b3f602bdf5');
const intent = JSON.parse(intentBytes);
assert(process.getuid() !== 0);
assert(fs.existsSync(`${output}/active-native`));
assert(!fs.existsSync(`${output}/tests.started.json`));
assert(!fs.existsSync(`${output}/tests.result.json`));
const controller = new AbortController();
const signals = [];
const onInt = () => { signals.push('SIGINT'); controller.abort(); };
const onTerm = () => { signals.push('SIGTERM'); controller.abort(); };
process.on('SIGINT', onInt);
process.on('SIGTERM', onTerm);
save('tests.owner.json', { at: new Date().toISOString(), pid: process.pid, ppid: process.ppid, operationId: intent.operationId, command });
let attempted = false;
let outcome;
let error;
try {
  const settledBytes = fs.readFileSync(`${output}/add-settlement.json`);
  assert.equal(hash(settledBytes), '58199796f3149c2eabde71303c6f710663f01ba7eeb3fc76d6c332607d5c85cf');
  const settled = JSON.parse(settledBytes);
  assert.equal(settled.operationId, intent.operationId);
  assert.equal(settled.ownsAddedAddress, true);
  assert.equal(settled.actualOuterExit, 0);
  assert.deepEqual(settled.processObservation.matches, []);
  const source = await sourceSnapshot(root);
  unchanged(JSON.parse(fs.readFileSync(`${output}/source-before.json`)), source);
  save('source-before-tests.json', source);
  for (const executable of intent.executables) {
    const bytes = fs.readFileSync(executable.path);
    assert.equal(bytes.length, executable.bytes);
    assert.equal(hash(bytes), executable.sha256);
  }
  const readback = spawnSync('/sbin/ifconfig', ['lo0'], { encoding: 'utf8', shell: false });
  assert.equal(readback.status, 0);
  assert.equal(readback.signal, null);
  assert(!readback.error);
  assert.equal(readback.stderr, '');
  const lines = readback.stdout.split(/\r?\n/).filter(line => line.trim()).map(line => line.trim().replace(/\s+/g, ' ')).sort();
  assert.deepEqual(lines, settled.interface.semanticLines);
  save('tests-preflight-readback.json', { at: new Date().toISOString(), exitCode: 0, stdout: readback.stdout, semanticLines: lines });
  assert(!controller.signal.aborted);
  save('tests.started.json', { at: new Date().toISOString(), ownerPid: process.pid, operationId: intent.operationId, command, intentSha256: hash(intentBytes) });
  attempted = true;
  process.stdout.write(`Running both unchanged V1 tests once; original owner ${process.pid}.\n`);
  outcome = await runCommand(command, { root, logPath: `${output}/tests.log`, signal: controller.signal });
} catch (caught) {
  error = String(caught?.stack ?? caught);
} finally {
  const known = outcome && Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0 && !outcome.signal && !outcome.interrupted && !outcome.spawnError;
  const result = { at: new Date().toISOString(), operationId: intent.operationId, attempted, command, outcome, error, signals, interrupted: controller.signal.aborted,
    knownTerminalOutcome: Boolean(known), cleanupRequired: true, activityFenceRetained: true,
    limitation: 'Parent must independently settle original test descendants before exact owned cleanup. A failed test does not cancel cleanup; never replay this attempted test window.' };
  if (fs.existsSync(`${output}/tests.log`)) result.logSha256 = hash(fs.readFileSync(`${output}/tests.log`));
  save('tests.result.json', result);
  process.exitCode = !error && known && outcome.exitCode === 0 ? 0 : 1;
  process.stdout.write(JSON.stringify({ attempted, outcome, error: Boolean(error), cleanupRequired: true }) + '\n');
  process.removeListener('SIGINT', onInt);
  process.removeListener('SIGTERM', onTerm);
}
