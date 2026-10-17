import { mkdir, writeFile, readFile, realpath } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { freemem, loadavg } from 'node:os';
import { resolve } from 'node:path';
import { sourceSnapshot, unchanged, validateSnapshot } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const directory = process.argv[2];
if (directory !== 'integrated-native-attempt160-retry2' || !process.argv[3] || process.argv.length !== 4) {
  throw Error('Use native160.mjs integrated-native-attempt160 <lead-launch-record.json>');
}
const output = `${root}/docs/verification/product-completion-20261008/${directory}`;
const previous = `${root}/docs/verification/product-completion-20261008/integrated-native-attempt159`;
const pinned159Source = 'cf9651e5a89e7d3fb849a6403acd181166eddd8c606b6c585e546ab0ec4d6a05';
const pinned159Harness = 'ff57fb94ad15b73660ff76504ac5b1ca464b1966a47a58db44c1802552a9066d';
const targetDirectory = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const increment = {
  "path": "crates/orchestrator/tests/workspace_observation/inventory.rs",
  "baseSha256": "5f1dc1bc1febaeddb87d5d4e42e4197787825b0793773aa8b27b0b7f3d3b3103",
  "newSha256": "062b35dc9d2d48bfc48cfbad1edd27eb2061a24ac64b450fff9e77f12236d86a",
  "baseBytes": 27092,
  "newBytes": 36925,
  "patchSha256": "60c9ea1e6a7641edb0a31ad436ba5b1c52880d039e0a1b6e1b559837c552afd3",
  "semantics": "One existing first legacy ACK test body; exact allowed first settlement mutations, every unaffected row unchanged and complete second ACK equality. Production source unchanged by this increment."
};
const expectedCases = [
  "corrupt_archive_is_rejected_after_intent_without_observing_edited_contents",
  "current_core_and_held_root_are_rechecked_before_commit",
  "different_store_or_changed_command_cannot_adopt_a_live_stage",
  "edited_evidence_is_immutable_encrypted_and_does_not_restore_execution",
  "encrypted_details_and_inline_summary_must_agree_on_reopen",
  "existing_unadmitted_writer_and_mutation_intent_exclude_observation",
  "failed_commit_keeps_exact_stage_for_explicit_retry_without_reobserving",
  "inspection_after_core_restart_preserves_edits_without_recreating_execution_handle",
  "inspection_authenticates_baseline_metadata_before_publishing_dirty_facts",
  "inspection_cannot_read_under_an_unreleased_writer_or_mutation_fence",
  "inspection_requires_original_root_and_settled_preparation_identity",
  "inventory::authentic_historical_receipt_and_reference_inventory_survive_real_reopen",
  "inventory::exact_intent_stage_and_final_rows_have_only_original_project_and_direct_blob",
  "inventory::exact_legacy_final_ack_bypasses_new_source_authentication_and_never_backfills",
  "inventory::failed_blob_write_retains_expected_reference_and_blocks_reobservation",
  "inventory::lost_prepared_owner_keeps_real_blob_reference_without_publication_or_restart_authority",
  "inventory::navigating_to_another_project_does_not_relabel_prepared_observation",
  "inventory::occupied_evidence_key_refuses_before_blob_write",
  "inventory::replaced_latest_head_removes_only_its_old_resource_edge",
  "inventory::storage_failure_retry_maps_original_bytes_once_without_tree_read",
  "inventory::substituted_expected_or_intent_row_rejects_final_mapping",
  "inventory::unavailable_original_capture_refuses_new_final_inventory_but_keeps_staged_ref",
  "inventory::unclassified_existing_intent_is_not_backfilled_or_reobserved",
  "latest_projection_cannot_substitute_for_the_exact_command_and_event_evidence",
  "losing_stage_blocks_old_command_reobservation_across_core_restart",
  "lost_ack_retry_does_not_read_changed_tree_or_append_another_event",
  "transient_storage_path_failure_preserves_the_same_prepared_evidence"
];
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const suite = [
  { name: 'format', command: native('fmt', '--all', '--', '--check') },
  { name: 'workspace-observation', command: native('test', '-p', 'codeswitch-orchestrator', '--test', 'workspace_observation', '--offline', '--locked', '--', '--test-threads=1', '--nocapture') },
];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const json = value => JSON.stringify(value, null, 2) + '\n';
const writeNew = (name, value) => writeFile(`${output}/${name}`, json(value), { flag: 'wx' });
const readJSON = async path => JSON.parse(await readFile(path, 'utf8'));
const assert = (value, message) => { if (!value) throw Error(message); };
const controller = new AbortController();
const stop = () => controller.abort();
process.on('SIGINT', stop);
process.on('SIGTERM', stop);
await mkdir(output); // Exclusive fresh output; no retry or overwrite of prior runs.
await writeFile(`${output}/harness.mjs`, await readFile(new URL(import.meta.url)), { flag: 'wx' });
const outcomes = [];
let source, after, preflight, sourceStable = false, fatalError, activeCommand;
function nativeCounts(bytes) {
  const text = bytes.toString('utf8');
  const summaries = [...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/gm)]
    .map(m => ({ outcome: m[1], passed: Number(m[2]), failed: Number(m[3]), ignored: Number(m[4]), measured: Number(m[5]), filtered: Number(m[6]), duration: m[7] }));
  // Capture the name before fixture stdout; a separate final 'ok' line is valid.
  const selected = [...text.matchAll(/^test ([A-Za-z0-9_:]+) \.\.\. /gm)].map(m => m[1]);
  const announced = [...text.matchAll(/^running (\d+) tests?$/gm)].map(m => Number(m[1]));
  const coverage = expectedCases.map(name => ({ name, selected: selected.filter(actual => actual === name).length }));
  const unexpected = selected.filter(name => !expectedCases.includes(name));
  const completeSelection = announced.length === 1 && announced[0] === 27 && selected.length === 27
    && coverage.every(row => row.selected === 1) && unexpected.length === 0;
  const summary = summaries[0];
  const passed = completeSelection && summaries.length === 1 && summary.outcome === 'ok'
    && summary.passed === 27 && summary.failed === 0 && summary.ignored === 0 && summary.measured === 0 && summary.filtered === 0;
  return { announced, summaries, selectedCount: selected.length, coverage, unexpected, completeSelection, passed };
}
try {
  const launchPath = await realpath(resolve(root, process.argv[3]));
  assert(launchPath.startsWith(`${root}/`), 'Lead launch evidence must be inside this repository.');
  const launchBytes = await readFile(launchPath);
  const launch = JSON.parse(launchBytes);
  assert(launch.kind === 'native160-retry2 first-ACK launch prerequisites', 'Wrong launch evidence kind.');
  for (const key of ['native159Settled', 'native160Retry1Settled', 'browser160Settled', 'soleNativeLane', 'noConcurrentSourceWrites', 'noConcurrentHeavyFrontend']) {
    assert(launch[key] === true, `Lead prerequisite is not established: ${key}`);
  }
  assert(typeof launch.settlementEvidence === 'string' && /^[a-f0-9]{64}$/.test(launch.settlementEvidenceSha256), 'Prior owner-settlement evidence is required.');
  const settlementPath = await realpath(resolve(root, launch.settlementEvidence));
  assert(settlementPath.startsWith(`${root}/`), 'Settlement evidence must be inside this repository.');
  const settlementBytes = await readFile(settlementPath);
  assert(hash(settlementBytes) === launch.settlementEvidenceSha256, 'Settlement evidence digest changed.');
  assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_TARGET_DIR === targetDirectory, 'Use the reviewed offline internal Cargo target.');
  const prior = await readJSON(`${previous}/result.json`);
  const names = ['format', 'clippy', 'minimum-rust', 'supervisor-1', 'supervisor-2', 'supervisor-3', 'supervisor-4', 'supervisor-5'];
  assert(prior.status === 'passed' && prior.notRun.length === 0 && prior.outcomes.length === names.length, 'Native159 must finish successfully before this increment.');
  assert(hash(await readFile(`${previous}/harness.mjs`)) === pinned159Harness, 'Native159 harness identity changed.');
  const priorLogs = [];
  for (let i = 0; i < names.length; i++) {
    const outcome = prior.outcomes[i];
    assert(outcome.name === names[i] && outcome.status === 'passed' && outcome.sourceStable === true
      && outcome.exitCode === 0 && !outcome.signal && !outcome.interrupted && !outcome.spawnError, `Native159 ${names[i]} is not a complete stable pass.`);
    const bytes = await readFile(`${previous}/${outcome.name}.log`);
    assert(hash(bytes) === outcome.logSha256, `Native159 ${outcome.name} log changed.`);
    assert(JSON.stringify(await readJSON(`${previous}/${outcome.name}.result.json`)) === JSON.stringify(outcome), `Native159 ${outcome.name} result disagrees with final result.`);
    priorLogs.push({ name: outcome.name, bytes: bytes.length, sha256: hash(bytes) });
  }
  const priorBefore = await readJSON(`${previous}/source-before.json`);
  const priorAfter = await readJSON(`${previous}/source-after.json`);
  unchanged(priorBefore, priorAfter);
  assert(priorAfter.sha256 === pinned159Source, 'Unexpected native159 frozen source.');
  source = await sourceSnapshot(root);
  await writeNew('source-before.json', source);
  validateSnapshot(source);
  const oldEntries = new Map(priorAfter.inputs.map(item => [item.path, item]));
  const newEntries = new Map(source.inputs.map(item => [item.path, item]));
  const changed = [...new Set([...oldEntries.keys(), ...newEntries.keys()])]
    .filter(path => JSON.stringify(oldEntries.get(path)) !== JSON.stringify(newEntries.get(path)));
  const oldEntry = oldEntries.get(increment.path), newEntry = newEntries.get(increment.path);
  assert(changed.length === 1 && changed[0] === increment.path, 'Only the reviewed first-ACK fixture may differ from native159.');
  assert(oldEntry?.sha256 === increment.baseSha256 && oldEntry.bytes === increment.baseBytes
    && newEntry?.sha256 === increment.newSha256 && newEntry.bytes === increment.newBytes
    && oldEntry.kind === newEntry.kind && oldEntry.mode === newEntry.mode, 'First-ACK fixture identity does not match the reviewed patch.');
  for (const field of ['git', 'dependencies', 'toolchain']) {
    assert(JSON.stringify(source[field]) === JSON.stringify(priorAfter[field]), `Unexpected ${field} change since native159.`);
  }
  const patchBytes = await readFile(`${root}/target/completion160/ack-validation-followup/combined-ack.patch`);
  assert(hash(patchBytes) === increment.patchSha256, 'Reviewed first-ACK patch changed.');
  preflight = { status: 'passed', launchPath, launchSha256: hash(launchBytes), launch,
    settlementPath, settlementSha256: hash(settlementBytes), native159ResultSha256: hash(await readFile(`${previous}/result.json`)),
    priorSourceSha256: priorAfter.sha256, priorSourceIdentitySha256: priorAfter.identitySha256,
    currentSourceSha256: source.sha256, currentSourceIdentitySha256: source.identitySha256, changed, priorLogs };
  await writeNew('preflight.json', preflight);
  await writeNew('plan.json', { scope: 'Step1 BASE-03: first-ACK test fixture only; formatting plus all27 workspace_observation tests.',
    increment, expectedCases, suite, sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256,
    exclusions: [], noClaim: 'No Clippy, MSRV, full workspace, live-provider, browser or installed acceptance on this new source.' });
  let stopped = false;
  for (const { name, command } of suite) {
    if (stopped || controller.signal.aborted) {
      outcomes.push({ name, command, status: 'not-run', reason: controller.signal.aborted ? 'Run interrupted before command.' : 'Earlier required command failed.' });
      continue;
    }
    const startedAt = new Date().toISOString(), started = process.hrtime.bigint();
    await writeNew(`${name}.started.json`, { command, startedAt, host: { loadAverage: loadavg(), freeMemoryBytes: freemem() },
      environment: { CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR, CARGO_BUILD_JOBS: '1' },
      launch: 'Lead launch should use caffeinate -i; temporary idle sleep inhibition only.' });
    activeCommand = { name, command, startedAt };
    const result = await runCommand(command, { root, logPath: `${output}/${name}.log`, signal: controller.signal });
    const bytes = await readFile(`${output}/${name}.log`);
    const complete = result.exitCode === 0 && !result.signal && !result.interrupted && !result.spawnError;
    const record = { name, command, startedAt, finishedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1000000n),
      ...result, sourceStable: null, status: complete ? 'passed' : result.interrupted || result.signal ? 'incomplete' : 'failed',
      logBytes: bytes.length, logSha256: hash(bytes) };
    if (name === 'workspace-observation') {
      record.nativeResults = nativeCounts(bytes);
      if (!record.nativeResults.passed && record.status === 'passed') {
        record.status = 'failed';
        record.selectionError = 'A complete nonempty exact27-case target pass was not established.';
      }
    }
    outcomes.push(record);
    activeCommand = undefined;
    await writeNew(`${name}.result.json`, record);
    process.stdout.write(`${name}: ${record.status}\n`);
    stopped = record.status !== 'passed';
  }
} catch (error) {
  fatalError = error.message;
  if (activeCommand && !outcomes.some(row => row.name === activeCommand.name)) {
    let logEvidence;
    try {
      const bytes = await readFile(`${output}/${activeCommand.name}.log`);
      logEvidence = { logBytes: bytes.length, logSha256: hash(bytes) };
    } catch (logError) { logEvidence = { logUnavailable: logError.code ?? 'READ_FAILED' }; }
    outcomes.push({ ...activeCommand, status: 'incomplete', exitCode: null, signal: null,
      processOutcomeUnknown: true, reason: 'Command was attempted but no complete outcome was retained.', ...logEvidence });
  }
} finally {
  if (source) {
    try { after = await sourceSnapshot(root); unchanged(source, after); sourceStable = true; }
    catch (error) { fatalError = [fatalError, error.message].filter(Boolean).join('; '); }
    if (after) await writeNew('source-after.json', after);
  }
  for (const entry of suite) {
    if (!outcomes.some(row => row.name === entry.name)) outcomes.push({ ...entry, status: 'not-run', reason: 'Prerequisite or evidence failure prevented a completed result.' });
  }
  for (const outcome of outcomes) {
    outcome.sourceStable = source ? sourceStable : null;
    outcome.sourceVerification = 'Source captured before first command and after last; root must preserve the sole native lane and no concurrent source writes.';
    if (source && !sourceStable && outcome.status === 'passed') outcome.status = 'failed';
    // Finalize this run's existing records; never touch another attempt.
    await writeFile(`${output}/${outcome.name}.result.json`, json(outcome));
  }
  const result = { scope: 'Step1 BASE-03 first-ACK fixture. Formatting and the whole27-test workspace_observation target only.',
    status: preflight?.status === 'passed' && sourceStable && !fatalError && !controller.signal.aborted && outcomes.every(row => row.status === 'passed') ? 'passed' : 'failed',
    preflightPassed: preflight?.status === 'passed', sourceStable, interrupted: controller.signal.aborted,
    outcomes, notRun: outcomes.filter(row => row.status === 'not-run').map(row => row.name), ...(fatalError ? { fatalError } : {}),
    limitations: ['No full workspace Clippy/MSRV/native qualification on this source.', 'Interrupted command descendants are not certified settled; retain original evidence and reconcile owners before another run.'] };
  await writeNew('result.json', result);
  process.exitCode = result.status === 'passed' ? 0 : 1;
  process.removeListener('SIGINT', stop);
  process.removeListener('SIGTERM', stop);
}
