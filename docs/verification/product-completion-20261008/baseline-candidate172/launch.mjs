import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { runCommand, runQualification } from '../../scripts/qualification-run.mjs';
import { sourceSnapshot, unchanged } from '../../scripts/release-evidence.mjs';

const root = fileURLToPath(new URL('../../', import.meta.url));
const prep = fileURLToPath(new URL('./', import.meta.url));
const output = 'docs/verification/product-completion-20261008/baseline-candidate172';
const predecessor = `${root}docs/verification/product-completion-20261008/integrated-native-attempt171/`;
const sha = bytes => createHash('sha256').update(bytes).digest('hex');
const save = (name, value) => {
  const fd = fs.openSync(`${prep}${name}`, 'wx', 0o600);
  try { fs.writeFileSync(fd, JSON.stringify(value, null, 2) + '\n'); fs.fsyncSync(fd); }
  finally { fs.closeSync(fd); }
};
const suites = ['format', 'clippy', 'msrv', 'native', 'packaging', 'typecheck', 'frontend', 'ide-services', 'editor-browser', 'build'];
const controller = new AbortController();
const signals = [];
const onInt = () => { signals.push('SIGINT'); controller.abort(); };
const onTerm = () => { signals.push('SIGTERM'); controller.abort(); };
let owned = false;
let result;
let error;
process.on('SIGINT', onInt);
process.on('SIGTERM', onTerm);
try {
  assert.equal(sha(fs.readFileSync(`${predecessor}settlement.json`)), '5b8d90e9d7558e3eeaddef9dc37e4e206e47970ce7a080699e6b961a65bc0766');
  assert.equal(sha(fs.readFileSync(`${root}scripts/qualification-run.mjs`)), '767116623839dae2ef20f4f1508e1ce3102e1092a302d3e23cd5eda53d26489d');
  assert(!fs.existsSync(`${predecessor}active-native`));
  assert(!fs.existsSync(`${root}${output}`));
  const before = JSON.parse(fs.readFileSync(`${predecessor}source-after.json`, 'utf8'));
  unchanged(before, JSON.parse(fs.readFileSync(`${prep}source-preflight.json`, 'utf8')));
  assert(!controller.signal.aborted);
  fs.mkdirSync(`${prep}active-native`, { mode: 0o700 });
  owned = true;
  save('owner.json', { pid: process.pid, ppid: process.ppid, at: new Date().toISOString(), output, suites,
    sourceSha256: before.sha256, sourceIdentitySha256: before.identitySha256,
    runnerSha256: sha(fs.readFileSync(fileURLToPath(import.meta.url))),
    environment: { CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE, CARGO_BUILD_JOBS: process.env.CARGO_BUILD_JOBS, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR },
    limitation: 'No administrator operation. Known endpoint prerequisites remain unresolved. Activity fence retained for separate outer/process settlement.' });
  process.stdout.write(`Qualification172 owner ${process.pid}; output ${output}\n`);
  result = await runQualification({ root, output, suites, signal: controller.signal,
    snapshot: async directory => { const current = await sourceSnapshot(directory); unchanged(before, current); return current; },
    execute: async (command, options) => {
      const outcome = await runCommand(command, options);
      const nativeTest = command[0] === 'node' && command[1] === 'scripts/native.mjs' && command[2] === 'cargo' && command[3] === 'test';
      if (outcome.signal || outcome.spawnError || outcome.processOutcomeUnknown || outcome.interrupted || outcome.exitCode === null || outcome.exitCode === undefined || (nativeTest && ![0, 101].includes(outcome.exitCode))) controller.abort();
      return outcome;
    },
    report: message => process.stdout.write(`${new Date().toISOString()} ${message}\n`),
  });
} catch (caught) {
  error = String(caught?.stack ?? caught);
  process.stderr.write(`${error}\n`);
} finally {
  if (owned) save('outer-result.json', { at: new Date().toISOString(), result, error, signals,
    interrupted: controller.signal.aborted, activityFenceRetained: true, qualificationAccepted: false,
    limitations: 'Inner summaries do not certify descendant settlement or installed acceptance. Any signal during finalization overrides a successful inner result.' });
  process.exitCode = !error && !controller.signal.aborted && result?.status === 'passed' ? 0 : 1;
  process.removeListener('SIGINT', onInt);
  process.removeListener('SIGTERM', onTerm);
}
