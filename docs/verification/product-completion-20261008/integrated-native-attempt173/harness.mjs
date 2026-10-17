// Disabled BASE-03 preparation. Final172 evidence and separate owner settlement are mandatory.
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
assert(config.enabled === true, 'Disabled preparation; actual final172 pins and lead activation required');
assert(process.argv.length <= 3, 'Only one configuration path accepted');
assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1'
  && process.env.CARGO_TARGET_DIR === config.cargoTargetDirectory, 'Reviewed offline single-job internal Cargo lane required');
const priorDir = 'docs/verification/product-completion-20261008/baseline-candidate172';
const acceptedDir = 'docs/verification/product-completion-20261008/integrated-native-attempt171';
const priorFence = resolve(root, 'target/completion172/active-native');
const output = resolve(root, 'docs/verification/product-completion-20261008/integrated-native-attempt173');
const names = [
  "native_activity::external_broker::joins::tests::actual_join_is_retained_before_metadata_contention_and_status_never_reschedules",
  "native_activity::external_broker::joins::tests::actual_mcp_status_and_stop_reply_before_original_starter_tls_cleanup_is_released",
  "native_activity::external_broker::joins::tests::native_starter_join_result_precedes_panic_payload_destructor_and_observer_completion",
  "native_activity::external_grant::tests::actual_worker_handle_precedes_release_and_status_stop_never_wait_for_runtime_or_owner",
  "native_activity::external_grant::tests::explicit_read_only_inspection_after_join_gets_distinct_poll_identity_without_retrying_approval",
  "native_activity::external_grant::tests::join_regressions::original_consent_result_survives_ledger_contention_without_another_observer",
  "native_activity::external_grant::tests::join_regressions::status_list_and_stop_return_before_original_consent_tls_teardown",
  "native_activity::external_grant::tests::queued_stop_and_capture_block_worker_before_consent_source_or_store_effect",
  "native_activity::external_grant::tests::repeated_concurrent_approval_cannot_spawn_another_original_stage",
  "native_activity::external_grant::tests::unknown_setup_closed_admission_and_ledger_contention_refuse_without_backend_wait",
  "native_activity::external_grant::tests::unregistered_setup_refuses_consent_but_retains_original_for_status_and_stop"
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
    assert(!fs.existsSync(priorFence), 'Original172 activity fence remains');
    pinned('scripts/qualification-run.mjs', config.helpers.runCommandSha256);
    pinned('scripts/release-evidence.mjs', config.helpers.releaseEvidenceSha256);
    const accepted = JSON.parse(pinned(`${acceptedDir}/source-after.json`, config.accepted171.sourceAfterSha256));
    const acceptedSettlement = JSON.parse(pinned(`${acceptedDir}/settlement.json`, config.accepted171.settlementSha256));
    validateSnapshot(accepted);
    assert(accepted.sha256 === config.accepted171.sourceSha256 && accepted.identitySha256 === config.accepted171.sourceIdentitySha256 && accepted.inputs.length === 2314, 'Accepted171 source identity mismatch');
    assert(acceptedSettlement.status === 'accepted-focused-initialization-diagnostics' && acceptedSettlement.actualOuterExit === 0 && acceptedSettlement.sourceStable === true && acceptedSettlement.sourceSha256 === accepted.sha256 && acceptedSettlement.sourceIdentitySha256 === accepted.identitySha256 && acceptedSettlement.processObservation?.psExit === 0 && same(acceptedSettlement.processObservation.matches, []), 'Accepted171 settlement mismatch');
    // Null preparation pins cannot pass pinned(); a boolean flip alone cannot activate this runner.
    const priorBefore = JSON.parse(pinned(`${priorDir}/source-before.json`, config.final172.sourceBeforeSha256));
    const prior = JSON.parse(pinned(`${priorDir}/source-after.json`, config.final172.sourceAfterSha256));
    const priorResult = JSON.parse(pinned(`${priorDir}/result.json`, config.final172.resultSha256));
    const checks = JSON.parse(pinned(`${priorDir}/checks.json`, config.final172.checksSha256));
    const outer = JSON.parse(pinned('target/completion172/outer-result.json', config.final172.outerResultSha256));
    const settlement = JSON.parse(pinned(`${priorDir}/settlement.json`, config.final172.settlementSha256));
    validateSnapshot(priorBefore); validateSnapshot(prior); unchanged(priorBefore, prior); unchanged(accepted, prior);
    assert(priorResult.schema === 1 && ['passed', 'failed'].includes(priorResult.status) && priorResult.sourceStable === true && typeof priorResult.finishedAt === 'string' && priorResult.checksPath === `${priorDir}/checks.json`, 'Missing stable final172 result');
    assert(same(outer.result, priorResult) && Array.isArray(outer.signals) && typeof outer.interrupted === 'boolean', 'Final172 outer result differs from retained inner result');
    const expectedOuterExit = !outer.error && !outer.interrupted && priorResult.status === 'passed' ? 0 : 1;
    assert(settlement.actualOuterSession === 71041 && settlement.actualOuterExit === expectedOuterExit && settlement.sourceStable === true && settlement.sourceSha256 === prior.sha256 && settlement.sourceIdentitySha256 === prior.identitySha256 && settlement.processObservation?.psExit === 0 && same(settlement.processObservation.matches, []), 'Actual final172 outer/owner settlement missing');
    assert(Array.isArray(checks) && checks.length === 11 && same(checks.slice(0, 10).map(c => c.name), ['format', 'clippy', 'msrv', 'native', 'packaging', 'typecheck', 'frontend', 'ide-services', 'editor-browser', 'build']), 'Final172 check selection differs');
    const integrity = checks[10];
    assert(integrity.name === 'Source identity remained unchanged' && integrity.status === 'passed' && integrity.evidence.some(e => e.path === `${priorDir}/source-after.json` && e.sha256 === config.final172.sourceAfterSha256), 'Final172 source integrity record missing');
    const original = JSON.parse(pinned(`${priorDir}/desktop-case-outcomes.json`, config.originalOutcomesSha256));
    assert(original.length === totalTests && new Set(original.map(row => row.test)).size === totalTests, 'Original desktop membership is incomplete');
    const affected = original.filter(row => row.test.startsWith('native_activity::external_broker::joins::tests::') || row.test.startsWith('native_activity::external_grant::tests::'));
    assert(names.length === 11 && same(affected.map(row => row.test).sort(), [...names].sort()) && affected.filter(row => row.status === 'FAILED').length === 2 && affected.every(row => ['ok', 'FAILED'].includes(row.status)), 'Original complete affected selection differs');
    const packageDir = config.patch.directory;
    const manifest = JSON.parse(pinned(`${packageDir}/manifest-v1.json`, config.patch.manifestSha256));
    pinned(`${packageDir}/join-fixture-v1.patch`, config.patch.patchSha256);
    pinned(`${packageDir}/independent-review-v1.json`, config.patch.reviewSha256);
    const changedPaths = ['apps/desktop/src-tauri/src/native_activity_external_broker_join_tests.rs', 'apps/desktop/src-tauri/src/native_activity_external_grant.rs'];
    assert(manifest.files.length === 2 && same(manifest.files.map(file => file.path).sort(), changedPaths), 'Only reviewed two-file fixture delta permitted');
    for (const change of manifest.files) {
      const bytes = pinned(`${packageDir}/source-v1/${change.path}`, change.after.sha256);
      assert(bytes.length === change.after.bytes && change.after.mode === change.base.mode, 'Reviewed after-image size/mode mismatch');
    }
    assert(!controller.signal.aborted && !fs.existsSync(priorFence), 'Interrupted or predecessor active before output creation');
    assert(fs.realpathSync(dirname(output)) === dirname(output), 'Evidence parent must be canonical');
    fs.mkdirSync(output, { mode: 0o700 }); outputCreated = true;
    fs.mkdirSync(resolve(output, 'active-native'), { mode: 0o700 });
    save('owner.json', { pid: process.pid, ppid: process.ppid, at: new Date().toISOString(), runnerSha256: hash(fs.readFileSync(fileURLToPath(import.meta.url))), configSha256: hash(configBytes), priorOuterSession: 71041 });
    fs.writeFileSync(resolve(output, 'harness.mjs'), fs.readFileSync(fileURLToPath(import.meta.url)), { flag: 'wx', mode: 0o600 });
    save('configuration.json', config);
    save('plan.json', { scope: 'BASE-03 negative broker-join fixture only; all original deadlines/assertions unchanged', commands, totalTests, selectedTests: names, noRetry: true, sourceCaptures: 'before/final; also after any known failed test before continuation', qualificationAccepted: false });
    before = await sourceSnapshot(root); validateSnapshot(before); save('source-before.json', before);
    const expected = prior.inputs.map(input => {
      const change = manifest.files.find(file => file.path === input.path); if (!change) return input;
      assert(input.kind === 'file' && input.sha256 === change.base.sha256 && input.bytes === change.base.bytes && input.mode === Number.parseInt(change.base.mode.slice(2), 8), 'Fixture base differs from accepted171/final172');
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
      assert(!controller.signal.aborted && !fs.existsSync(priorFence), 'Interrupted or original172 active before dispatch');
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
    save('result.json', { status: passed ? 'passed' : error || controller.signal.aborted || !sourceStable ? 'incomplete' : 'failed', results, notRun, sourceStable, error, failure, interrupted: controller.signal.aborted, interruptSignals, activityFenceRetained: true, qualificationAccepted: false, limits: 'Focused fixture only. Actual outer exit and separate descendant settlement required; fence never removed automatically. Failed original172 qualification is not converted into acceptance.' });
    process.exitCode = passed ? 0 : 1;
  } else { process.exitCode = 1; process.stderr.write(`Preflight refused: ${error}\n`); }
} finally {
  process.removeListener('SIGINT', onInt); process.removeListener('SIGTERM', onTerm);
}
