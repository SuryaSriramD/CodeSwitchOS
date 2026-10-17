import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { spawnSync } from 'node:child_process';
import { runCommand } from '../../scripts/qualification-run.mjs';

const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output = `${root}/docs/verification/product-completion-20261008/baseline-sequence-20261017/loopback-prerequisite176/window`;
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const save = (name, value) => {
  const fd = fs.openSync(`${output}/${name}`, 'wx', 0o600);
  try { fs.writeFileSync(fd, JSON.stringify(value, null, 2) + '\n'); fs.fsyncSync(fd); }
  finally { fs.closeSync(fd); }
};
const command = ['/usr/bin/osascript', '-l', 'AppleScript', '-s', 'e', '-e',
  'do shell script "/sbin/ifconfig lo0 inet 127.0.0.2 -alias" with administrator privileges with prompt "CodeSwitchOS: remove only the temporary 127.0.0.2 test address added by this operation."'];
const intentBytes = fs.readFileSync(`${output}/intent.json`);
assert.equal(hash(intentBytes), '90a96e7d33cd54ce2f9e87b5f9d29def35a464340346f4fbeac0b4b3f602bdf5');
const intent = JSON.parse(intentBytes);
assert.deepEqual(command, intent.removeOnlyOwnedCommand);
assert(process.getuid() !== 0);
assert(fs.existsSync(`${output}/active-native`));
assert(!fs.existsSync(`${output}/remove.started.json`));
assert(!fs.existsSync(`${output}/remove.result.json`));
save('remove.owner.json', { at: new Date().toISOString(), pid: process.pid, ppid: process.ppid, operationId: intent.operationId, command });
let attempted = false;
let outcome;
let error;
try {
  const addBytes = fs.readFileSync(`${output}/add-settlement.json`);
  assert.equal(hash(addBytes), '58199796f3149c2eabde71303c6f710663f01ba7eeb3fc76d6c332607d5c85cf');
  const add = JSON.parse(addBytes);
  assert.equal(add.operationId, intent.operationId);
  assert.equal(add.ownsAddedAddress, true);
  const settled = JSON.parse(fs.readFileSync(`${output}/tests-settlement.json`));
  assert.equal(settled.operationId, intent.operationId);
  assert.equal(settled.actualOuterSession, 30377);
  assert([0, 1].includes(settled.actualOuterExit));
  assert.equal(settled.processObservation.psExit, 0);
  assert.deepEqual(settled.processObservation.matches, []);
  assert.equal(settled.testResultSha256, hash(fs.readFileSync(`${output}/tests.result.json`)));
  const testResult = JSON.parse(fs.readFileSync(`${output}/tests.result.json`));
  assert.equal(testResult.knownTerminalOutcome, true);
  assert.equal(testResult.interrupted, false);
  const readback = spawnSync('/sbin/ifconfig', ['lo0'], { encoding: 'utf8', shell: false });
  assert.equal(readback.status, 0);
  assert.equal(readback.signal, null);
  assert(!readback.error);
  assert.equal(readback.stderr, '');
  const lines = readback.stdout.split(/\r?\n/).filter(line => line.trim()).map(line => line.trim().replace(/\s+/g, ' ')).sort();
  assert.deepEqual(lines, add.interface.semanticLines);
  save('remove-preflight-readback.json', { at: new Date().toISOString(), exitCode: 0, stdout: readback.stdout, semanticLines: lines });
  save('remove.started.json', { at: new Date().toISOString(), ownerPid: process.pid, operationId: intent.operationId, command, intentSha256: hash(intentBytes) });
  attempted = true;
  process.stdout.write(`Removing only the approved owned address; original owner ${process.pid}.\n`);
  outcome = await runCommand(command, { root, logPath: `${output}/remove.log` });
} catch (caught) {
  error = String(caught?.stack ?? caught);
} finally {
  const known = outcome && Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0 && !outcome.signal && !outcome.interrupted && !outcome.spawnError;
  const result = { at: new Date().toISOString(), operationId: intent.operationId, attempted, command, outcome, error,
    knownTerminalOutcome: Boolean(known), activityFenceRetained: true,
    limitation: 'Parent must independently settle original cleanup owners and verify exact baseline interface restoration. Never automatically replay attempted removal.' };
  if (fs.existsSync(`${output}/remove.log`)) result.logSha256 = hash(fs.readFileSync(`${output}/remove.log`));
  save('remove.result.json', result);
  process.exitCode = !error && known && outcome.exitCode === 0 ? 0 : 1;
  process.stdout.write(JSON.stringify({ attempted, outcome, error: Boolean(error), hostRestorationVerified: false }) + '\n');
}
