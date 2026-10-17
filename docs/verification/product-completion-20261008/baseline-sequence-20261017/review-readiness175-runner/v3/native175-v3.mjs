// Disabled BASE-03 preparation. Successful174-isolation1 evidence and independent owner settlement are mandatory.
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
const configBytes = fs.readFileSync(resolve(here, process.argv[2] ?? 'configuration-v3.json'));
const config = JSON.parse(configBytes);
assert(config.enabled === true, 'Disabled preparation; accepted174-isolation1 evidence pins, source review and lead activation required');
assert(process.argv.length <= 3, 'Only one configuration path accepted');
assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1'
  && process.env.CARGO_TARGET_DIR === config.cargoTargetDirectory, 'Reviewed offline single-job internal Cargo lane required');
const originalDir = 'docs/verification/product-completion-20261008/baseline-candidate172';
const priorDir = 'docs/verification/product-completion-20261008/integrated-native-attempt174-isolation1';
const predecessorFences = [
  'target/completion172/active-native',
  'docs/verification/product-completion-20261008/integrated-native-attempt173/active-native',
  'docs/verification/product-completion-20261008/integrated-native-attempt174/active-native',
  `${priorDir}/active-native`,
].map(path => resolve(root, path));
const predecessorsInactive = () => predecessorFences.every(path => !fs.existsSync(path));
const output = resolve(root, 'docs/verification/product-completion-20261008/integrated-native-attempt175');
const names = [
  "native_activity::learning_review::tests::altered_original_request_and_poisoned_reply_never_release_retained_resources",
  "native_activity::learning_review::tests::exact_original_thread_is_retained_and_receipt_requires_join_and_publication_consumption",
  "native_activity::learning_review::tests::independent_stop_remains_available_with_runtime_store_and_activity_locks_held",
  "native_activity::learning_review::tests::joined_result_survives_activity_contention_and_exact_resources_are_required_for_ack",
  "native_activity::learning_review::tests::lifecycle_and_capture_fences_reject_original_queued_metadata_writes",
  "native_activity::learning_review::tests::missing_task_with_any_surviving_custody_cannot_acknowledge_as_absent",
  "native_activity::learning_review::tests::original_tls_cleanup_keeps_status_list_stop_responsive_and_blocks_retirement",
  "native_activity::learning_review::tests::panic_payload_cleanup_holds_original_without_holding_reply_or_stop_locks",
  "native_activity::learning_review::tests::queued_runtime_service_core_blob_and_lease_replacements_never_adopt_new_sources",
  "native_activity::learning_review::tests::reply_observer_contention_cannot_abort_original_metadata_execution",
  "native_activity::learning_review::tests::stop_of_actual_store_blocked_original_prevents_metadata_write_without_replacement"
];
const priorNames = [
  "native_activity::github_publication_grant::tests::actual_worker_handle_precedes_release_and_status_stop_never_wait_for_runtime_or_owner",
  "native_activity::github_publication_grant::tests::delayed_original_inspection_failure_keeps_observed_revocation_visible",
  "native_activity::github_publication_grant::tests::delayed_positive_metadata_cannot_replace_an_independently_observed_revocation",
  "native_activity::github_publication_grant::tests::explicit_read_only_inspection_after_join_gets_distinct_poll_identity_without_retrying_approval",
  "native_activity::github_publication_grant::tests::join_regressions::original_consent_result_survives_ledger_contention_without_another_observer",
  "native_activity::github_publication_grant::tests::join_regressions::status_list_and_stop_return_before_original_consent_tls_teardown",
  "native_activity::github_publication_grant::tests::negative_revocation_retains_one_original_worker_and_cannot_replay_approval",
  "native_activity::github_publication_grant::tests::queued_stop_and_capture_block_worker_before_consent_source_or_store_effect",
  "native_activity::github_publication_grant::tests::repeated_concurrent_approval_cannot_spawn_another_original_stage",
  "native_activity::github_publication_grant::tests::unknown_setup_closed_admission_and_ledger_contention_refuse_without_backend_wait",
  "native_activity::github_publication_grant::tests::unregistered_setup_refuses_consent_but_retains_original_for_status_and_stop",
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
const priorCommands = [
  ...commands.slice(0, 3),
  ...priorNames.map((test, index) => ({ name: `case-${String(index + 1).padStart(2, '0')}`, test,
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
    assert(predecessorsInactive(), 'Original172 or predecessor173/174 activity fence remains');
    pinned('scripts/qualification-run.mjs', config.helpers.runCommandSha256);
    pinned('scripts/release-evidence.mjs', config.helpers.releaseEvidenceSha256);
    pinned('scripts/native.mjs', config.helpers.nativeWrapperSha256);
    const accepted = config.accepted174Isolation1;
    assert(Number.isInteger(accepted.actualOuterSession) && accepted.actualOuterSession > 0, 'Actual174-isolation1 outer session is not bound');
    // Accepted174-isolation1 pins bind the actual successful run; original failed174 remains preserved.
    const priorBefore = JSON.parse(pinned(`${priorDir}/source-before.json`, accepted.sourceBeforeSha256));
    const prior = JSON.parse(pinned(`${priorDir}/source-after.json`, accepted.sourceAfterSha256));
    const priorResult = JSON.parse(pinned(`${priorDir}/result.json`, accepted.resultSha256));
    const priorPlan = JSON.parse(pinned(`${priorDir}/plan.json`, accepted.planSha256));
    const settlement = JSON.parse(pinned(`${priorDir}/settlement.json`, accepted.settlementSha256));
    validateSnapshot(priorBefore); validateSnapshot(prior); unchanged(priorBefore, prior);
    assert(prior.sha256 === accepted.sourceSha256 && prior.identitySha256 === accepted.sourceIdentitySha256 && prior.inputs.length === 2314, 'Accepted174-isolation1 source identity mismatch');
    assert(priorResult.status === 'passed' && priorResult.sourceStable === true && priorResult.error === null && priorResult.failure === null && priorResult.interrupted === false && same(priorResult.interruptSignals, []) && same(priorResult.notRun, []) && priorResult.results.length === 18, 'Original174-isolation1 did not completely pass');
    assert(same(priorPlan.commands, priorCommands) && same(priorPlan.selectedTests, priorNames) && priorPlan.totalTests === totalTests, 'Original174-isolation1 command plan differs');
    assert(same(priorResult.results.map(({ name, command, test }) => ({ name, ...(test ? { test } : {}), command })), priorCommands), 'Original174-isolation1 outcomes differ from eighteen exact commands');
    for (const entry of priorResult.results) {
      assert(entry.exitCode === 0 && entry.signal === null && entry.interrupted === false && !entry.spawnError && !entry.processOutcomeUnknown && Number.isFinite(entry.durationMs) && entry.durationMs >= 0 && typeof entry.startedAt === 'string' && typeof entry.finishedAt === 'string', 'Original174-isolation1 command is not an actual successful terminal outcome');
      const bytes = pinned(`${priorDir}/${entry.name}.log`, entry.logSha256);
      assert(bytes.length === entry.logBytes, 'Original174-isolation1 log length differs');
      const retained = JSON.parse(fs.readFileSync(resolve(root, priorDir, `${entry.name}.result.json`), 'utf8'));
      assert(same(retained, entry), 'Original174-isolation1 per-command outcome differs');
      if (entry.test) {
        const accounted = JSON.parse(pinned(`${priorDir}/${entry.name}.accounting.json`, accepted.accountingSha256[entry.name]));
        assert(same(accounted, account(bytes, entry.test, 0, totalTests)), 'Original174-isolation1 exact accounting differs from its original log');
      }
    }
    assert(settlement.status === 'accepted-focused-workflow-fixture-isolation' && settlement.actualOuterSession === accepted.actualOuterSession && settlement.actualOuterExit === 0 && typeof settlement.outerCompletionChunk === 'string' && settlement.outerCompletionChunk.length > 0 && settlement.sourceStable === true && settlement.sourceSha256 === prior.sha256 && settlement.sourceIdentitySha256 === prior.identitySha256 && settlement.sourceInputs === prior.inputs.length && settlement.formatPassed === true && settlement.strictClippyPassed === true && settlement.actualRust188Passed === true && same(settlement.counts, { passed: 15, failed: 0, ignored: 0 }) && settlement.processObservation?.psExit === 0 && same(settlement.processObservation.matches, []), 'Independent successful174-isolation1 outer/owner settlement missing');
    for (const [path, digest] of [['result.json', accepted.resultSha256], ['source-before.json', accepted.sourceBeforeSha256], ['source-after.json', accepted.sourceAfterSha256]]) {
      assert(Array.isArray(settlement.evidence) && settlement.evidence.filter(item => item.path === path && item.sha256 === digest).length === 1, 'Settlement does not bind original174-isolation1 evidence');
    }
    const original = JSON.parse(pinned(`${originalDir}/desktop-case-outcomes.json`, config.originalOutcomesSha256));
    assert(original.length === totalTests && new Set(original.map(row => row.test)).size === totalTests, 'Original desktop membership is incomplete');
    const affected = original.filter(row => row.test.startsWith('native_activity::learning_review::tests::'));
    const priorAffected = original.filter(row => row.test.startsWith('native_activity::github_publication_grant::tests::') || row.test.startsWith('native_activity::github_publication_workflow::tests::'));
    assert(priorNames.length === 15 && same(priorAffected.map(row => row.test).sort(), [...priorNames].sort()), 'Original174-isolation1 affected membership differs');
    assert(names.length === 11 && same(affected.map(row => row.test).sort(), [...names].sort()) && affected.filter(row => row.status === 'FAILED').length === 1 && affected.every(row => ['ok', 'FAILED'].includes(row.status)), 'Original complete affected selection differs');
    const packageDir = config.patch.directory;
    const manifest = JSON.parse(pinned(`${packageDir}/manifest-v2.json`, config.patch.manifestSha256));
    pinned(`${packageDir}/review-readiness-v2.patch`, config.patch.patchSha256);
    const review = JSON.parse(pinned(`${packageDir}/independent-review-v2.json`, config.patch.reviewSha256));
    const changedPaths = ['apps/desktop/src-tauri/src/native_activity_learning_review_tests.rs'];
    assert(manifest.revision === 2 && manifest.changes.length === 1 && same(manifest.changes.map(file => file.path), changedPaths) && review.reviewedManifest.sha256 === config.patch.manifestSha256 && review.patchSha256 === config.patch.patchSha256, 'Only reviewed175 one-file readiness delta permitted');
    for (const change of manifest.changes) {
      for (const [directory, image] of [['base', change.base], ['source-v2', change.after]]) {
        const path = `${packageDir}/${directory}/${change.path}`;
        const bytes = pinned(path, image.sha256);
        assert(bytes.length === image.bytes && (fs.statSync(resolve(root, path)).mode & 0o777) === image.mode, 'Reviewed image size/mode mismatch');
      }
      assert(change.after.mode === change.base.mode && same(review.candidate.base, change.base) && same(review.candidate.after, change.after), 'Reviewed base/after binding differs');
    }
    const support = manifest.readOnlySupport, supportPath = `${packageDir}/base/apps/desktop/src-tauri/src/native_activity_learning_review.rs`;
    assert(pinned(supportPath, support.sha256).length === support.bytes && (fs.statSync(resolve(root, supportPath)).mode & 0o777) === support.mode, 'Read-only implementation pin differs');
    assert(!controller.signal.aborted && predecessorsInactive(), 'Interrupted or predecessor active before output creation');
    assert(fs.realpathSync(dirname(output)) === dirname(output), 'Evidence parent must be canonical');
    fs.mkdirSync(output, { mode: 0o700 }); outputCreated = true;
    fs.mkdirSync(resolve(output, 'active-native'), { mode: 0o700 });
    save('owner.json', { pid: process.pid, ppid: process.ppid, at: new Date().toISOString(), runnerSha256: hash(fs.readFileSync(fileURLToPath(import.meta.url))), configSha256: hash(configBytes), priorOuterSession: accepted.actualOuterSession });
    fs.writeFileSync(resolve(output, 'harness.mjs'), fs.readFileSync(fileURLToPath(import.meta.url)), { flag: 'wx', mode: 0o600 });
    save('configuration.json', config);
    save('plan.json', { scope: 'BASE-03 learning-review readiness fixture only; original assertions/deadlines retained with stricter same-end expiry checks', commands, totalTests, selectedTests: names, noRetry: true, sourceCaptures: 'before/final; also after any known failed test before continuation', qualificationAccepted: false });
    before = await sourceSnapshot(root); validateSnapshot(before); save('source-before.json', before);
    const expected = prior.inputs.map(input => {
      const change = manifest.changes.find(file => file.path === input.path); if (!change) return input;
      assert(input.kind === 'file' && input.sha256 === change.base.sha256 && input.bytes === change.base.bytes && input.mode === change.base.mode, 'Fixture base differs from accepted174');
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
      assert(!controller.signal.aborted && predecessorsInactive(), 'Interrupted or predecessor172/173/174 active before dispatch');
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
    save('result.json', { status: passed ? 'passed' : error || controller.signal.aborted || !sourceStable ? 'incomplete' : 'failed', results, notRun, sourceStable, error, failure, interrupted: controller.signal.aborted, interruptSignals, activityFenceRetained: true, qualificationAccepted: false, limits: 'Focused fixture only. Actual outer exit and separate descendant settlement required; fence never removed automatically. Successful focused174/175 results do not accept failed full172 qualification.' });
    process.exitCode = passed ? 0 : 1;
  } else { process.exitCode = 1; process.stderr.write(`Preflight refused: ${error}\n`); }
} finally {
  process.removeListener('SIGINT', onInt); process.removeListener('SIGTERM', onTerm);
}
