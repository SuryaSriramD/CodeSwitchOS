import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { runCommand } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/qualification-run.mjs';
import { sourceSnapshot, unchanged, validateSnapshot } from '/Volumes/HD-B1/HD-Projects/CodeSwitchOS/scripts/release-evidence.mjs';

const enabled = false;
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const output = `${root}/docs/verification/product-completion-20261008/integrated-native-attempt167`;
const target = '/Users/suryasriramduvvuri/Library/Caches/CodeSwitchOS/cargo-targets/bb476ba44205babd5604df5f';
const predecessor = `${root}/docs/verification/product-completion-20261008/integrated-native-attempt165`;
const canceled = `${root}/docs/verification/product-completion-20261008/baseline-sequence-20261016/loopback-prerequisite166/window/canceled-settlement.json`;
const baseCommand = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-orchestrator', '--lib', '--offline', '--locked'];
const commands = [
  { name: 'list', command: [...baseCommand, '--', '--list'] },
  { name: 'orchestrator', command: [...baseCommand, '--', '--test-threads=1'] },
];
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const read = path => JSON.parse(fs.readFileSync(path));
const assert = (value, message) => { if (!value) throw Error(message); };
const save = (name, value) => fs.writeFileSync(`${output}/${name}`, `${JSON.stringify(value, null, 2)}\n`, { flag: 'wx', mode: 0o600 });
if (!enabled) throw Error('Disabled until lead verifies sole native lane and exact preparation.');
assert(process.argv.length === 3, 'Supply the actual launch record.');
assert(process.env.CARGO_NET_OFFLINE === 'true' && process.env.CARGO_BUILD_JOBS === '1' && process.env.CARGO_TARGET_DIR === target, 'Use the fixed offline single-job native lane.');
fs.mkdirSync(output, { mode: 0o700 });
fs.mkdirSync(`${output}/active-native`);
const controller = new AbortController();
const stop = () => controller.abort();
process.on('SIGINT', stop); process.on('SIGTERM', stop);
let before, after, fatalError, selected = [], completeSelection = false;
const outcomes = [];
try {
  save('owner.json', { at: new Date().toISOString(), pid: process.pid, ppid: process.ppid });
  const launchBytes = fs.readFileSync(process.argv[2]), launch = JSON.parse(launchBytes);
  assert(launch.kind === 'native167 original orchestrator target launch' && launch.soleNativeLane === true && launch.sourceFrozen === true && launch.canceledHostOperationSettled === true, 'Missing actual launch prerequisites.');
  assert(hash(fs.readFileSync(canceled)) === 'f2b374dfc646c82d4b507344a8ad37d26c769608e5e9e1a77b796e77f69f43e5', 'Canceled operation evidence changed.');
  const settlement = read(canceled);
  assert(settlement.status === 'canceled-no-owned-host-change' && settlement.aliasAbsent && settlement.baselinePreserved && settlement.ownedAddition === false, 'Host operation not settled.');
  assert(hash(fs.readFileSync(`${predecessor}/result.json`)) === 'c2875469ef105e8fa1035ee8d5479da3a1f5353d4adcaf0a91f702dbda1f039f', 'Accepted165 result changed.');
  assert(hash(fs.readFileSync(`${predecessor}/settlement.json`)) === 'dfe4150bd5c3860c9a08534e648c8bbc60534e29ca385d95f1260a85817cc61b', 'Accepted165 settlement changed.');
  before = await sourceSnapshot(root); save('source-before.json', before); validateSnapshot(before);
  const acceptedSource = read(`${predecessor}/source-after.json`); validateSnapshot(acceptedSource); unchanged(acceptedSource, before);
  assert(before.sha256 === '2c18d180818ccf1bb9f3f4c5d4ee1266b05e386b4d2530976617c795725f2d1d' && before.identitySha256 === '47a6ecca2e5ed2fe288dc0cac4036e6faaa2813ae595b7a23eebb633621f86a7', 'Source differs from accepted165.');
  save('plan.json', { at: new Date().toISOString(), launch, launchSha256: hash(launchBytes), commands, sourceSha256: before.sha256, sourceIdentitySha256: before.identitySha256, scope: 'Complete original orchestrator library target, including the previously unavailable589 outcomes. No new exclusion, feature, deadline, administrator request or full-workspace acceptance.' });
  for (const item of commands) {
    assert(!controller.signal.aborted, 'Interrupted before command; no further dispatch.');
    const startedAt = new Date().toISOString();
    save(`${item.name}.started.json`, { ...item, startedAt });
    process.stdout.write(`Running ${item.name}\n`);
    const outcome = await runCommand(item.command, { root, logPath: `${output}/${item.name}.log`, signal: controller.signal });
    const bytes = fs.readFileSync(`${output}/${item.name}.log`);
    const record = { ...item, startedAt, finishedAt: new Date().toISOString(), ...outcome, logBytes: bytes.length, logSha256: hash(bytes) };
    save(`${item.name}.result.json`, record); outcomes.push(record);
    assert(outcome.exitCode !== null && !outcome.signal && !outcome.spawnError && !outcome.interrupted && !controller.signal.aborted, 'Command interrupted or outcome uncertain; separate owner recovery required.');
    const text = bytes.toString('utf8');
    if (item.name === 'list') {
      assert(outcome.exitCode === 0, 'Test enumeration failed; no test dispatch.');
      selected = [...text.matchAll(/^([^\r\n]+): test$/gm)].map(m => m[1]);
      const counts = [...text.matchAll(/^(\d+) tests, (\d+) benchmarks$/gm)];
      assert(selected.length > 0 && new Set(selected).size === selected.length && counts.length === 1 && +counts[0][1] === selected.length && +counts[0][2] === 0, 'Incomplete or ambiguous full-target enumeration.');
      save('selected-tests.json', selected);
    } else {
      const observed = [...text.matchAll(/^test ([^\r\n]+) \.\.\. (ok|FAILED|ignored)(?:, [^\r\n]*)?$/gm)].map(m => ({ name: m[1], status: m[2] }));
      const announcements = [...text.matchAll(/^running (\d+) tests$/gm)];
      const summaries = [...text.matchAll(/^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/gm)];
      assert(announcements.length === 1 && +announcements[0][1] === selected.length && summaries.length === 1, 'Missing full-target announcement or final summary.');
      assert(observed.length === selected.length && new Set(observed.map(x => x.name)).size === selected.length && JSON.stringify(observed.map(x => x.name).sort()) === JSON.stringify([...selected].sort()), 'Missing, duplicate or unexpected test outcomes.');
      const summary = summaries[0];
      const counts = { passed: observed.filter(x => x.status === 'ok').length, failed: observed.filter(x => x.status === 'FAILED').length, ignored: observed.filter(x => x.status === 'ignored').length };
      assert(counts.passed === +summary[2] && counts.failed === +summary[3] && counts.ignored === +summary[4] && +summary[5] === 0 && +summary[6] === 0, 'Outcome accounting differs from summary or target was filtered.');
      completeSelection = true;
      save('selection-result.json', { selected: selected.length, observed, counts, status: summary[1], duration: summary[7], completeSelection });
      assert(outcome.exitCode === 0 && summary[1] === 'ok' && counts.failed === 0, 'Complete target has failures; retain exact outcomes.');
    }
    process.stdout.write(`${item.name}: completed\n`);
  }
} catch (error) { fatalError = error.message; }
let sourceStable = false;
try { after = await sourceSnapshot(root); save('source-after.json', after); validateSnapshot(after); assert(before, 'No initial source snapshot'); unchanged(before, after); sourceStable = true; }
catch (error) { fatalError = fatalError ? `${fatalError}; final source: ${error.message}` : error.message; }
const status = !fatalError && !controller.signal.aborted && sourceStable && completeSelection && outcomes.length === commands.length ? 'passed' : 'failed-or-incomplete';
save('result.json', { at: new Date().toISOString(), status, sourceStable, interrupted: controller.signal.aborted, completeSelection, outcomes, ...(fatalError ? { fatalError } : {}), remainingCommands: commands.slice(outcomes.length), activityFenceRetained: true, limits: 'Separate actual outer exit, independent source/log/outcome verification and native-owner settlement required. Ignored cases, complete workspace, endpoint, provider and installed acceptance remain separate.' });
process.exitCode = status === 'passed' ? 0 : 1;
process.removeListener('SIGINT', stop); process.removeListener('SIGTERM', stop);
process.stdout.write(`${status}\n`);
