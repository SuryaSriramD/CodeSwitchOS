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
  "scope": "Step1 BASE-03 fixed three-resource disposable fileport custody fixture only. Formatting, strict Clippy, actual Rust1.88 and the complete exact14-case module once; no production or egress qualification.",
  "launchEnabled": false,
  "packageReviewComplete": true,
  "previousDirectory": "baseline-browser163",
  "previousSourceSha256": "c56487ac36b598d1487b579175f789210589d6bbf482ff4d991cf61d364182a6",
  "previousSourceIdentitySha256": "8206f53ac1f83e17926b0bd4faaf4d0cfeeb5188dfcd148c47f6a12355095048",
  "previousSourceEntries": 2314,
  "previousEvidencePins": {
    "source-before.json": "8d3ef4fc5f6b0d56e5381dd8bde26570e038b4d982da50de0478237b17ed358e",
    "source-after.json": "788bdd41c4f7ad8925e63b70fe1b4268fca628a836ef3cbf2130e1be32217a46",
    "result.json": "0c729766d6968e39951dc85b2f3d5108eb0d409a88670b26c1c9cb9b3033071d",
    "editor-browser.result.json": "a967377be1984153cecf88fdf17eeaa68ba4c2a0333b50e34a6898cb9649f983",
    "lead-verification.json": "333ce7b58e5839c2a54611fc03a534243e0d9e50c4ad858859655c1e17a70faa",
    "settlement.json": "94e82a3e0aba55de89549a493be87df28900ce3c3aefe7c6ceed4238069fe790",
    "checks.json": "da2fea9de92bb7af0693385d9f223bc392d117a28c6ada5ebe36727075617fe3",
    "editor-browser.log": "22d14fc0d2dce92be3d4d36d8be53b29501bb2fa7ea4fbac9dcfc5bbd36bd8c0"
  },
  "shadowSettlement": {
    "path": "docs/verification/product-completion-20261008/baseline-sequence-20261016/endpoint-shadow164/settlement.json",
    "bytes": 911,
    "sha256": "c53513978f7d8f2e5b28311e5aeb6360839cc76830774bc8039c77cd764bf450"
  },
  "packagePins": {
    "manifest-v4.json": "0c6ab3cf17911fb703979847ac3d707db56e2e1b77dd79ffa77090a586de6e74",
    "resource-set-v4.patch": "eb1aa2e66d21404e4a5a421b96fb09ceec60da9b6301224915a6c48fb7615ff8"
  },
  "independentCodeReview": {
    "path": "target/completion165/endpoint-resource-set/independent-implementation-review-v4.json",
    "bytes": 11184,
    "sha256": "544cfeb27b31a798597775a17f06afb431f482a8618a43149e478cadff85e7c5"
  },
  "increments": [
    {
      "path": "crates/providers/src/ordinary_endpoint_fileport_fixture.c",
      "baseSha256": "98fe78579724f0b8918c80ae5176e15f4891875c4fcc4d07d364ab5aa127db60",
      "baseBytes": 19723,
      "newSha256": "7cbc1a2bc9487c480a1b737d3465724f7958a09d1f466dd38d3e76c5a3cc7fc5",
      "newBytes": 28210,
      "mode": 448
    },
    {
      "path": "crates/providers/src/ordinary_endpoint_fileport_probe.c",
      "baseSha256": "8c515049cdcb06dd5a507e76ba03691c6d30b9226a717dc05de7e8605e9b5f65",
      "baseBytes": 5353,
      "newSha256": "e66d2926c59b17dcb4dff9111022638b642e15beb9bf074dc8aa825f41d05fc0",
      "newBytes": 5609,
      "mode": 448
    },
    {
      "path": "crates/providers/src/ordinary_endpoint_fileport_probe.rs",
      "baseSha256": "22c109db2857a6ce5f93e29bba3a40cd87246ebc630cfaa6bc7f0bb015263ccc",
      "baseBytes": 15862,
      "newSha256": "a743fd4fbfecec1307fceee10fd6ac678bdec97721caa2d55d9bd44ab22e40df",
      "newBytes": 18234,
      "mode": 448
    }
  ],
  "expectedTests": [
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::cleanup_diagnostic_preserves_the_original_failure_and_fixed_substages",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::inherited_child_stage_diagnostics_do_not_turn_timeout_into_success",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::subset_failure_diagnostics_keep_isolation_cleanup_and_child_lookup_distinct",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::subset_rpc_and_returned_right_failures_remain_distinct_without_relabelling_history",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::private_transport_diagnostics_preserve_real_bind_failures_and_legacy_meanings",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::helper_exit_keeps_original_port_reserved_without_desktop_descriptor",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::ordinary_fileport_is_socket_capability_not_inert_provider_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::malformed_original_transfer_cannot_supply_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::resource_set_diagnostics_preserve_rejection_and_cleanup_stages",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::missing_resource_descriptor_cannot_supply_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::extra_resource_descriptor_cannot_supply_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::duplicate_resource_identity_cannot_supply_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::wrong_resource_role_cannot_supply_custody",
    "ordinary_runtime_owner::endpoint_fileport_probe::tests::changed_assigned_resource_address_cannot_supply_custody"
  ],
  "packageLimit": "Final v4 package has independent source review; compilation/runtime/installed acceptance remain unproven. Launch remains disabled until lead integration, runner review and actual settled prerequisites."
};
const directory = process.argv[2];
if (directory !== 'integrated-native-attempt165' || !process.argv[3] || process.argv.length !== 4) {
  throw Error('Use native165.mjs integrated-native-attempt165 <actual-lead-launch-record.json>');
}
if (config.launchEnabled !== true || config.packageReviewComplete !== true
    || config.previousDirectory !== 'baseline-browser163' || !config.independentCodeReview
    || !/^[a-f0-9]{64}$/.test(config.independentCodeReview.sha256 ?? '')) {
  throw Error('Preparation only: final code review, exact package and actual settled prerequisites are required before enabling native165.');
}
const output = `${root}/docs/verification/product-completion-20261008/${directory}`;
const previous = `${root}/docs/verification/product-completion-20261008/${config.previousDirectory}`;
const packageRoot = `${root}/target/completion165/endpoint-resource-set`;
const targetDirectory = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const native = (...args) => ['node', 'scripts/native.mjs', 'cargo', ...args];
const suite = [
  { name: 'format', command: native('fmt', '--all', '--', '--check') },
  { name: 'clippy', command: native('clippy', '--keep-going', '--workspace', '--all-targets', '--offline', '--locked', '--', '-D', 'warnings') },
  { name: 'minimum-rust', command: native('+1.88.0', 'check', '--workspace', '--all-targets', '--offline', '--locked') },
  { name: 'fileport-custody', expectedTests: config.expectedTests,
    command: native('test', '-p', 'codeswitch-providers', '--lib', 'ordinary_runtime_owner::endpoint_fileport_probe::', '--offline', '--locked', '--', '--test-threads=1', '--nocapture') },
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
function exactModuleResults(bytes, expected) {
  const text = bytes.toString('utf8');
  const summaries = [...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/gm)]
    .map(m => ({ outcome: m[1], passed: Number(m[2]), failed: Number(m[3]), ignored: Number(m[4]), measured: Number(m[5]), filtered: Number(m[6]), duration: m[7] }));
  // A fixture may put output between the test-name prefix and its final 'ok'.
  const selected = [...text.matchAll(/^test ([A-Za-z0-9_:]+) \.\.\. /gm)].map(m => m[1]);
  const announced = [...text.matchAll(/^running (\d+) tests?$/gm)].map(m => Number(m[1]));
  const summary = summaries[0];
  const passed = expected.length === 14 && new Set(expected).size === expected.length
    && announced.length === 1 && announced[0] === expected.length
    && selected.length === expected.length && new Set(selected).size === selected.length
    && same([...selected].sort(), [...expected].sort())
    && summaries.length === 1 && summary.outcome === 'ok' && summary.passed === expected.length && summary.failed === 0
    && summary.ignored === 0 && summary.measured === 0;
  return { expected, announced, selected, summaries, passed };
}
try {
  const launchPath = await realpath(resolve(root, process.argv[3]));
  assert(launchPath.startsWith(`${root}/`), 'Lead launch evidence must be inside the repository.');
  const launchBytes = await readFile(launchPath), launch = JSON.parse(launchBytes);
  assert(launch.kind === 'native165 fileport-custody launch prerequisites', 'Wrong launch-evidence kind.');
  for (const key of ['browser163Settled', 'shadow164Settled', 'soleNativeLane', 'noConcurrentSourceWrites', 'noConcurrentHeavyFrontend', 'custodyFixtureOnlyIntegrated', 'freshCustodyAttemptNeverStarted']) {
    assert(launch[key] === true, `Lead prerequisite not established: ${key}`);
  }
  assert(typeof launch.settlementEvidence === 'string' && /^[a-f0-9]{64}$/.test(launch.settlementEvidenceSha256), 'Actual prior-owner settlement evidence and digest are required.');
  const settlementPath = await realpath(resolve(root, launch.settlementEvidence));
  assert(settlementPath.startsWith(`${root}/`), 'Settlement evidence must be inside the repository.');
  const settlementBytes = await readFile(settlementPath);
  assert(hash(settlementBytes) === launch.settlementEvidenceSha256, 'Settlement evidence digest changed.');
  assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_TARGET_DIR === targetDirectory
    && process.env.CARGO_BUILD_JOBS === '1', 'Use reviewed offline internal Cargo target and one build job.');
  const packageEvidence = [];
  for (const [file, digest] of Object.entries(config.packagePins)) {
    const bytes = await readFile(`${packageRoot}/${file}`);
    assert(hash(bytes) === digest, `Custody package changed: ${file}`);
    packageEvidence.push({ file, bytes: bytes.length, sha256: digest });
  }
  const codeReviewPath = await realpath(resolve(root, config.independentCodeReview.path));
  assert(codeReviewPath.startsWith(`${root}/`), 'Code review must be inside the repository.');
  const codeReviewBytes = await readFile(codeReviewPath);
  assert(hash(codeReviewBytes) === config.independentCodeReview.sha256, 'Independent code-review identity changed.');
  const priorEvidence = [];
  for (const [name, digest] of Object.entries(config.previousEvidencePins)) {
    const bytes = await readFile(`${previous}/${name}`);
    assert(hash(bytes) === digest, `Accepted browser163 evidence changed: ${name}`);
    priorEvidence.push({ name, bytes: bytes.length, sha256: digest });
  }
  const prior = await readJSON(`${previous}/result.json`);
  const priorCommand = await readJSON(`${previous}/editor-browser.result.json`);
  const priorChecks = await readJSON(`${previous}/checks.json`);
  const priorVerification = await readJSON(`${previous}/lead-verification.json`);
  const priorSettlement = await readJSON(`${previous}/settlement.json`);
  assert(prior.status === 'passed' && prior.sourceStable === true && prior.interrupted === false
    && priorChecks.length === 2 && same(priorChecks[0], priorCommand)
    && priorChecks[1].status === 'passed', 'Browser163 must have its complete stable accepted result.');
  assert(priorCommand.name === 'editor-browser' && same(priorCommand.command, ['pnpm', 'test:editor-browser'])
    && priorCommand.status === 'passed' && priorCommand.exitCode === 0 && !priorCommand.signal && !priorCommand.interrupted
    && !priorCommand.spawnError && !priorCommand.processOutcomeUnknown, 'Browser163 command outcome must be a complete pass.');
  assert(priorVerification.status === 'passed' && priorVerification.sourceStable === true
    && priorVerification.sourceEntries === config.previousSourceEntries
    && priorVerification.sourceSha256 === config.previousSourceSha256
    && priorVerification.sourceIdentitySha256 === config.previousSourceIdentitySha256
    && priorVerification.outerSession.exitCode === 0 && priorVerification.outerSession.knownInterruptions.length === 0
    && priorSettlement.outerSession.exitCode === 0 && priorSettlement.knownInterruptions.length === 0
    && priorSettlement.matchingOwnedProcesses.length === 0, 'Browser163 actual outer exit and separate settlement must remain accepted.');
  const shadowBytes = await readFile(`${root}/${config.shadowSettlement.path}`);
  assert(hash(shadowBytes) === config.shadowSettlement.sha256, 'Shadow164 settlement changed.');
  const shadowSettlement = JSON.parse(shadowBytes);
  assert(shadowSettlement.status === 'passed-single-process-feasibility' && shadowSettlement.outerExitCode === 0
    && shadowSettlement.matchingProcesses.length === 0 && shadowSettlement.knownInterruptions.length === 0
    && shadowSettlement.occupiedPassed === 6 && shadowSettlement.releasedPassed === 6, 'Shadow164 must remain separately settled.');
  const priorBefore = await readJSON(`${previous}/source-before.json`), priorAfter = await readJSON(`${previous}/source-after.json`);
  unchanged(priorBefore, priorAfter);
  assert(priorAfter.sha256 === config.previousSourceSha256 && priorAfter.identitySha256 === config.previousSourceIdentitySha256
    && priorAfter.inputs.length === config.previousSourceEntries, 'Accepted browser163 source/provenance identity changed.');
  source = await sourceSnapshot(root);
  await writeNew('source-before.json', source); // Preserve even a subsequently rejected capture.
  validateSnapshot(source);
  const oldEntries = new Map(priorAfter.inputs.map(item => [item.path, item]));
  const newEntries = new Map(source.inputs.map(item => [item.path, item]));
  const changed = [...new Set([...oldEntries.keys(), ...newEntries.keys()])]
    .filter(path => !same(oldEntries.get(path), newEntries.get(path))).sort();
  const expectedChanged = config.increments.map(item => item.path).sort();
  assert(same(changed, expectedChanged), 'Only the reviewed three-file custody fixture may differ from accepted browser163; no other increment is admitted.');
  for (const item of config.increments) {
    const old = oldEntries.get(item.path), current = newEntries.get(item.path);
    assert(old?.kind === 'file' && old.sha256 === item.baseSha256 && old.bytes === item.baseBytes, `Custody fixture base changed: ${item.path}`);
    assert(current?.kind === 'file' && current.sha256 === item.newSha256 && current.bytes === item.newBytes
      && current.mode === old.mode && current.mode === item.mode, `Integrated custody file differs from reviewed bytes/mode: ${item.path}`);
  }
  const newDirtyPaths = config.increments.map(item => item.path);
  assert(newDirtyPaths.length === 3 && new Set(newDirtyPaths).size === 3
    && newDirtyPaths.every(path => !priorAfter.git.dirty.some(item => item.path === path)), 'All three custody base files must be Git-clean in browser163.');
  const expectedGit = { ...priorAfter.git, dirty: [...priorAfter.git.dirty,
    ...newDirtyPaths.map(path => ({ path, index: ' ', worktree: 'M' }))]
    .sort((a, b) => a.path < b.path ? -1 : a.path > b.path ? 1 : 0) };
  assert(same(source.git, expectedGit), 'Only the three exact custody worktree-modified Git entries may be added since browser163.');
  for (const field of ['dependencies', 'toolchain']) assert(same(source[field], priorAfter[field]), `Unexpected ${field} change since browser163.`);
  preflight = { status: 'passed', launchPath, launchSha256: hash(launchBytes), launch, settlementPath, settlementSha256: hash(settlementBytes),
    browser163Directory: config.previousDirectory, priorSourceSha256: priorAfter.sha256, priorSourceIdentitySha256: priorAfter.identitySha256,
    currentSourceSha256: source.sha256, currentSourceIdentitySha256: source.identitySha256, changed, packageEvidence, priorEvidence,
    codeReviewPath, codeReviewSha256: hash(codeReviewBytes), shadowSettlementSha256: hash(shadowBytes) };
  await writeNew('preflight.json', preflight);
  await writeNew('plan.json', { ...config, suite, sourceSha256: source.sha256, sourceIdentitySha256: source.identitySha256,
    exclusions: [], boundaries: 'One integrated change and one native lane. No automatic retry, deadline adjustment, provider/installed qualification or next increment.' });
  await mkdir(`${output}/active-native`, { mode: 0o700 });
  activityFenceRetained = true;
  await writeNew('activity.json', { createdAt: new Date().toISOString(), owner: 'native165 runner', fence: `${output}/active-native`,
    rule: 'This runner never removes the activity fence. Lead retains separate native-owner settlement after the terminal result, then may remove only the empty directory before any later native run.' });
  let stopped = false;
  for (const entry of suite) {
    const { name, command, expectedTests } = entry;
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
    if (expectedTests) {
      record.nativeResults = exactModuleResults(bytes, expectedTests);
      if (!record.nativeResults.passed && record.status === 'passed') {
        record.status = 'failed'; record.selectionError = 'A complete exact14-case module pass with zero failures/ignored/measured was not established.';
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
    limitations: ['Focused4-command/exact14-case disposable custody module only; no production capability, V1/V2 egress, complete workspace, browser, provider or installed acceptance.',
      'Native descendants are not certified settled by wrapper exit; lead records separate owner settlement and removes the empty activity fence before a later native run.'] };
  writeFileSync(`${output}/result.json`, json(result), { flag: 'wx', mode: 0o600 });
  process.exitCode = result.status === 'passed' ? 0 : 1;
  process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop);
}
