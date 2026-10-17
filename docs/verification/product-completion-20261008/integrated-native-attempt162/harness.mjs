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
  "scope": "Step1 BASE-03 capacity diagnosis after accepted history161. Exact v5 seven-file failure-only diagnostic delta; original64-project case once. No cause or behavior repair claim.",
  "launchEnabled": true,
  "previousDirectory": "integrated-native-attempt161",
  "previousHarnessSha256": "f5379d1ade99f2224b2f40baff095dd7e4b4d0c90544d22959a13a2602d2b8e7",
  "previousSourceSha256": "db2765f46a3c17b286863b6c4cf35deb20ca82400e2258716bafbb27dada21c5",
  "previousSourceIdentitySha256": "b453b46137717a0ee54e5d0cc3f9108a54e0cdceb643ab3149c5f948917ac25b",
  "previousResultSha256": "aa0e506a604da08a4c86a23d68740a699f5c4d636ba48fe002a1c00a620031b5",
  "packagePins": {
    "diagnostic-v5.patch": "b4ed48721b84f8c1d8b2a7ded5ddb78d970876ab767a33592bc9cdfc7cfb77f8",
    "diagnostic-v5-manifest.json": "1350301968922c8f8b71430a83e0e66d5e7935dacd67cc9dcf19bbfd0082c530",
    "v5-checks.json": "3a8a67473e80e56158a33c6fcaaca200c997fd2593f5c28da20cb32b9ead585d"
  },
  "extraEvidencePins": {
    "target/completion162/capacity-v5-review/review.json": "2af1083fb8490b5f9a7af4c9b50ce023795ae2406679c5172b45ca08fe312099",
    "target/completion162/capacity-v5-review/inspection.json": "77ca6467fc21c93cde0f0b0fad3d6ea744f738d63e751172b4539db7ccf33867",
    "crates/orchestrator/Cargo.toml": "111601ecd507be15c56abd365c9b2e14a23653866e4c046c8db2d29298b98c9c"
  },
  "increments": [
    {
      "path": "crates/orchestrator/src/projects.rs",
      "baseSha256": "207bc099487ea475e759864a7dc487517a049a0d5e3627ba0ac99dd55574414a",
      "baseBytes": 29633,
      "newSha256": "03eadfb439f9e9ac82bcd20f30fd018dc5f3473de356df688ff732de6e96a84b",
      "newBytes": 32581
    },
    {
      "path": "crates/orchestrator/src/projects_selection.rs",
      "baseSha256": "9a060e5209af014c8883323eca16690730dcc93df578a6691b8b846f2b4cba78",
      "baseBytes": 26182,
      "newSha256": "26de97003aa212f9bab641c72664bc3bd7d107f2ca5c9febc47cd2c487ba70d5",
      "newBytes": 28035
    },
    {
      "path": "crates/orchestrator/src/projects_tests.rs",
      "baseSha256": "c2d8e2b361a8dd371493309647ec1bfe1e354e9b277ba5012b30bcf48d95a76d",
      "baseBytes": 29351,
      "newSha256": "45a78a5bcaed32679326f5984220b1e03b98766bbd2ec11455f2055d125299d5",
      "newBytes": 29606
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_project.rs",
      "baseSha256": "0deed00d0824f735f13616b4b00ced6109ce9df1b87c5777e8abddc9aabb7c4d",
      "baseBytes": 24722,
      "newSha256": "c50e7036e86948ac8b347a13f880dd29585f17636a475799e4a3730ce3642aee",
      "newBytes": 25120
    },
    {
      "path": "crates/storage/src/execution_receipts_desktop_selection.rs",
      "baseSha256": "b57c966f27bf1b974a5047a7493d89705ebbce9691ac99f097e34a625cef9429",
      "baseBytes": 23248,
      "newSha256": "878f4f0a2230a945b61b2a5df63de293a3c77e027920900fc93b40875626f2c2",
      "newBytes": 23615
    },
    {
      "path": "crates/storage/src/inventory.rs",
      "baseSha256": "5abab2feac24377dc310eb71fc99faa9b0ddba5295d45a0a3c3a75366e6dc3c1",
      "baseBytes": 50101,
      "newSha256": "701a5f32f615d731bafcfc9193d6699417793c7139c484a1238e7940224654cd",
      "newBytes": 50505
    },
    {
      "path": "crates/storage/src/namespace_initialization.rs",
      "baseSha256": "e598c118a0ff3ed6cb8c5be6faaa6e209dde2a29fef41900996925898ac4910b",
      "baseBytes": 37021,
      "newSha256": "0cf35b328c4fcb58cea6ab3b2de75d855e61e554c488f301dbb67417e02ed49a",
      "newBytes": 37416
    }
  ],
  "previousCases": [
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
  "cases": [
    {
      "crate": "codeswitch-orchestrator",
      "name": "service::projects::tests::registration_validates_directory_and_capacity_without_creating_files",
      "purpose": "Original invalid-directory,64 registrations,65th refusal and exact count assertions; one fresh diagnostic execution only."
    }
  ],
  "existingDiagnosticFeature": "crates/orchestrator/Cargo.toml dev-dependency already enables codeswitch-storage fault-injection. --lib compiles orchestrator cfg(test); no added feature/dependency/timeout.",
  "metadataAddendum": "Independent review supersedes stale ACK160-retry1 prerequisite in preserved v5 manifest: accepted160-retry2 and accepted stable161 plus separate owner settlement are required."
};
const directory = process.argv[2];
if (directory !== 'integrated-native-attempt162' || !process.argv[3] || process.argv.length !== 4) {
  throw Error('Use native162.mjs integrated-native-attempt162 <actual-lead-launch-record.json>');
}
if (config.launchEnabled !== true || config.previousDirectory !== 'integrated-native-attempt161'
    || !/^[a-f0-9]{64}$/.test(config.previousHarnessSha256 ?? '')) {
  throw Error('Preparation only: review accepted history161 and actual settlement before enabling native162.');
}
const output = `${root}/docs/verification/product-completion-20261008/${directory}`;
const previous = `${root}/docs/verification/product-completion-20261008/${config.previousDirectory}`;
const packageRoot = `${root}/target/completion160/capacity-recovery`;
const targetDirectory = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const suite = [
  { name: 'format', command: native('fmt', '--all', '--', '--check') },
  { name: 'clippy', command: native('clippy', '--keep-going', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
  { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
  ...config.cases.map(test => ({ name: 'capacity', exactTest: test.name, crate: test.crate,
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
  assert(launch.kind === 'native162 capacity-diagnostic launch prerequisites', 'Wrong launch-evidence kind.');
  for (const key of ['native161Settled', 'soleNativeLane', 'noConcurrentSourceWrites', 'noConcurrentHeavyFrontend', 'capacityDiagnosticOnlyIntegrated', 'freshCapacityAttemptNeverStarted']) {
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
    assert(hash(bytes) === digest, `Reviewed v5 diagnostic package changed: ${file}`);
    packageEvidence.push({ file, bytes: bytes.length, sha256: digest });
  }
  const extraEvidence = [];
  for (const [file, digest] of Object.entries(config.extraEvidencePins)) {
    const bytes = await readFile(`${root}/${file}`);
    assert(hash(bytes) === digest, `Reviewed evidence or diagnostic feature baseline changed: ${file}`);
    extraEvidence.push({ file, bytes: bytes.length, sha256: digest });
  }
  const priorBytes = await readFile(`${previous}/result.json`), prior = JSON.parse(priorBytes);
  assert(hash(priorBytes) === config.previousResultSha256, 'Accepted native161 final result changed.');
  const priorSuite = [
    { name: 'format', command: native('fmt', '--all', '--', '--check') },
    { name: 'clippy', command: native('clippy', '--keep-going', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
    { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
    ...config.previousCases.map((test, index) => ({ name: `history-${String(index + 1).padStart(2, '0')}`, exactTest: test.name,
      command: native('test', '-p', test.crate, '--lib', test.name, '--offline', '--locked', '--', '--test-threads=1', '--exact', '--nocapture') })),
  ];
  assert(config.previousCases.length === 23 && priorSuite.length === 26 && prior.status === 'passed'
    && prior.preflightPassed === true && prior.sourceStable === true && !prior.interrupted && !prior.fatalError
    && prior.notRun.length === 0 && prior.outcomes.length === priorSuite.length, 'Native161 must have a complete stable26-command pass.');
  assert(hash(await readFile(`${previous}/harness.mjs`)) === config.previousHarnessSha256, 'Accepted native161 harness identity changed.');
  const priorLogs = [];
  for (let index = 0; index < priorSuite.length; index++) {
    const expected = priorSuite[index], outcome = prior.outcomes[index];
    assert(outcome.name === expected.name && same(outcome.command, expected.command) && outcome.status === 'passed'
      && outcome.sourceStable === true && outcome.exitCode === 0 && !outcome.signal && !outcome.interrupted
      && !outcome.spawnError && !outcome.processOutcomeUnknown, `Native161 ${expected.name} is not a complete exact pass.`);
    const bytes = await readFile(`${previous}/${outcome.name}.log`);
    assert(hash(bytes) === outcome.logSha256 && bytes.length === outcome.logBytes, `Native161 ${outcome.name} log changed.`);
    assert(same(await readJSON(`${previous}/${outcome.name}.result.json`), outcome), `Native161 ${outcome.name} result differs from final result.`);
    if (expected.exactTest) {
      const selection = exactCaseResults(bytes, expected.exactTest);
      assert(selection.passed && same(selection, outcome.nativeResults), `Native161 ${outcome.name} exact one-case evidence changed.`);
    }
    priorLogs.push({ name: outcome.name, bytes: bytes.length, sha256: hash(bytes) });
  }
  const priorBefore = await readJSON(`${previous}/source-before.json`), priorAfter = await readJSON(`${previous}/source-after.json`);
  unchanged(priorBefore, priorAfter);
  assert(priorAfter.sha256 === config.previousSourceSha256 && priorAfter.identitySha256 === config.previousSourceIdentitySha256, 'Accepted native161 source/provenance identity changed.');
  source = await sourceSnapshot(root);
  await writeNew('source-before.json', source); // Preserve even a subsequently rejected capture.
  validateSnapshot(source);
  const oldEntries = new Map(priorAfter.inputs.map(item => [item.path, item]));
  const newEntries = new Map(source.inputs.map(item => [item.path, item]));
  const changed = [...new Set([...oldEntries.keys(), ...newEntries.keys()])]
    .filter(path => !same(oldEntries.get(path), newEntries.get(path))).sort();
  const expectedChanged = config.increments.map(item => item.path).sort();
  assert(same(changed, expectedChanged), 'Only the reviewed seven-file capacity diagnostic may differ from accepted native161; no other increment is admitted.');
  for (const item of config.increments) {
    const old = oldEntries.get(item.path), current = newEntries.get(item.path);
    assert(old?.kind === 'file' && old.sha256 === item.baseSha256 && old.bytes === item.baseBytes, `V5 diagnostic base changed: ${item.path}`);
    assert(current?.kind === 'file' && current.sha256 === item.newSha256 && current.bytes === item.newBytes
      && current.mode === old.mode, `Integrated v5 file differs from reviewed bytes/mode: ${item.path}`);
  }
  const newDirtyPath = 'crates/storage/src/inventory.rs';
  assert(!priorAfter.git.dirty.some(item => item.path === newDirtyPath), 'Native161 inventory diagnostic base must be Git-clean.');
  const expectedGit = { ...priorAfter.git, dirty: [...priorAfter.git.dirty,
    { path: newDirtyPath, index: ' ', worktree: 'M' }].sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0) };
  assert(same(source.git, expectedGit), 'Only the exact inventory.rs worktree-modified Git entry may be added since native161.');
  for (const field of ['dependencies', 'toolchain']) assert(same(source[field], priorAfter[field]), `Unexpected ${field} change since native161.`);
  preflight = { status: 'passed', launchPath, launchSha256: hash(launchBytes), launch, settlementPath, settlementSha256: hash(settlementBytes),
    native161Directory: config.previousDirectory, native161ResultSha256: hash(await readFile(`${previous}/result.json`)), priorSourceSha256: priorAfter.sha256,
    priorSourceIdentitySha256: priorAfter.identitySha256, currentSourceSha256: source.sha256,
    currentSourceIdentitySha256: source.identitySha256, changed, packageEvidence, extraEvidence, priorLogs };
  await writeNew('preflight.json', preflight);
  await writeNew('plan.json', { ...config, suite, sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256,
    exclusions: [], boundaries: 'One integrated change and one native lane. No automatic retry, deadline adjustment, provider/installed qualification or next increment.' });
  await mkdir(`${output}/active-native`, { mode: 0o700 });
  activityFenceRetained = true;
  await writeNew('activity.json', { createdAt: new Date().toISOString(), owner: 'native162 runner', fence: `${output}/active-native`,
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
    limitations: ['Focused4-command/one original capacity case diagnostic only; no cause, behavior repair, performance, complete workspace, browser, provider or installed acceptance.',
      'Native descendants are not certified settled by wrapper exit; lead records separate owner settlement and removes the empty activity fence before a later native run.'] };
  writeFileSync(`${output}/result.json`, json(result), { flag: 'wx', mode: 0o600 });
  process.exitCode = result.status === 'passed' ? 0 : 1;
  process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop);
}
