// Read-only native167 final-artifact verification. No command, snapshot or process probe.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { pathToFileURL } from 'node:url';

const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const evidenceRoot = `${root}/docs/verification/product-completion-20261008`;
const original = `${evidenceRoot}/integrated-native-attempt167`;
const predecessor = `${evidenceRoot}/integrated-native-attempt165`;
const sourceSha256 = '2c18d180818ccf1bb9f3f4c5d4ee1266b05e386b4d2530976617c795725f2d1d';
const identitySha256 = '47a6ecca2e5ed2fe288dc0cac4036e6faaa2813ae595b7a23eebb633621f86a7';
const pins = {
  [`${original}/runner-disabled.mjs`]: '26f6697783a2e077a49a2b297d4c4b55c503c2fd969f1a8050c8451c124ebe36',
  [`${original}/runner-active.mjs`]: '521f184696a01f2b66922b17c4ec7dae84cc7ceef372a82eb8eb0c257dcf7729',
  [`${original}/launch.json`]: 'bf8ee03a9e1626a2cd7500031f79b88e701ba2ccb7ef286f174a0c8607f1268f',
  [`${original}/independent-review.json`]: '172cebec39e6800402b93b21258abd4307e38b6ad24e8678b121a197d02727b1',
  [`${original}/startup-observation.json`]: '247beca26ad56da20a4c3341c8d4b660086e9393a5238f30ec4679990bd8fd03',
  [`${original}/project-history-observation.json`]: '5404addb7e75cc5dd28e8d45c0e8b5cc34f5ef0e6faf4f80dc9d6eb719fe4b46',
  [`${original}/offline-accounting-v2/interleaved-accounting-v2.mjs`]: '12ef768dfcf901bb8ab002e1187e935a203567e31bf86c48e5a99bd9bdda82e0',
  [`${root}/scripts/release-evidence.mjs`]: 'b5b2372b0c3069a37cf2dc02000176903f66f90557f2fe1b4b3483dcd1c3c959',
  [`${predecessor}/result.json`]: 'c2875469ef105e8fa1035ee8d5479da3a1f5353d4adcaf0a91f702dbda1f039f',
  [`${predecessor}/settlement.json`]: 'dfe4150bd5c3860c9a08534e648c8bbc60534e29ca385d95f1260a85817cc61b',
  [`${predecessor}/source-after.json`]: '6768150c8833836e86978227b9c09df04f54060aa2eeb2acd1bfefc3c4b6db21',
  [`${evidenceRoot}/baseline-sequence-20261016/observation-gap157/orchestrator-incomplete-accounting.json`]: '8f9d15a8c8aa19b7831ff7e52e57dba7a55fa4b8ab32163a2bce7bfa60d60c5d',
};
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const equal = (left, right) => JSON.stringify(left) === JSON.stringify(right);
const inputs = new Map(), checks = [], report = {
  kind: 'native167 read-only completed-artifact verification',
  evidenceVerified: false, explicitTargetPass: false, qualificationAccepted: false,
  actualOuterExit: null, nativeOwnerSettlement: null, originalRunnerRetained: true,
  limits: [
    'Actual outer exit and separate native-owner settlement remain required from the lead.',
    'No native/Cargo/browser/host/process operation, source snapshot or artifact mutation is performed.',
    'Current exact membership is verified; unenumerated historical missing names are not reconstructed.',
    'A current pass does not explain historical startup/capacity failures or qualify workspace/endpoint/installed gates.',
  ],
};
function requireCheck(condition, label) {
  checks.push({ label, passed: Boolean(condition) });
  if (!condition) throw Error(label);
}
function read(path) {
  if (!inputs.has(path)) inputs.set(path, fs.readFileSync(path));
  return inputs.get(path);
}
const json = path => JSON.parse(read(path));
const own = name => `${original}/${name}`;
try {
  requireCheck(process.argv.length === 2, 'Use this fixed verifier without arguments, after original final artifacts exist.');
  // Required final records are read before any log. An active/incomplete run refuses here.
  const result = json(own('result.json'));
  const after = json(own('source-after.json'));
  const command = json(own('orchestrator.result.json'));
  report.originalRunner = { status: result.status, fatalError: result.fatalError ?? null, completeSelection: result.completeSelection, sourceStable: result.sourceStable, interrupted: result.interrupted };
  for (const [path, expected] of Object.entries(pins)) requireCheck(digest(read(path)) === expected, `Pinned input: ${path}`);
  const disabled = read(own('runner-disabled.mjs')).toString('utf8'), active = read(own('runner-active.mjs')).toString('utf8');
  requireCheck(disabled.split('const enabled = false;').length === 2 && active === disabled.replace('const enabled = false;', 'const enabled = true;'), 'Original runner activation is exactly one Boolean.');
  const launch = json(own('launch.json')), plan = json(own('plan.json'));
  requireCheck(plan.launchSha256 === digest(read(own('launch.json'))) && equal(plan.launch, launch), 'Original plan binds the exact launch record.');
  requireCheck(launch.originalRunnerSha256 === pins[own('runner-disabled.mjs')] && launch.activatedRunnerSha256 === pins[own('runner-active.mjs')], 'Launch binds both original runner hashes.');
  const acceptedResult = json(`${predecessor}/result.json`), acceptedSettlement = json(`${predecessor}/settlement.json`);
  requireCheck(acceptedResult.status === 'passed' && acceptedResult.sourceStable === true && acceptedResult.interrupted === false && acceptedSettlement.resultSha256 === pins[`${predecessor}/result.json`] && acceptedSettlement.outerSession.exitCode === 0, 'Accepted165 result and original settlement remain pinned.');
  const { validateSnapshot, unchanged } = await import(pathToFileURL(`${root}/scripts/release-evidence.mjs`).href);
  const accepted = json(`${predecessor}/source-after.json`), before = json(own('source-before.json'));
  for (const [name, snapshot] of [['accepted165', accepted], ['before167', before], ['after167', after]]) {
    validateSnapshot(snapshot);
    requireCheck(snapshot.schema === 2 && snapshot.sha256 === sourceSha256 && snapshot.identitySha256 === identitySha256, `${name} authenticates the pinned source and provenance.`);
  }
  unchanged(accepted, before); unchanged(before, after);
  requireCheck(plan.sourceSha256 === sourceSha256 && plan.sourceIdentitySha256 === identitySha256, 'Original plan source identity matches authenticated snapshots.');
  report.source = { sourceSha256, identitySha256, inputs: after.inputs.length, accepted165EqualsBeforeEqualsAfter: true };
  for (const name of ['list.result.json', 'list.log', 'orchestrator.log', 'selected-tests.json', 'list.started.json', 'orchestrator.started.json']) read(own(name));
  const list = json(own('list.result.json')), selected = json(own('selected-tests.json'));
  const base = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-orchestrator', '--lib', '--offline', '--locked'];
  const commands = [{ name: 'list', command: [...base, '--', '--list'] }, { name: 'orchestrator', command: [...base, '--', '--test-threads=1'] }];
  requireCheck(equal(plan.commands, commands) && equal(result.remainingCommands, []) && result.activityFenceRetained === true, 'Exact unfiltered command plan completed with original activity fence retained.');
  for (const [index, row] of [list, command].entries()) {
    const start = json(own(`${commands[index].name}.started.json`));
    requireCheck(row.name === commands[index].name && equal(row.command, commands[index].command) && equal(start, { ...commands[index], startedAt: row.startedAt }), `Original ${row.name} command/start binding.`);
  }
  const { auditCompletedDirectory } = await import(pathToFileURL(`${original}/offline-accounting-v2/interleaved-accounting-v2.mjs`).href);
  const accounting = auditCompletedDirectory(original);
  report.offlineAccounting = accounting;
  requireCheck(accounting.accountingComplete, 'Reviewed explicit-outcome accounting and original command/log/result guards pass.');
  const log = read(own('orchestrator.log'));
  requireCheck(accounting.logBytes === log.length && accounting.logSha256 === digest(log), 'Reviewed accounting used the retained final log bytes.');
  const lines = log.toString('utf8').split('\n').map(line => line.endsWith('\r') ? line.slice(0, -1) : line);
  const observations = new Map(accounting.accounting.observations.map(row => [row.name, row]));
  const current = name => { requireCheck(observations.has(name), `Explicit current outcome for ${name}`); return observations.get(name); };
  const review = json(own('independent-review.json')), gap = review.historicalGap;
  const historical = json(gap.accounting.path);
  requireCheck(pins[gap.accounting.path] === gap.accounting.sha256 && read(gap.accounting.path).length === gap.accounting.bytes && equal(historical.failedNames, gap.failedNames) && historical.stalledCase === gap.stalledCase && historical.noCompletedOutcome === gap.missing && historical.announcedTests === gap.announced && historical.neverReachedCases === gap.unreached && historical.sectionSha256 === gap.sectionSha256 && equal(historical.completedIndividualStatuses, gap.individualOutcomes), 'Historical failed/stalled names and aggregate gap match the pinned independent review.');
  requireCheck(gap.failedNames.length === 9 && new Set([...gap.failedNames, gap.stalledCase]).size === 10, 'Nine distinct historical failures and one distinct stalled case.');
  report.historicalCases = [...gap.failedNames.map(name => ({ historicalOutcome: 'FAILED', ...current(name) })), { historicalOutcome: 'missing-stalled', ...current(gap.stalledCase) }];
  function prefix(record, label) {
    const item = record.originalLogPrefix;
    requireCheck(record.originalSession === 40897 && item.path === 'orchestrator.log' && Number.isSafeInteger(item.bytes) && item.bytes > 0 && item.bytes <= log.length && digest(log.subarray(0, item.bytes)) === item.sha256, `${label} exact observed prefix is retained in the final log.`);
    return item;
  }
  const startup = json(own('startup-observation.json')), history = json(own('project-history-observation.json'));
  const startupPrefix = prefix(startup, 'Startup'), historyPrefix = prefix(history, 'Project history');
  requireCheck(equal(startup.observedCases.map(row => row.name), gap.failedNames.slice(0, 7)) && startup.observedPassed === 7, 'Startup observation covers exactly the seven historical startup failures.');
  for (const row of startup.observedCases) {
    const actual = current(row.name);
    requireCheck(row.status === 'ok' && actual.status === 'ok' && actual.startLine === row.line && actual.statusLine === row.line && lines[row.line - 1] === row.text, `Retained startup line/status: ${row.name}`);
  }
  const legacy = history.case, actual = current(legacy.name);
  requireCheck(legacy.name === gap.failedNames[7] && legacy.status === 'ok' && actual.status === 'ok' && actual.startLine === legacy.startLine && actual.statusLine === legacy.statusLine && equal(lines.slice(legacy.startLine - 1, legacy.statusLine), legacy.exactLines), 'Retained project-history diagnostic and explicit terminal status match final accounting.');
  report.observedPrefixVerification = { startup: startupPrefix, projectHistory: historyPrefix, verified: true };
  const namedGap = review.currentCountEvidence.originalMissingCasesRecoveredBy159;
  requireCheck(new Set(namedGap).size === namedGap.length && namedGap.includes(gap.stalledCase) && namedGap.length === 4 && gap.missing - namedGap.length === review.currentCountEvidence.originalMissingNotCoveredBy159_161_162, 'Named historical missing subset and aggregate remainder are internally consistent.');
  report.coverage = {
    currentSelected: selected.length, currentExplicitOutcomes: accounting.accounting.observations.length, currentCounts: accounting.accounting.counts,
    ignored: accounting.accounting.observations.filter(row => row.status === 'ignored'),
    historicalAnnounced: gap.announced, historicalMissingAggregate: gap.missing, historicalStalled: gap.stalled, historicalUnreached: gap.unreached,
    knownPreviouslyMissing: namedGap.map(current),
    remainingHistoricalMissingNamesNotEnumerated: gap.missing - namedGap.length,
    individuallyIdentifiedAll589HistoricalMissing: false,
    limitation: 'Full current target membership has explicit outcomes. The independent review names four of the historical589 missing cases; the other585 identities are unavailable here. A count difference is not proof of exact old-to-new membership or case identity.',
  };
  // Recheck all bytes after the helper's independent reads/imports. Any drift refuses.
  for (const [path, bytes] of inputs) requireCheck(fs.readFileSync(path).equals(bytes), `Unchanged verification input: ${path}`);
  report.evidenceVerified = true;
  report.explicitTargetPass = accounting.explicitTargetPass;
  report.expectedOuterExitFromOriginalRunner = result.status === 'passed' ? 0 : 1;
  report.status = accounting.explicitTargetPass ? 'verified-target-pass-pending-lead-settlement' : 'verified-target-failure-pending-lead-settlement';
} catch (error) {
  report.status = 'refused'; report.error = error.message;
  report.evidenceVerified = false; report.explicitTargetPass = false;
}
report.checks = checks;
report.inputDigests = [...inputs].map(([path, bytes]) => ({ path, bytes: bytes.length, sha256: digest(bytes) }));
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exitCode = report.evidenceVerified && report.explicitTargetPass ? 0 : 1;
