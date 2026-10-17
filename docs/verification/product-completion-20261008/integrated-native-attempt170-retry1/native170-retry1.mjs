// BASE-03 preparation only. Run only with a separately reviewed activated config.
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
const assert = (value, label) => { if (!value) throw Error(label); };
const read = path => fs.readFileSync(resolve(root, path));
const pinned = (path, sha256) => {
  assert(typeof sha256 === 'string' && /^[a-f0-9]{64}$/.test(sha256), `Missing pin: ${path}`);
  const bytes = read(path); assert(hash(bytes) === sha256, `Changed evidence: ${path}`); return bytes;
};
const configBytes = fs.readFileSync(resolve(here, process.argv[2] ?? 'configuration-v1.json'));
const config = JSON.parse(configBytes);
assert(config.enabled === true, 'Disabled preparation; accepted169 and lead activation required');
assert(process.argv.length <= 3, 'Only one configuration path is accepted');
assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1', 'Offline single-job lane required');
const output = resolve(root, 'docs/verification/product-completion-20261008/integrated-native-attempt170-retry1');
const priorDir = 'docs/verification/product-completion-20261008/integrated-native-attempt169';
const names = [
  'supervisor_instructions::tests::accepted_failed_review_is_explicitly_reselected_after_delivery_and_decided_once',
  'supervisor_instructions::tests::exact_retry_preserves_original_receipt_and_successful_action_is_single_use',
  'supervisor_instructions::tests::large_decided_backlog_advances_in_bounded_bookkeeping_without_model_decisions',
  'supervisor_instructions_desktop::tests::nested_summary_string_and_evidence_bounds_are_independent',
  'supervisor_instructions_desktop::tests::pagination_authenticates_fixed_bounds_target_and_current_progress',
];
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const commands = [
  { name: 'format', command: native('fmt', '--all', '--check') },
  { name: 'clippy', command: native('clippy', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
  { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
  ...names.map((test, i) => ({ name: `supervisor-${i + 1}`, test, command: native('test', '-p', 'codeswitch-orchestrator', '--lib', '--offline', '--locked', test, '--', '--exact', '--test-threads=1') })),
];
// Only complete reviewed diagnostic records may interrupt an explicit libtest
// start/status line. Raw bytes are never normalized or replaced on disk.
const boolean = '(?:true|false)', number = '[0-9]+';
const diagnosticPatterns = [
  new RegExp(`^admission profile rejection: stage=1 clock_compared=${boolean} compared_now_ms=${number} expires_at_ms=${number} nil_id=${boolean} revoked=${boolean} invalid_hash=${boolean} expired=${boolean} nil_evidence=${boolean} duplicate_id=${boolean}$`),
  new RegExp(`^admission profile rejection: stage=2 clock_compared=${boolean} compared_now_ms=${number} expires_at_ms=${number} revoked=${boolean} expired=${boolean} connection_mismatch=${boolean} role_mismatch=${boolean}$`),
  new RegExp(`^supervisor fixture failure: stage=[123] started_at_ms=${number} observed_at_ms=${number} fixture_elapsed_ms=${number} stage_elapsed_ms=${number}$`),
];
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
    assert(!/^(?:admission profile rejection:|supervisor fixture failure:|ok$|FAILED$|ignored$)/.test(line), 'Unrecognized diagnostic or detached status');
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
const controller = new AbortController();
const interruptSignals = [];
const stop = signal => { interruptSignals.push(signal); controller.abort(); };
const onInt = () => stop('SIGINT'), onTerm = () => stop('SIGTERM');
const save = (name, value) => fs.writeFileSync(resolve(output, name), JSON.stringify(value, null, 2) + '\n', { flag: 'wx', mode: 0o600 });
const results = []; let before, after, sourceStable = false, error = null, outputCreated = false;
process.on('SIGINT', onInt); process.on('SIGTERM', onTerm);
try {
  try {
    assert(!fs.existsSync(resolve(root, priorDir, 'active-native')), 'Native169 activity fence remains');
    pinned('target/completion169/run.mjs', config.predecessor.runnerSha256);
    pinned('scripts/qualification-run.mjs', config.helpers.runCommandSha256);
    pinned('scripts/release-evidence.mjs', config.helpers.releaseEvidenceSha256);
    const prior = JSON.parse(pinned(`${priorDir}/source-after.json`, config.predecessor.sourceAfterSha256));
    const priorResult = JSON.parse(pinned(`${priorDir}/result.json`, config.predecessor.resultSha256));
    const settlement = JSON.parse(pinned(`${priorDir}/settlement.json`, config.predecessor.settlementSha256));
    const verified = JSON.parse(pinned(config.predecessor.verificationPath, config.predecessor.verificationSha256));
    validateSnapshot(prior);
    assert(prior.schema === 2 && prior.sha256 === config.predecessor.sourceSha256 && prior.identitySha256 === config.predecessor.sourceIdentitySha256, 'Native169 source identity mismatch');
    assert(priorResult.status === 'passed' && priorResult.sourceStable === true && priorResult.results.length === 4 && priorResult.results.every(r => r.exitCode === 0 && !r.signal && !r.interrupted && !r.spawnError), 'Native169 original commands did not pass');
    assert(settlement.actualOuterExit === 0 && settlement.sourceStable === true && /^accepted/.test(settlement.status) && settlement.sourceSha256 === prior.sha256 && settlement.sourceIdentitySha256 === prior.identitySha256 && settlement.processObservation?.psExit === 0 && same(settlement.processObservation.matches, []), 'Native169 accepted settlement absent');
    assert(verified.evidenceVerified === true && verified.selected === 126 && verified.counts?.passed === 126 && verified.counts.failed === 0 && verified.counts.ignored === 0 && verified.sourceSha256 === prior.sha256 && verified.sourceIdentitySha256 === prior.identitySha256, 'Native169 complete independent accounting absent');
    const original = JSON.parse(pinned('docs/verification/product-completion-20261008/integrated-native-attempt167/selected-tests.json', config.originalSelectionSha256));
    assert(original.length === 2467 && names.every(n => original.includes(n)) && new Set(names).size === 5, 'Five original selected names required');
    const totalTests = original.length + 2; // Only the two accepted169 test additions.
    const manifest = JSON.parse(pinned('target/completion170/profile-diagnostics/manifest-v2.json', config.patch.manifestSha256));
    pinned(manifest.patch.path, config.patch.patchSha256);
    pinned(config.patch.reviewPath, config.patch.reviewSha256);
    assert(manifest.files.length === 2 && same(manifest.files.map(f => f.path).sort(), ['crates/orchestrator/src/admission.rs', 'crates/orchestrator/src/supervisor_instructions_tests.rs']), 'Only the reviewed two-file diagnostics increment');
    assert(!controller.signal.aborted, 'Interrupted before output creation');
    fs.mkdirSync(output, { mode: 0o700 }); outputCreated = true;
    fs.mkdirSync(resolve(output, 'active-native'), { mode: 0o700 });
    save('owner.json', { pid: process.pid, ppid: process.ppid, at: new Date().toISOString(), runnerSha256: hash(fs.readFileSync(fileURLToPath(import.meta.url))), configSha256: hash(configBytes) });
    save('configuration.json', config);
    save('plan.json', { scope: 'BASE-03 failure-only profile diagnostics; original five tests, assertions and deadlines unchanged', commands, selectedTests: names, currentTotalTests: totalTests, noRetry: true, qualificationAccepted: false });
    before = await sourceSnapshot(root); validateSnapshot(before); save('source-before.json', before);
    const expected = prior.inputs.map(input => {
      const change = manifest.files.find(f => f.path === input.path); if (!change) return input;
      assert(input.kind === 'file' && input.sha256 === change.beforeSha256 && input.mode === change.mode, 'Diagnostics base differs from accepted169');
      const bytes = pinned(change.afterPath, change.afterSha256);
      return { ...input, bytes: bytes.length, sha256: change.afterSha256 };
    });
    assert(same(before.inputs, expected), 'Source differs beyond the exact two diagnostic after-images');
    const expectedGit = JSON.parse(JSON.stringify(prior.git));
    const newlyDirty = 'crates/orchestrator/src/admission.rs';
    assert(!expectedGit.dirty.some(entry => entry.path === newlyDirty), 'Expected admission base must be clean');
    expectedGit.dirty.push({ path: newlyDirty, index: ' ', worktree: 'M' });
    expectedGit.dirty.sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0);
    assert(same(before.git, expectedGit) && same(before.dependencies, prior.dependencies) && same(before.toolchain, prior.toolchain), 'Unexpected Git, dependency or toolchain delta');
    sourceStable = true;
    for (const command of commands) {
      assert(!controller.signal.aborted, 'Interrupted before command dispatch');
      const startedAt = new Date().toISOString(), started = process.hrtime.bigint();
      save(`${command.name}.started.json`, { ...command, startedAt });
      process.stdout.write(`Running ${command.name}\n`);
      const outcome = await runCommand(command.command, { root, logPath: resolve(output, `${command.name}.log`), signal: controller.signal });
      const bytes = fs.readFileSync(resolve(output, `${command.name}.log`));
      const entry = { ...command, startedAt, finishedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1000000n), ...outcome, logBytes: bytes.length, logSha256: hash(bytes) };
      // Publish the original terminal outcome first, even if accounting refuses.
      results.push(entry); save(`${command.name}.result.json`, entry);
      assert(!controller.signal.aborted && !outcome.interrupted && !outcome.signal && !outcome.spawnError && !outcome.processOutcomeUnknown && Number.isInteger(outcome.exitCode) && outcome.exitCode >= 0, 'Unknown or interrupted terminal outcome');
      if (command.test) {
        assert([0, 101].includes(outcome.exitCode), 'Non-libtest terminal failure');
        const accounting = account(bytes, command.test, outcome.exitCode, totalTests);
        save(`${command.name}.accounting.json`, accounting);
      } else assert(outcome.exitCode === 0, 'Prerequisite command failed');
      const observed = await sourceSnapshot(root); validateSnapshot(observed);
      save(`${command.name}.source-after.json`, observed); unchanged(before, observed);
      assert(!controller.signal.aborted, 'Interrupted after command completion');
      // A complete ordinary test failure is retained, then the next exact case
      // may run only after this unchanged-source check. There is no retry.
    }
  } catch (caught) { error = caught.message; }
  if (outputCreated) {
    try {
      after = await sourceSnapshot(root); validateSnapshot(after); save('source-after.json', after);
      assert(before, 'No initial source snapshot'); unchanged(before, after); sourceStable = true;
    } catch (caught) { sourceStable = false; error = [error, caught.message].filter(Boolean).join('; '); }
    const completed = !error && !controller.signal.aborted && sourceStable && results.length === commands.length;
    const allPassed = completed && results.every(r => r.exitCode === 0);
    // Synchronous exclusive publication and exit assignment share one JS turn;
    // the finally removes handlers before an external owner accepts outer exit.
    save('result.json', { status: allPassed ? 'passed' : completed ? 'failed' : 'incomplete', results, sourceStable, error, interrupted: controller.signal.aborted, interruptSignals, activityFenceRetained: true, qualificationAccepted: false, limits: 'Exact diagnostic coverage only. Actual outer exit and separate descendant settlement are mandatory; no automatic fence removal.' });
    process.exitCode = allPassed ? 0 : 1;
  } else { process.exitCode = 1; process.stderr.write(`Preflight refused: ${error}\n`); }
} finally {
  process.removeListener('SIGINT', onInt); process.removeListener('SIGTERM', onTerm);
}
