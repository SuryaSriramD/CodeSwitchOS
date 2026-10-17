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
  const directory = fs.openSync(output, 'r');
  try { fs.fsyncSync(directory); } finally { fs.closeSync(directory); }
};
const command = ['/usr/bin/osascript', '-l', 'AppleScript', '-s', 'e', '-e',
  'do shell script "/sbin/ifconfig lo0 inet 127.0.0.2 netmask 0xffffffff alias" with administrator privileges with prompt "CodeSwitchOS: temporarily add 127.0.0.2/32 for the approved local tests."'];
const controller = new AbortController();
const signals = [];
const onInt = () => { signals.push('SIGINT'); controller.abort(); };
const onTerm = () => { signals.push('SIGTERM'); controller.abort(); };
let attempted = false;
let outcome;
let error;
assert(process.getuid() !== 0);
assert(!fs.existsSync(`${root}/target/completion172/active-native`));
assert(fs.existsSync(`${output}/active-native`));
assert(!fs.existsSync(`${output}/add.started.json`));
assert(!fs.existsSync(`${output}/add.result.json`));
save('add.owner.json', { at: new Date().toISOString(), pid: process.pid, ppid: process.ppid, command });
process.on('SIGINT', onInt);
process.on('SIGTERM', onTerm);
try {
  const intentBytes = fs.readFileSync(`${output}/intent.json`);
  assert.equal(hash(intentBytes), '90a96e7d33cd54ce2f9e87b5f9d29def35a464340346f4fbeac0b4b3f602bdf5');
  const intent = JSON.parse(intentBytes);
  assert.deepEqual(intent.addCommand, command);
  const settledBytes = fs.readFileSync(`${output}/prepare-settlement.json`);
  assert.equal(hash(settledBytes), intent.prepareSettlementSha256);
  const settled = JSON.parse(settledBytes);
  assert.equal(settled.actualOuterSession, 61361);
  assert.equal(settled.actualOuterExit, 0);
  assert.equal(settled.processObservation.psExit, 0);
  assert.deepEqual(settled.processObservation.matches, []);
  const source = await sourceSnapshot(root);
  unchanged(JSON.parse(fs.readFileSync(`${output}/source-before.json`)), source);
  save('source-before-add.json', source);
  for (const executable of intent.executables) {
    const bytes = fs.readFileSync(executable.path);
    assert.equal(bytes.length, executable.bytes);
    assert.equal(hash(bytes), executable.sha256);
  }
  assert(!controller.signal.aborted);
  const readback = spawnSync('/sbin/ifconfig', ['lo0'], { encoding: 'utf8', shell: false });
  assert.equal(readback.status, 0);
  assert.equal(readback.signal, null);
  assert(!readback.error);
  assert.equal(readback.stderr, '');
  const lines = readback.stdout.split(/\r?\n/).filter(line => line.trim()).map(line => line.trim().replace(/\s+/g, ' ')).sort();
  const baselineBytes = fs.readFileSync(`${output}/interface-before.result.json`);
  assert.equal(hash(baselineBytes), intent.beforeResultSha256);
  assert.deepEqual(lines, JSON.parse(baselineBytes).semanticLines);
  assert(!lines.some(line => /^inet 127\.0\.0\.2(?: |$)/.test(line)));
  save('add-preflight-readback.json', { at: new Date().toISOString(), exitCode: 0, stdout: readback.stdout, stderr: '', semanticLines: lines });
  assert(!controller.signal.aborted);
  save('add.started.json', { at: new Date().toISOString(), ownerPid: process.pid, operationId: intent.operationId, command, intentSha256: hash(intentBytes) });
  attempted = true;
  process.stdout.write(`Opening the approved native administrator dialog; original add owner ${process.pid}.\n`);
  outcome = await runCommand(command, { root, logPath: `${output}/add.log`, signal: controller.signal });
} catch (caught) {
  error = String(caught?.stack ?? caught);
} finally {
  try {
    const known = outcome && Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0 && !outcome.signal && !outcome.interrupted && !outcome.spawnError && !outcome.processOutcomeUnknown;
    const result = { at: new Date().toISOString(), attempted, command, outcome, error, signals, interrupted: controller.signal.aborted,
      knownTerminalOutcome: Boolean(known), aliasOwnershipEstablished: false, testsExecuted: false, activityFenceRetained: true,
      limitation: 'Parent must independently settle this original owner and verify the sole interface delta before accepting ownership or running tests. Never replay an attempted add.' };
    if (fs.existsSync(`${output}/add.log`)) result.logSha256 = hash(fs.readFileSync(`${output}/add.log`));
    save('add.result.json', result);
    process.exitCode = !error && known && outcome.exitCode === 0 && !controller.signal.aborted ? 0 : 1;
    process.stdout.write(JSON.stringify({ attempted, exitCode: outcome?.exitCode, signal: outcome?.signal, interrupted: controller.signal.aborted, error: Boolean(error), aliasOwnershipEstablished: false }) + '\n');
  } finally {
    process.removeListener('SIGINT', onInt);
    process.removeListener('SIGTERM', onTerm);
  }
}
