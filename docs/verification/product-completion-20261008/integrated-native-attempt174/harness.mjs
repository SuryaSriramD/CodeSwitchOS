// Disabled BASE-03 preparation. Successful173 and separate owner settlement are mandatory.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { runCommand } from '../../../scripts/qualification-run.mjs';
import { sourceSnapshot, validateSnapshot, unchanged } from '../../../scripts/release-evidence.mjs';
const here = dirname(fileURLToPath(import.meta.url));
const root = fs.realpathSync(resolve(here, '../../..'));
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const assert = (value, message) => { if (!value) throw Error(message); };
const pinned = (path, digest) => {
  assert(typeof path === 'string' && typeof digest === 'string' && /^[a-f0-9]{64}$/.test(digest), 'Missing evidence pin');
  const bytes = fs.readFileSync(resolve(root, path));
  assert(hash(bytes) === digest, `Changed evidence: ${path}`); return bytes;
};
const configBytes = fs.readFileSync(resolve(here, process.argv[2] ?? 'configuration-v1.json'));
const config = JSON.parse(configBytes);
assert(config.enabled === true, 'Disabled preparation; actual successful173 pins and lead activation required');
assert(process.argv.length <= 3, 'Only one configuration path accepted');
assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1'
  && process.env.CARGO_TARGET_DIR === config.cargoTargetDirectory, 'Reviewed offline single-job internal Cargo lane required');
const priorDir = 'docs/verification/product-completion-20261008/integrated-native-attempt173';
const originalDir = 'docs/verification/product-completion-20261008/baseline-candidate172';
const acceptedDir = 'docs/verification/product-completion-20261008/integrated-native-attempt171';
const priorFences = [resolve(root, 'target/completion172/active-native'), resolve(root, `${priorDir}/active-native`)];
const output = resolve(root, 'docs/verification/product-completion-20261008/integrated-native-attempt174');
const names = [
  "native_activity::github_publication_workflow::tests::actual_original_worker_precedes_release_and_stop_is_independent_of_native_waits",
  "native_activity::github_publication_workflow::tests::actual_tls_join_never_blocks_status_stop_or_original_slot",
  "native_activity::github_publication_workflow::tests::original_preparation_retry_and_stop_cannot_manufacture_qualification",
  "native_activity::github_publication_workflow::tests::replaced_original_resource_entry_never_publishes_or_retires_another_owner"
];
const totalTests = 1516;
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const commands = [
  { name: 'format', command: native('fmt', '--all', '--check') },
  { name: 'clippy', command: native('clippy', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
  { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
  ...names.map((test, index) => ({ name: `case-${String(index + 1).padStart(2, '0')}`, test,
    command: native('test', '-p', 'codeswitch-desktop', '--lib', '--offline', '--locked', test, '--', '--exact', '--test-threads=1') })),
];
// The reviewed171 single-case parser is reused verbatim; this selection adds no diagnostic grammar.
const diagnosticPatterns = [];
function account(bytes, test, exitCode, totalTests) {
  const text = new TextDecoder('utf-8', { fatal: true }).decode(bytes);
  const lines = text.split(/\r?\n/), diagnostics = [], outcomes = [];
  const announcements = [], summaries = [], failureHeaders = [];
  let pending = false, pendingLine = null;
  const prefix = `test ${test} ... `;
  const diagnostic = (line, at) => {
    const format = diagnosticPatterns.findIndex(pattern => pattern.test(line));
    if (format < 0) return false;
    diagnostics.push({ line: at + 1, format: format + 1, text: line }); return true;
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (pending) {
      if (!line || diagnostic(line, i)) continue;
      assert(line === 'ok' || line === 'FAILED', 'Unknown text interrupted selected test status');
      outcomes.push({ name: test, status: line, startLine: pendingLine, statusLine: i + 1 }); pending = false; continue;
    }
    if (line.startsWith('test ') && !line.startsWith('test result: ')) {
      assert(line.startsWith(prefix), 'Unexpected selected test name or status');
      const tail = line.slice(prefix.length);
      if (tail === 'ok' || tail === 'FAILED') outcomes.push({ name: test, status: tail, startLine: i + 1, statusLine: i + 1 });
      else { assert(tail === '' || diagnostic(tail, i), 'Unrecognized interleaved diagnostic'); pending = true; pendingLine = i + 1; }
      continue;
    }
    if (diagnostic(line, i)) continue;
    assert(!/^(?:native initialization timeout:|ok$|FAILED$|ignored$)/.test(line), 'Unrecognized diagnostic or detached status');
    const announcement = /^running (\d+) tests?$/.exec(line);
    if (announcement) announcements.push({ line: i + 1, count: Number(announcement[1]) });
    const summary = /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/.exec(line);
    if (line.startsWith('test result: ')) assert(summary, 'Malformed terminal test summary');
    if (summary) summaries.push({ line: i + 1, status: summary[1], passed: Number(summary[2]), failed: Number(summary[3]), ignored: Number(summary[4]), measured: Number(summary[5]), filtered: Number(summary[6]), duration: summary[7] });
    if (/^---- .* stdout ----$/.test(line)) failureHeaders.push(line);
  }
  assert(!pending && announcements.length === 1 && announcements[0].count === 1 && outcomes.length === 1 && summaries.length === 1, 'Exactly one announced, explicit, completed selected outcome required');
  const outcome = outcomes[0], summary = summaries[0], passed = outcome.status === 'ok';
  assert(outcome.startLine > announcements[0].line && outcome.statusLine < summary.line, 'Outcome outside the original target');
  assert(summary.status === (passed ? 'ok' : 'FAILED') && summary.passed === Number(passed) && summary.failed === Number(!passed) && summary.ignored === 0 && summary.measured === 0 && summary.filtered === totalTests - 1, 'Summary differs from exact current membership/status');
  assert(exitCode === (passed ? 0 : 101), 'Exit does not match explicit libtest result');
  assert(!/^error\[E\d+\]:|^error: could not compile/m.test(text), 'Compilation failure is not a test failure');
  const footerStarts = lines.flatMap((line, i) => line === 'failures:' ? [i] : []);
  if (passed) assert(footerStarts.length === 0 && failureHeaders.length === 0 && !/^thread .* panicked at/m.test(text), 'A passing test contains failure evidence');
  else {
    assert(footerStarts.length === 2 && same(failureHeaders, [`---- ${test} stdout ----`]), 'Failed test footer is missing or ambiguous');
    const failedNames = lines.slice(footerStarts[1] + 1, summary.line - 1).filter(line => line.trim()).map(line => line.trim());
    assert(same(failedNames, [test]), 'Failure footer names differ from explicit selected outcome');
  }
  return { complete: true, outcome, summary, diagnostics, rawLogUnmodified: true };
}
const controller = new AbortController(), interruptSignals = [];
const onInt = () => { interruptSignals.push('SIGINT'); controller.abort(); };
const onTerm = () => { interruptSignals.push('SIGTERM'); controller.abort(); };
const save = (name, value) => fs.writeFileSync(resolve(output, name), JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
const results = []; let before, sourceStable = false, error = null, failure = null, outputCreated = false;
process.on('SIGINT', onInt); process.on('SIGTERM', onTerm);
try {
  try {
    assert(priorFences.every(fence => !fs.existsSync(fence)), 'Original172 or predecessor173 activity fence remains');
    pinned('scripts/qualification-run.mjs', config.helpers.runCommandSha256);
    pinned('scripts/release-evidence.mjs', config.helpers.releaseEvidenceSha256);
    const accepted = JSON.parse(pinned(`${acceptedDir}/source-after.json`, config.accepted171.sourceAfterSha256));
    const acceptedSettlement = JSON.parse(pinned(`${acceptedDir}/settlement.json`, config.accepted171.settlementSha256));
    validateSnapshot(accepted);
    assert(accepted.sha256 === config.accepted171.sourceSha256 && accepted.identitySha256 === config.accepted171.sourceIdentitySha256 && accepted.inputs.length === 2314, 'Accepted171 source identity mismatch');
    assert(acceptedSettlement.status === 'accepted-focused-initialization-diagnostics' && acceptedSettlement.actualOuterExit === 0 && acceptedSettlement.sourceStable === true && acceptedSettlement.sourceSha256 === accepted.sha256 && acceptedSettlement.sourceIdentitySha256 === accepted.identitySha256 && acceptedSettlement.processObservation?.psExit === 0 && same(acceptedSettlement.processObservation.matches, []), 'Accepted171 settlement mismatch');
    // Null future pins/session cannot pass: one boolean flip is never activation.
    const priorBefore = JSON.parse(pinned(`${priorDir}/source-before.json`, config.final173.sourceBeforeSha256));
    const prior = JSON.parse(pinned(`${priorDir}/source-after.json`, config.final173.sourceAfterSha256));
    const priorResult = JSON.parse(pinned(`${priorDir}/result.json`, config.final173.resultSha256));
    const settlement = JSON.parse(pinned(`${priorDir}/settlement.json`, config.final173.settlementSha256));
    validateSnapshot(priorBefore); validateSnapshot(prior); unchanged(priorBefore, prior);
    assert(Number.isSafeInteger(config.final173.actualOuterSession) && config.final173.actualOuterSession > 0, 'Actual173 session is unknown');
    assert(prior.sha256 === config.final173.sourceSha256 && prior.identitySha256 === config.final173.sourceIdentitySha256 && prior.inputs.length === 2314, 'Accepted173 source identity mismatch');
    assert(priorResult.status === 'passed' && priorResult.sourceStable === true && priorResult.error === null && priorResult.failure === null && priorResult.interrupted === false && same(priorResult.interruptSignals, []) && same(priorResult.notRun, []), 'Successful complete173 result required');
    assert(settlement.status === 'accepted-focused-join-fixture' && settlement.actualOuterSession === config.final173.actualOuterSession && settlement.actualOuterExit === 0 && typeof settlement.outerCompletionChunk === 'string' && settlement.outerCompletionChunk.length > 0 && settlement.sourceStable === true && settlement.sourceSha256 === prior.sha256 && settlement.sourceIdentitySha256 === prior.identitySha256 && settlement.sourceInputs === 2314 && settlement.processObservation?.psExit === 0 && same(settlement.processObservation.matches, []), 'Actual173 outer/independent owner settlement missing');
    for (const [path, sha256] of [['result.json', config.final173.resultSha256], ['source-before.json', config.final173.sourceBeforeSha256], ['source-after.json', config.final173.sourceAfterSha256]]) {
      assert(Array.isArray(settlement.evidence) && settlement.evidence.filter(item => item.path === path && item.sha256 === sha256).length === 1, 'Settlement does not bind original173 evidence');
    }
    const original = JSON.parse(pinned(`${originalDir}/desktop-case-outcomes.json`, config.originalOutcomesSha256));
    assert(original.length === totalTests && new Set(original.map(row => row.test)).size === totalTests, 'Original desktop membership is incomplete');
    const priorNames = original.filter(row => row.test.startsWith('native_activity::external_broker::joins::tests::') || row.test.startsWith('native_activity::external_grant::tests::')).map(row => row.test);
    assert(priorNames.length === 11, 'All eleven predecessor cases required');
    const priorCommands = [
      ...commands.slice(0, 3),
      ...priorNames.map((test, index) => ({ name: `case-${String(index + 1).padStart(2, '0')}`, test,
        command: native('test', '-p', 'codeswitch-desktop', '--lib', '--offline', '--locked', test, '--', '--exact', '--test-threads=1') })),
    ];
    assert(Array.isArray(priorResult.results) && priorResult.results.length === 14 && same(Object.keys(config.final173.accountingSha256).sort(), priorCommands.filter(c => c.test).map(c => c.name).sort()), 'Exact complete173 command/accounting selection required');
    for (const [index, command] of priorCommands.entries()) {
      const entry = priorResult.results[index];
      assert(entry.name === command.name && entry.test === command.test && same(entry.command, command.command) && entry.exitCode === 0 && entry.interrupted === false && entry.signal === null && !entry.spawnError && !entry.processOutcomeUnknown, 'Predecessor command is not an exact settled pass');
      assert(same(JSON.parse(fs.readFileSync(resolve(root, `${priorDir}/${command.name}.result.json`))), entry), 'Original173 command result differs');
      const bytes = pinned(`${priorDir}/${command.name}.log`, entry.logSha256);
      assert(bytes.length > 0 && bytes.length === entry.logBytes, 'Original173 log is missing or changed');
      if (command.test) {
        const retained = JSON.parse(pinned(`${priorDir}/${command.name}.accounting.json`, config.final173.accountingSha256[command.name]));
        assert(same(retained, account(bytes, command.test, 0, totalTests)), 'Original173 accounting differs from exact immutable log');
      }
    }
    const priorPackage = config.predecessorPatch.directory;
    const priorManifest = JSON.parse(pinned(`${priorPackage}/manifest-v1.json`, config.predecessorPatch.manifestSha256));
    pinned(`${priorPackage}/join-fixture-v1.patch`, config.predecessorPatch.patchSha256);
    pinned(`${priorPackage}/independent-review-v1.json`, config.predecessorPatch.reviewSha256);
    const priorChanged = ['apps/desktop/src-tauri/src/native_activity_external_broker_join_tests.rs', 'apps/desktop/src-tauri/src/native_activity_external_grant.rs'];
    assert(priorManifest.files.length === 2 && same(priorManifest.files.map(file => file.path).sort(), priorChanged), 'Predecessor must contain only reviewed173 delta');
    const priorExpected = accepted.inputs.map(input => {
      const change = priorManifest.files.find(file => file.path === input.path); if (!change) return input;
      assert(input.kind === 'file' && input.sha256 === change.base.sha256 && input.bytes === change.base.bytes && input.mode === Number.parseInt(change.base.mode.slice(2), 8) && change.after.mode === change.base.mode, '173 base differs from accepted171');
      const bytes = pinned(`${priorPackage}/source-v1/${change.path}`, change.after.sha256);
      assert(bytes.length === change.after.bytes, 'Reviewed173 after-image size mismatch');
      return { ...input, bytes: change.after.bytes, sha256: change.after.sha256 };
    });
    const priorGit = JSON.parse(JSON.stringify(accepted.git));
    for (const path of priorChanged) {
      assert(accepted.inputs.some(input => input.path === path) && !priorGit.dirty.some(entry => entry.path === path), 'Reviewed173 base path missing or dirty');
      priorGit.dirty.push({ path, index: ' ', worktree: 'M' });
    }
    priorGit.dirty.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
    assert(same(prior.inputs, priorExpected) && same(prior.git, priorGit) && same(prior.dependencies, accepted.dependencies) && same(prior.toolchain, accepted.toolchain), '173 source contains an unexpected delta');
    const affected = original.filter(row => row.test.startsWith('native_activity::github_publication_workflow::tests::'));
    assert(names.length === 4 && same(affected.map(row => row.test).sort(), [...names].sort()) && affected.filter(row => row.status === 'FAILED').length === 1 && affected.every(row => ['ok', 'FAILED'].includes(row.status)), 'Original complete workflow selection differs');
    const packageDir = config.patch.directory;
    const manifest = JSON.parse(pinned(`${packageDir}/manifest-v2.json`, config.patch.manifestSha256));
    pinned(`${packageDir}/workflow-fixture-v2.patch`, config.patch.patchSha256);
    pinned(`${packageDir}/independent-review-v2.json`, config.patch.reviewSha256);
    const changedPaths = ['apps/desktop/src-tauri/src/native_activity_github_publication_workflow_tests.rs'];
    assert(manifest.files.length === 1 && same(manifest.files.map(file => file.path).sort(), changedPaths), 'Only reviewed one-file workflow delta permitted');
    for (const change of manifest.files) {
      const baseBytes = pinned(`${packageDir}/base/${change.path}`, change.base.sha256);
      assert(baseBytes.length === change.base.bytes, 'Reviewed174 base image size mismatch');
      const bytes = pinned(`${packageDir}/source-v2/${change.path}`, change.after.sha256);
      assert(bytes.length === change.after.bytes && change.after.mode === change.base.mode, 'Reviewed after-image size/mode mismatch');
    }
    const support = manifest.readOnlySupport;
    const supportBytes = pinned(`${packageDir}/base/${support.path}`, support.sha256);
    assert(supportBytes.length === support.bytes && prior.inputs.some(input => input.path === support.path && input.sha256 === support.sha256 && input.bytes === support.bytes && input.mode === support.mode), 'Workflow runtime support differs from reviewed source');
    assert(!controller.signal.aborted && priorFences.every(fence => !fs.existsSync(fence)), 'Interrupted or predecessor active before output creation');
    assert(fs.realpathSync(dirname(output)) === dirname(output), 'Evidence parent must be canonical');
    fs.mkdirSync(output, { mode: 0o700 }); outputCreated = true;
    fs.mkdirSync(resolve(output, 'active-native'), { mode: 0o700 });
    save('owner.json', { pid: process.pid, ppid: process.ppid, at: new Date().toISOString(), runnerSha256: hash(fs.readFileSync(fileURLToPath(import.meta.url))), configSha256: hash(configBytes), priorOuterSession: config.final173.actualOuterSession });
    fs.writeFileSync(resolve(output, 'harness.mjs'), fs.readFileSync(fileURLToPath(import.meta.url)), { flag: 'wx', mode: 0o600 });
    save('configuration.json', config);
    save('plan.json', { scope: 'BASE-03 workflow fixture only; original assertions/deadlines preserved', commands, totalTests, selectedTests: names, noRetry: true, sourceCaptures: 'before/final; also after any known failed test before continuation', qualificationAccepted: false });
    before = await sourceSnapshot(root); validateSnapshot(before); save('source-before.json', before);
    const expected = prior.inputs.map(input => {
      const change = manifest.files.find(file => file.path === input.path); if (!change) return input;
      assert(input.kind === 'file' && input.sha256 === change.base.sha256 && input.bytes === change.base.bytes && input.mode === change.base.mode, 'Workflow fixture base differs from successful173');
      return { ...input, bytes: change.after.bytes, sha256: change.after.sha256 };
    });
    assert(changedPaths.every(path => prior.inputs.some(input => input.path === path)) && same(before.inputs, expected), 'Unexpected source delta');
    const expectedGit = JSON.parse(JSON.stringify(prior.git));
    for (const path of changedPaths) {
      assert(!expectedGit.dirty.some(entry => entry.path === path), 'Expected fixture base must be clean');
      expectedGit.dirty.push({ path, index: ' ', worktree: 'M' });
    }
    expectedGit.dirty.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
    assert(same(before.git, expectedGit) && same(before.dependencies, prior.dependencies) && same(before.toolchain, prior.toolchain), 'Unexpected checkout/dependency/toolchain delta');
    for (const command of commands) {
      assert(!controller.signal.aborted && priorFences.every(fence => !fs.existsSync(fence)), 'Interrupted or predecessor active before dispatch');
      const startedAt = new Date().toISOString(), started = process.hrtime.bigint();
      save(`${command.name}.started.json`, { ...command, startedAt });
      process.stdout.write(`Running ${command.name}\n`);
      const outcome = await runCommand(command.command, { root, logPath: resolve(output, `${command.name}.log`), signal: controller.signal });
      const bytes = fs.readFileSync(resolve(output, `${command.name}.log`));
      const entry = { ...command, startedAt, finishedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1000000n), ...outcome, logBytes: bytes.length, logSha256: hash(bytes) };
      results.push(entry); save(`${command.name}.result.json`, entry);
      assert(!controller.signal.aborted && !outcome.interrupted && !outcome.signal && !outcome.spawnError && !outcome.processOutcomeUnknown && Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0, 'Unknown or interrupted terminal outcome');
      if (command.test) {
        assert([0, 101].includes(outcome.exitCode), 'Non-libtest terminal failure');
        save(`${command.name}.accounting.json`, account(bytes, command.test, outcome.exitCode, totalTests));
      }
      if (outcome.exitCode !== 0) {
        failure = [failure, `${command.name} failed with exit ${outcome.exitCode}`].filter(Boolean).join('; ');
        if (!command.test) break;
        const observed = await sourceSnapshot(root); validateSnapshot(observed); save(`${command.name}.source-after.json`, observed); unchanged(before, observed);
        assert(!controller.signal.aborted, 'Interrupted after failed test settlement');
      }
    }
  } catch (caught) { error = caught.message; }
  if (outputCreated) {
    try {
      const after = await sourceSnapshot(root); validateSnapshot(after); save('source-after.json', after);
      assert(before, 'Initial source unavailable'); unchanged(before, after); sourceStable = true;
    } catch (caught) { error = [error, caught.message].filter(Boolean).join('; '); }
    const passed = !error && !failure && !controller.signal.aborted && sourceStable && results.length === commands.length;
    const notRun = commands.filter(command => !results.some(result => result.name === command.name)).map(command => ({ ...command, status: fs.existsSync(resolve(output, `${command.name}.started.json`)) ? 'incomplete' : 'not-run', reason: error ?? failure ?? 'Interrupted before completion' }));
    save('result.json', { status: passed ? 'passed' : error || controller.signal.aborted || !sourceStable ? 'incomplete' : 'failed', results, notRun, sourceStable, error, failure, interrupted: controller.signal.aborted, interruptSignals, activityFenceRetained: true, qualificationAccepted: false, limits: 'Focused fixture only. Actual outer exit and separate descendant settlement required; fence never removed automatically. Prior focused acceptance does not close original172 or full-candidate qualification.' });
    process.exitCode = passed ? 0 : 1;
  } else { process.exitCode = 1; process.stderr.write(`Preflight refused: ${error}\n`); }
} finally {
  process.removeListener('SIGINT', onInt); process.removeListener('SIGTERM', onTerm);
}
