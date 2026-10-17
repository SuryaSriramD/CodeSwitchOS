// Preparation only until the lead integrates the exact package and supplies actual settled prerequisites.
import { mkdir, writeFile, readFile, realpath } from 'node:fs/promises';
import { writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { freemem, loadavg } from 'node:os';
import { resolve, dirname } from 'node:path';
import { sourceSnapshot, unchanged, validateSnapshot } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const config = {
  "scope": "Step1 BASE-03 isolated protected historical project acknowledgment repair.23 exact cases; no capacity instrumentation or other increment.",
  "previousHarnessSha256": "21a485f694133b86c93491b7cf75760b8f57564a9ed5fd828f95c1dc7e6809c4",
  "packagePins": {
    "changes.patch": "e7cda948baa84904f6034483580a8c71b393eecdab8132af42d15458ce330a76",
    "manifest.json": "b4d38d46079c51a640473f9fc1b1343a09d32502a6520022c7f304c5f9841426",
    "independent-review.json": "c5e839e6fbf52b2a24a89753f16f3a4ee55a0561eb4bbf4aff0c918cb6f99ec8",
    "focused-scope.json": "e411495f604b93009b86ea80a07c32d9a68fe22f05c5baadc4e039087559225b"
  },
  "increments": [
    {
      "path": "crates/orchestrator/src/projects.rs",
      "baseSha256": "9e0a13fa299daeb7db1938c2b7ff63bb5cbb3bd9d20ae08c26b78a65f2435229",
      "baseBytes": 29551,
      "newSha256": "207bc099487ea475e759864a7dc487517a049a0d5e3627ba0ac99dd55574414a",
      "newBytes": 29633
    },
    {
      "path": "crates/orchestrator/src/projects_history_tests.rs",
      "baseSha256": null,
      "baseBytes": null,
      "newSha256": "38e19ffb694af8247048c85cb54b00b6548277e4c8aea08a0f6f8478a5eec1f8",
      "newBytes": 8933
    },
    {
      "path": "crates/orchestrator/src/projects_tests.rs",
      "baseSha256": "ded0f187b3af6bd0bbd5c849d9689758d619b1849b11e021f7bec09006c344f6",
      "baseBytes": 29293,
      "newSha256": "c2d8e2b361a8dd371493309647ec1bfe1e354e9b277ba5012b30bcf48d95a76d",
      "newBytes": 29351
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_selection.rs",
      "baseSha256": "ca46df5b0533262da69a73510baeccfa266fb1036872a9283dfa1ca2828c12f9",
      "baseBytes": 23127,
      "newSha256": "b57c966f27bf1b974a5047a7493d89705ebbce9691ac99f097e34a625cef9429",
      "newBytes": 23248
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_selection_history.rs",
      "baseSha256": null,
      "baseBytes": null,
      "newSha256": "ea1ec66cef875994261a3dcf14971f9dd9c599fd2dddd1ce78f9eaadfb66649d",
      "newBytes": 3269
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_selection_history_tests.rs",
      "baseSha256": null,
      "baseBytes": null,
      "newSha256": "6fcaac0007946fbceaeae89164604ccc29d28aa03f7086d5bf06b06ff97f9795",
      "newBytes": 7704
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_selection_tests.rs",
      "baseSha256": "878a1cce6aee6241330236ca3ded78b8841d49485ec11abf49446457c58410f2",
      "baseBytes": 21067,
      "newSha256": "36556df8e8c82e443cbd6ca343a92615b8ec4908ca3e0945a2b4209f90fbdede",
      "newBytes": 21153
    },
    {
      "path": "crates/storage/src/lib.rs",
      "baseSha256": "17189ba4a255b5ebf0ea86f0aa393e90c6e606b8c12b694fafbb9a1aaff69de4",
      "baseBytes": 49413,
      "newSha256": "61d188e8bbca455c8e0f6286c78efa974ab87ee44f218019efae4d8b9dba0133",
      "newBytes": 49453
    }
  ],
  "cases": [
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::history_tests::historical_acknowledgment_does_not_classify_damaged_public_inventory",
      "purpose": "New protected-history and paired strict refusal controls"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::history_tests::historical_acknowledgment_requires_intact_original_and_protected_witnesses",
      "purpose": "New protected-history and paired strict refusal controls"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::history_tests::historical_acknowledgment_rejects_foreign_original_and_effectful_receipt",
      "purpose": "New protected-history and paired strict refusal controls"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::history_tests::historical_acknowledgment_honors_the_original_evidence_read_scope",
      "purpose": "New protected-history and paired strict refusal controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::history_tests::legacy_history_ack_survives_overwritten_companions_and_reopened_store",
      "purpose": "New genuine legacy recovery after overwritten companions and encrypted reopen"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::fixed_birth_requires_archive_phase_and_actual_lifecycle_absence",
      "purpose": "Unchanged strict original and fresh selection boundaries"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::stopped_or_expired_fresh_write_has_no_effect_but_original_survives_cold_store",
      "purpose": "Unchanged strict original and fresh selection boundaries"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::modified_companion_and_foreign_owner_never_publish",
      "purpose": "Unchanged strict original and fresh selection boundaries"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::actual_lifecycle_write_invalidates_frozen_source_before_selection",
      "purpose": "Unchanged strict original and fresh selection boundaries"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::selection::tests::missing_original_never_becomes_an_unused_selection",
      "purpose": "Unchanged strict original and fresh selection boundaries"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::tests::legacy_exact_response_is_readable_without_retrofit_but_cannot_supply_fresh_currentness",
      "purpose": "Unchanged separate ACTIVE legacy discriminator and damage refusal"
    },
    {
      "crate": "codeswitch-storage",
      "name": "commit_engine::execution_receipts::desktop_project::tests::erased_inventory_missing_private_and_forged_primary_never_become_legacy_originals",
      "purpose": "Unchanged separate ACTIVE legacy discriminator and damage refusal"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::pre_inventory_catalog_ack_recovers_unchanged_without_reclassifying_legacy_rows",
      "purpose": "Original legacy receipt, later selection and strict archive controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::saved_command_reconciliation_never_reselects_or_rereads_an_old_directory",
      "purpose": "Original legacy receipt, later selection and strict archive controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::encrypted_reopen_preserves_catalog_and_saved_project_without_replaying_selection",
      "purpose": "Original legacy receipt, later selection and strict archive controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::changed_archived_metadata_is_not_restored_from_an_unauthenticated_projection",
      "purpose": "Original legacy receipt, later selection and strict archive controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::an_intact_older_archive_cannot_replace_newer_authenticated_project_history",
      "purpose": "Original legacy receipt, later selection and strict archive controls"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::fresh_selection_requires_actual_source_archive_lifecycle_pages",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::lost_fixed_commit_result_recovers_original_without_another_write",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::original_recovery_precedes_stopped_expired_owner_checks",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::stopped_selection_does_not_publish_or_reopen_same_owner",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::changed_source_rejects_original_owner_without_rebuilding_it",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    },
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::selection::tests::actual_lifecycle_deletion_before_selection_publisher_blocks_write",
      "purpose": "Original retained owner, lost result, Stop/Core/source/lifecycle boundaries"
    }
  ],
  "launchEnabled": true,
  "previousDirectory": "integrated-native-attempt160-retry2",
  "predecessorRequirement": "Await a newly reviewed complete27-test ACK pass; original160 prelaunch refusal and160-retry1(26pass1fail) are not qualifying predecessors.",
  "newFileModes": {
    "crates/orchestrator/src/projects_history_tests.rs": 448,
    "crates/storage/src/execution_receipts_desktop_selection_history.rs": 448,
    "crates/storage/src/execution_receipts_desktop_selection_history_tests.rs": 448
  }
};
const directory = process.argv[2];
if (directory !== 'integrated-native-attempt161' || !process.argv[3] || process.argv.length !== 4) {
  throw Error('Use native161.mjs integrated-native-attempt161 <actual-lead-launch-record.json>');
}
if (config.launchEnabled !== true || !/^integrated-native-attempt160(?:-[a-zA-Z0-9]+)*$/.test(config.previousDirectory ?? '')
    || !/^[a-f0-9]{64}$/.test(config.previousHarnessSha256 ?? '')) {
  throw Error('Preparation only: pin and review the next successful ACK predecessor before enabling native161.');
}
const output = `${root}/docs/verification/product-completion-20261008/${directory}`;
const previous = `${root}/docs/verification/product-completion-20261008/${config.previousDirectory}`;
const packageRoot = `${root}/target/completion159/project-legacy/implementation`;
const targetDirectory = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const suite = [
  { name: 'format', command: native('fmt', '--all', '--', '--check') },
  { name: 'clippy', command: native('clippy', '--keep-going', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
  { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
  ...config.cases.map((test, index) => ({ name: `history-${String(index + 1).padStart(2, '0')}`, exactTest: test.name, crate: test.crate,
    command: native('test', '-p', test.crate, '--lib', test.name, '--offline', '--locked', '--', '--test-threads=1', '--exact', '--nocapture') })),
];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const json = value => JSON.stringify(value, null, 2) + '\n';
const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const writeNew = (name, value) => writeFile(`${output}/${name}`, json(value), { flag: 'wx', mode: 0o600 });
const readJSON = async path => JSON.parse(await readFile(path, 'utf8'));
const assert = (value, message) => { if (!value) throw Error(message); };
const controller = new AbortController();
const stop = () => controller.abort();
process.on('SIGINT', stop);
process.on('SIGTERM', stop);
assert(await realpath(dirname(output)) === dirname(output), 'Evidence parent must be canonical.');
await mkdir(output, { mode: 0o700 }); // Existing attempts are never reused.
await writeFile(`${output}/harness.mjs`, await readFile(new URL(import.meta.url)), { flag: 'wx', mode: 0o600 });
const outcomes = [];
let source, after, preflight, sourceStable = false, fatalError, activeCommand, activityFenceRetained = false;
function exactCaseResults(bytes, expected) {
  const text = bytes.toString('utf8');
  const summaries = [...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/gm)]
    .map(m => ({ outcome: m[1], passed: Number(m[2]), failed: Number(m[3]), ignored: Number(m[4]), measured: Number(m[5]), filtered: Number(m[6]), duration: m[7] }));
  // A fixture may put output between the test-name prefix and its final 'ok'.
  const selected = [...text.matchAll(/^test ([A-Za-z0-9_:]+) \.\.\. /gm)].map(m => m[1]);
  const announced = [...text.matchAll(/^running (\d+) tests?$/gm)].map(m => Number(m[1]));
  const summary = summaries[0];
  const passed = announced.length === 1 && announced[0] === 1 && selected.length === 1 && selected[0] === expected
    && summaries.length === 1 && summary.outcome === 'ok' && summary.passed === 1 && summary.failed === 0
    && summary.ignored === 0 && summary.measured === 0;
  return { expected, announced, selected, summaries, passed };
}
try {
  const launchPath = await realpath(resolve(root, process.argv[3]));
  assert(launchPath.startsWith(`${root}/`), 'Lead launch evidence must be inside the repository.');
  const launchBytes = await readFile(launchPath), launch = JSON.parse(launchBytes);
  assert(launch.kind === 'native161 project-history launch prerequisites', 'Wrong launch-evidence kind.');
  for (const key of ['ackPredecessorSettled', 'soleNativeLane', 'noConcurrentSourceWrites', 'noConcurrentHeavyFrontend', 'historyOnlyIncrementIntegrated', 'capacityDiagnosticStillQueued']) {
    assert(launch[key] === true, `Lead prerequisite not established: ${key}`);
  }
  assert(typeof launch.settlementEvidence === 'string' && /^[a-f0-9]{64}$/.test(launch.settlementEvidenceSha256), 'Actual prior-owner settlement evidence and digest are required.');
  const settlementPath = await realpath(resolve(root, launch.settlementEvidence));
  assert(settlementPath.startsWith(`${root}/`), 'Settlement evidence must be inside the repository.');
  const settlementBytes = await readFile(settlementPath);
  assert(hash(settlementBytes) === launch.settlementEvidenceSha256, 'Settlement evidence digest changed.');
  assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_TARGET_DIR === targetDirectory, 'Use reviewed offline internal Cargo target.');
  const packageEvidence = [];
  for (const [file, digest] of Object.entries(config.packagePins)) {
    const bytes = await readFile(`${packageRoot}/${file}`);
    assert(hash(bytes) === digest, `Reviewed history package changed: ${file}`);
    packageEvidence.push({ file, bytes: bytes.length, sha256: digest });
  }
  const prior = await readJSON(`${previous}/result.json`);
  const priorNames = ['format', 'workspace-observation'];
  assert(prior.status === 'passed' && prior.preflightPassed === true && prior.sourceStable === true && !prior.interrupted
    && !prior.fatalError && prior.notRun.length === 0 && prior.outcomes.length === priorNames.length, 'ACK predecessor must have a complete stable pass.');
  assert(hash(await readFile(`${previous}/harness.mjs`)) === config.previousHarnessSha256, 'ACK predecessor harness identity changed; review the actual predecessor before launch.');
  const priorLogs = [];
  for (let index = 0; index < priorNames.length; index++) {
    const outcome = prior.outcomes[index];
    assert(outcome.name === priorNames[index] && outcome.status === 'passed' && outcome.sourceStable === true && outcome.exitCode === 0
      && !outcome.signal && !outcome.interrupted && !outcome.spawnError && !outcome.processOutcomeUnknown, `ACK predecessor ${priorNames[index]} is not a complete pass.`);
    const bytes = await readFile(`${previous}/${outcome.name}.log`);
    assert(hash(bytes) === outcome.logSha256 && bytes.length === outcome.logBytes, `ACK predecessor ${outcome.name} log changed.`);
    assert(same(await readJSON(`${previous}/${outcome.name}.result.json`), outcome), `ACK predecessor ${outcome.name} result differs from final result.`);
    priorLogs.push({ name: outcome.name, bytes: bytes.length, sha256: hash(bytes) });
  }
  const targetResult = prior.outcomes[1].nativeResults;
  assert(targetResult?.passed === true && targetResult.completeSelection === true && targetResult.selectedCount === 27
    && targetResult.coverage?.length === 27 && targetResult.coverage.every(row => row.selected === 1)
    && targetResult.unexpected?.length === 0 && targetResult.summaries?.length === 1
    && targetResult.summaries[0].passed === 27 && targetResult.summaries[0].failed === 0 && targetResult.summaries[0].ignored === 0,
    'ACK predecessor must cover all original27 workspace-observation cases.');
  const priorBefore = await readJSON(`${previous}/source-before.json`), priorAfter = await readJSON(`${previous}/source-after.json`);
  unchanged(priorBefore, priorAfter);
  source = await sourceSnapshot(root);
  await writeNew('source-before.json', source); // Preserve even a subsequently rejected capture.
  validateSnapshot(source);
  const oldEntries = new Map(priorAfter.inputs.map(item => [item.path, item]));
  const newEntries = new Map(source.inputs.map(item => [item.path, item]));
  const changed = [...new Set([...oldEntries.keys(), ...newEntries.keys()])]
    .filter(path => !same(oldEntries.get(path), newEntries.get(path))).sort();
  const expectedChanged = config.increments.map(item => item.path).sort();
  assert(same(changed, expectedChanged), 'Only the reviewed eight-file history repair may differ from the ACK predecessor; capacity diagnostics remain queued.');
  for (const item of config.increments) {
    const old = oldEntries.get(item.path), current = newEntries.get(item.path);
    if (item.baseSha256 === null) assert(old === undefined, `Expected new history file was already present: ${item.path}`);
    else assert(old?.sha256 === item.baseSha256 && old.bytes === item.baseBytes && old.kind === 'file', `History patch base changed: ${item.path}`);
    assert(current?.kind === 'file' && current.sha256 === item.newSha256 && current.bytes === item.newBytes
      && current.mode === (old?.mode ?? config.newFileModes[item.path]), `Integrated history file differs from reviewed bytes/mode: ${item.path}`);
  }
  assert(source.git.commit === priorAfter.git.commit && source.git.branch === priorAfter.git.branch, 'Git revision or branch changed between increments.');
  const newPaths = new Set(config.increments.filter(item => item.baseSha256 === null).map(item => item.path));
  const extraGit = source.git.dirty.filter(item => newPaths.has(item.path));
  assert(extraGit.length === newPaths.size && extraGit.every(item => item.index === '?' && item.worktree === '?' && item.originalPath === undefined), 'Only the three reviewed new untracked history files may be added to Git status.');
  assert(priorAfter.git.dirty.every(item => !newPaths.has(item.path)) && same(source.git.dirty.filter(item => !newPaths.has(item.path)), priorAfter.git.dirty), 'Unrelated Git provenance changed between increments.');
  for (const field of ['dependencies', 'toolchain']) assert(same(source[field], priorAfter[field]), `Unexpected ${field} change since the ACK predecessor.`);
  preflight = { status: 'passed', launchPath, launchSha256: hash(launchBytes), launch, settlementPath, settlementSha256: hash(settlementBytes),
    ackPredecessorDirectory: config.previousDirectory, ackPredecessorResultSha256: hash(await readFile(`${previous}/result.json`)), priorSourceSha256: priorAfter.sha256,
    priorSourceIdentitySha256: priorAfter.identitySha256, currentSourceSha256: source.sha256,
    currentSourceIdentitySha256: source.identitySha256, changed, extraGit, packageEvidence, priorLogs };
  await writeNew('preflight.json', preflight);
  await writeNew('plan.json', { ...config, suite, sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256,
    exclusions: [], boundaries: 'One integrated change and one native lane. No automatic retry, deadline adjustment, provider/installed qualification or next increment.' });
  await mkdir(`${output}/active-native`, { mode: 0o700 });
  activityFenceRetained = true;
  await writeNew('activity.json', { createdAt: new Date().toISOString(), owner: 'native161 runner', fence: `${output}/active-native`,
    rule: 'This runner never removes the activity fence. Lead retains separate native-owner settlement after the terminal result, then may remove only the empty directory before any later native run.' });
  let stopped = false;
  for (const entry of suite) {
    const { name, command, exactTest } = entry;
    if (stopped || controller.signal.aborted) {
      outcomes.push({ ...entry, status: 'not-run', reason: controller.signal.aborted ? 'Run interrupted before command.' : 'Earlier required command failed.' });
      continue;
    }
    const startedAt = new Date().toISOString(), started = process.hrtime.bigint();
    await writeNew(`${name}.started.json`, { ...entry, startedAt, host: { loadAverage: loadavg(), freeMemoryBytes: freemem() },
      environment: { CARGO_NET_OFFLINE: process.env.CARGO_NET_OFFLINE, CARGO_TARGET_DIR: process.env.CARGO_TARGET_DIR, CARGO_BUILD_JOBS: '1' },
      launch: 'Lead should use caffeinate -i; idle-sleep inhibition only.' });
    activeCommand = { ...entry, startedAt };
    const result = await runCommand(command, { root, logPath: `${output}/${name}.log`, signal: controller.signal });
    const bytes = await readFile(`${output}/${name}.log`);
    const complete = result.exitCode === 0 && !result.signal && !result.interrupted && !result.spawnError && !result.processOutcomeUnknown;
    const record = { ...entry, startedAt, finishedAt: new Date().toISOString(), durationMs: Number((process.hrtime.bigint() - started) / 1000000n),
      ...result, sourceStable: null, status: complete ? 'passed' : result.interrupted || result.signal ? 'incomplete' : 'failed',
      logBytes: bytes.length, logSha256: hash(bytes) };
    if (exactTest) {
      record.nativeResults = exactCaseResults(bytes, exactTest);
      if (!record.nativeResults.passed && record.status === 'passed') {
        record.status = 'failed'; record.selectionError = 'A complete one-case exact pass with zero failures/ignored/measured was not established.';
      }
    }
    outcomes.push(record); activeCommand = undefined;
    await writeNew(`${name}.result.json`, record);
    process.stdout.write(`${name}: ${record.status}\n`);
    stopped = record.status !== 'passed';
  }
} catch (error) {
  fatalError = error.message;
  if (activeCommand && !outcomes.some(row => row.name === activeCommand.name)) {
    let logEvidence;
    try { const bytes = await readFile(`${output}/${activeCommand.name}.log`); logEvidence = { logBytes: bytes.length, logSha256: hash(bytes) }; }
    catch (logError) { logEvidence = { logUnavailable: logError.code ?? 'READ_FAILED' }; }
    outcomes.push({ ...activeCommand, status: 'incomplete', exitCode: null, signal: null, processOutcomeUnknown: true,
      reason: 'Command attempted without a complete retained outcome.', ...logEvidence });
  }
} finally {
  if (source) {
    try { after = await sourceSnapshot(root); unchanged(source, after); sourceStable = true; }
    catch (error) { fatalError = [fatalError, error.message].filter(Boolean).join('; '); }
    if (after) await writeNew('source-after.json', after);
  }
  for (const entry of suite) if (!outcomes.some(row => row.name === entry.name)) outcomes.push({ ...entry, status: 'not-run', reason: 'Prerequisite or evidence failure prevented a result.' });
  for (const outcome of outcomes) {
    outcome.sourceStable = source ? sourceStable : null;
    outcome.sourceVerification = 'Source before first command and after last; lead owns no concurrent source writes and sole native lane.';
    if (source && !sourceStable && outcome.status === 'passed') outcome.status = 'failed';
    await writeFile(`${output}/${outcome.name}.result.json`, json(outcome), { mode: 0o600 }); // Finalizes this attempt only.
  }
  const result = { scope: config.scope, status: preflight?.status === 'passed' && sourceStable && !fatalError && !controller.signal.aborted
      && outcomes.length === suite.length && outcomes.every(row => row.status === 'passed') ? 'passed' : 'failed',
    preflightPassed: preflight?.status === 'passed', sourceStable, interrupted: controller.signal.aborted, activityFenceRetained,
    outcomes, notRun: outcomes.filter(row => row.status === 'not-run').map(row => row.name), ...(fatalError ? { fatalError } : {}),
    limitations: ['Focused26-command/23-case validation only; no complete native workspace, browser, provider or installed acceptance.',
      'Native descendants are not certified settled by wrapper exit; lead records separate owner settlement and removes the empty activity fence before a later native run.'] };
  writeFileSync(`${output}/result.json`, json(result), { flag: 'wx', mode: 0o600 });
  process.exitCode = result.status === 'passed' ? 0 : 1;
  process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop);
}
