// Offline final172 accounting v2: exact original Git fixture output only; no native work or acceptance.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { validateSnapshot, unchanged } from '../../../scripts/release-evidence.mjs';
const root = resolve(dirname(fileURLToPath(import.meta.url)), '../../..');
const directory = 'docs/verification/product-completion-20261008/baseline-candidate172';
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const equal = (a, b) => JSON.stringify(a) === JSON.stringify(b);
const assert = (value, message) => { if (!value) throw Error(message); };
const expectedCommand = ['node', 'scripts/native.mjs', 'cargo', 'test', '--workspace', '--no-fail-fast', '--locked', '--', '--test-threads=1'];
const expectedTargets = [{"key":"unit:codeswitch_desktop:src/lib.rs","rerun":"-p codeswitch-desktop --lib"},{"key":"unit:codeswitch_desktop:src/main.rs","rerun":"-p codeswitch-desktop --bin codeswitch-desktop"},{"key":"unit:codeswitch_orchestrator:src/lib.rs","rerun":"-p codeswitch-orchestrator --lib"},{"key":"integration:admission:tests/admission.rs","rerun":"-p codeswitch-orchestrator --test admission"},{"key":"integration:backup_recovery:tests/backup_recovery.rs","rerun":"-p codeswitch-orchestrator --test backup_recovery"},{"key":"integration:capture_archive:tests/capture_archive.rs","rerun":"-p codeswitch-orchestrator --test capture_archive"},{"key":"integration:capture_desktop:tests/capture_desktop.rs","rerun":"-p codeswitch-orchestrator --test capture_desktop"},{"key":"integration:connections:tests/connections.rs","rerun":"-p codeswitch-orchestrator --test connections"},{"key":"integration:context:tests/context.rs","rerun":"-p codeswitch-orchestrator --test context"},{"key":"integration:context_delivery:tests/context_delivery.rs","rerun":"-p codeswitch-orchestrator --test context_delivery"},{"key":"integration:coordination:tests/coordination.rs","rerun":"-p codeswitch-orchestrator --test coordination"},{"key":"integration:execution:tests/execution.rs","rerun":"-p codeswitch-orchestrator --test execution"},{"key":"integration:managed_workspace:tests/managed_workspace.rs","rerun":"-p codeswitch-orchestrator --test managed_workspace"},{"key":"integration:native_transport:tests/native_transport.rs","rerun":"-p codeswitch-orchestrator --test native_transport"},{"key":"integration:persistence:tests/persistence.rs","rerun":"-p codeswitch-orchestrator --test persistence"},{"key":"integration:plans:tests/plans.rs","rerun":"-p codeswitch-orchestrator --test plans"},{"key":"integration:project_diff_desktop:tests/project_diff_desktop.rs","rerun":"-p codeswitch-orchestrator --test project_diff_desktop"},{"key":"integration:qualification_canary_contract:tests/qualification_canary_contract.rs","rerun":"-p codeswitch-orchestrator --test qualification_canary_contract"},{"key":"integration:qualification_fixture_contract:tests/qualification_fixture_contract.rs","rerun":"-p codeswitch-orchestrator --test qualification_fixture_contract"},{"key":"integration:supervisor_context_delivery:tests/supervisor_context_delivery.rs","rerun":"-p codeswitch-orchestrator --test supervisor_context_delivery"},{"key":"integration:supervisor_execution:tests/supervisor_execution.rs","rerun":"-p codeswitch-orchestrator --test supervisor_execution"},{"key":"integration:workspace_observation:tests/workspace_observation.rs","rerun":"-p codeswitch-orchestrator --test workspace_observation"},{"key":"integration:workspace_storage:tests/workspace_storage.rs","rerun":"-p codeswitch-orchestrator --test workspace_storage"},{"key":"unit:codeswitch_providers:src/lib.rs","rerun":"-p codeswitch-providers --lib"},{"key":"integration:codex_named_permissions:tests/codex_named_permissions.rs","rerun":"-p codeswitch-providers --test codex_named_permissions"},{"key":"integration:codex_supervisor_reads:tests/codex_supervisor_reads.rs","rerun":"-p codeswitch-providers --test codex_supervisor_reads"},{"key":"integration:codex_worker_context_reads:tests/codex_worker_context_reads.rs","rerun":"-p codeswitch-providers --test codex_worker_context_reads"},{"key":"integration:session_input_answers:tests/session_input_answers.rs","rerun":"-p codeswitch-providers --test session_input_answers"},{"key":"integration:session_questions:tests/session_questions.rs","rerun":"-p codeswitch-providers --test session_questions"},{"key":"integration:sessions:tests/sessions.rs","rerun":"-p codeswitch-providers --test sessions"},{"key":"unit:codeswitch_runner:src/lib.rs","rerun":"-p codeswitch-runner --lib"},{"key":"unit:codeswitch_runner:src/main.rs","rerun":"-p codeswitch-runner --bin codeswitch-runner"},{"key":"integration:anchored:tests/anchored.rs","rerun":"-p codeswitch-runner --test anchored"},{"key":"integration:client:tests/client.rs","rerun":"-p codeswitch-runner --test client"},{"key":"integration:duplex:tests/duplex.rs","rerun":"-p codeswitch-runner --test duplex"},{"key":"integration:egress_canary:tests/egress_canary.rs","rerun":"-p codeswitch-runner --test egress_canary"},{"key":"integration:egress_canary_v2:tests/egress_canary_v2.rs","rerun":"-p codeswitch-runner --test egress_canary_v2"},{"key":"integration:qualification_canary:tests/qualification_canary.rs","rerun":"-p codeswitch-runner --test qualification_canary"},{"key":"integration:qualification_experiment_protocol:tests/qualification_experiment_protocol.rs","rerun":"-p codeswitch-runner --test qualification_experiment_protocol"},{"key":"integration:runtime_probe_protocol:tests/runtime_probe_protocol.rs","rerun":"-p codeswitch-runner --test runtime_probe_protocol"},{"key":"integration:startup_canary:tests/startup_canary.rs","rerun":"-p codeswitch-runner --test startup_canary"},{"key":"integration:watchdog:tests/watchdog.rs","rerun":"-p codeswitch-runner --test watchdog"},{"key":"unit:codeswitch_storage:src/lib.rs","rerun":"-p codeswitch-storage --lib"},{"key":"unit:codeswitch_workspace:src/lib.rs","rerun":"-p codeswitch-workspace --lib"},{"key":"doc:codeswitch_desktop","rerun":"-p codeswitch-desktop --doc"},{"key":"doc:codeswitch_orchestrator","rerun":"-p codeswitch-orchestrator --doc"},{"key":"doc:codeswitch_providers","rerun":"-p codeswitch-providers --doc"},{"key":"doc:codeswitch_runner","rerun":"-p codeswitch-runner --doc"},{"key":"doc:codeswitch_storage","rerun":"-p codeswitch-storage --doc"},{"key":"doc:codeswitch_workspace","rerun":"-p codeswitch-workspace --doc"}];
const prelude = { bytes: 1314, sha256: '2d83312489d2afab34324bbf658c091133792cd2c1b43aa6473d5c8334cf966a' };
const unitStart = /^test ([A-Za-z0-9_:]+) \.\.\. (.*)$/;
const docStart = /^test ((?:crates|apps)\/[A-Za-z0-9_./-]+\.rs - [^\r\n]+ \(line [1-9][0-9]*\)(?: - compile fail)?) \.\.\. (.*)$/;
const terminal = /^(ok|FAILED|ignored)(?:, ([^\r\n]+))?$/;
const summaryPattern = /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/;
const boolean = '(?:true|false)', number = '[0-9]+';
const diagnosticPatterns = [
  /^inventory ReadBudget bytes refused: prior_bytes=\d+ requested_bytes=\d+ byte_limit=\d+$/,
  /^inventory ReadBudget expired: bytes=\d+ byte_limit_reached=(?:true|false) deadline_overrun=\d+(?:\.\d+)?(?:ns|µs|ms|s)$/u,
  /^project selection (?:receipt|namespace) budget refused: bytes=\d+ byte_limit_exceeded=(?:true|false) elapsed_micros=\d+$/,
  /^project selection final live check refused: stopped_now=(?:true|false) deadline_elapsed_now=(?:true|false)$/,
  /^project selection fixture failed: stage=(?:prepare|commit)$/,
  /^project selection fixture failed: stage=advance target_phase=(?:true|false) originals=\d+ physical_rows=\d+ complete=(?:true|false) interrupted=(?:true|false) deadline_elapsed=(?:true|false)$/,
  /^project capacity fixture failed: zero_based_ordinal=\d+$/,
  /^project selection storage failure: site=[A-Za-z0-9_./-]+\.rs:\d+ variant=[A-Za-z][A-Za-z0-9]*$/,
  /^project selection database code: (?:None|Some\([A-Za-z][A-Za-z0-9]*\))$/,
  /^project selection I\/O code: kind=[A-Za-z][A-Za-z0-9]* os=(?:None|Some\(-?\d+\))$/,
  new RegExp(`^admission profile rejection: stage=1 clock_compared=${boolean} compared_now_ms=${number} expires_at_ms=${number} nil_id=${boolean} revoked=${boolean} invalid_hash=${boolean} expired=${boolean} nil_evidence=${boolean} duplicate_id=${boolean}$`),
  new RegExp(`^admission profile rejection: stage=2 clock_compared=${boolean} compared_now_ms=${number} expires_at_ms=${number} revoked=${boolean} expired=${boolean} connection_mismatch=${boolean} role_mismatch=${boolean}$`),
  new RegExp(`^supervisor fixture failure: stage=[123] started_at_ms=${number} observed_at_ms=${number} fixture_elapsed_ms=${number} stage_elapsed_ms=${number}$`),
  new RegExp(`^native initialization timeout: phase=[0-3] checkpoint=[123] elapsed_us=${number} iterations=${number} write_calls=${number} control_sent=${number} frame_written=${number} written=${boolean} response=${boolean} poll_total_us=${number} poll_max_us=${number} hook_total_us=${number} hook_max_us=${number} guard_total_us=${number} guard_max_us=${number}$`),
];

const diagnostic = line => diagnosticPatterns.some(pattern => pattern.test(line));
// These two inherited Git messages belong only to this original172 pending test.
// They are not added to the general diagnostic grammar.
const gitFixtureOutput = Object.freeze({
  target: 'unit:codeswitch_workspace:src/lib.rs',
  test: 'agent_copy::tests::packed_linked_worktree_capture_and_existing_destination_are_safe',
  first: 'Preparing worktree (detached HEAD 9589138)',
  second: 'HEAD is now at 9589138 baseline',
});
function accountCapturedTarget(bytes, selected, isDoc, targetKey) {
  const lines = new TextDecoder('utf-8', { fatal: true }).decode(bytes).split(/\r?\n/);
  const startPattern = isDoc ? docStart : unitStart;
  const issues = [], observations = [], diagnostics = [], seen = new Set();
  const expected = new Set(selected);
  const announcements = lines.flatMap((line, index) => /^running (\d+) tests?$/.test(line) ? [{ line: index + 1, count: +line.match(/\d+/)[0] }] : []);
  const summaries = lines.flatMap((line, index) => { const m = line.match(summaryPattern); return m ? [{ line: index + 1, outcome: m[1], passed: +m[2], failed: +m[3], ignored: +m[4], measured: +m[5], filtered: +m[6], duration: m[7] }] : []; });
  if (expected.size !== selected.length) issues.push('Expected membership is duplicated.');
  if (announcements.length !== 1 || announcements[0]?.count !== selected.length) issues.push('Missing or inconsistent announcement.');
  if (summaries.length !== 1) issues.push('Missing or duplicate final summary.');
  let pending = null, footer = false;
  const finish = (match, line) => {
    if (match[2] && match[1] !== 'ignored') issues.push(`Unexpected status suffix at line ${line}.`);
    observations.push({ name: pending.name, status: match[1], ...(match[2] ? { ignoredReason: match[2] } : {}), startLine: pending.startLine, statusLine: line, diagnosticLines: pending.diagnosticLines });
    pending = null;
  };
  const begin = announcements[0]?.line ?? lines.length;
  const end = summaries[0] ? summaries[0].line - 1 : lines.length;
  if (lines.slice(0, Math.max(0, begin - 1)).some(line => line !== '')) issues.push('Unknown output before target announcement.');
  if ([...lines.slice(0, Math.max(0, begin - 1)), ...lines.slice(end + 1)]
    .some(line => /^test (?!result:)/.test(line) || terminal.test(line))) issues.push('Test outcome token outside the single announced target.');
  for (let at = begin; at < end; at++) {
    const line = lines[at], number = at + 1;
    const start = line.match(startPattern);
    if (start) {
      if (footer || pending) issues.push(`New test before the previous terminal status or after footer at line ${number}.`);
      if (!expected.has(start[1]) || seen.has(start[1])) issues.push(`Unexpected or duplicate test name at line ${number}.`);
      seen.add(start[1]); pending = { name: start[1], startLine: number, diagnosticLines: [] };
      const status = start[2].match(terminal);
      if (status) finish(status, number);
      else if (targetKey === gitFixtureOutput.target && start[1] === gitFixtureOutput.test && start[2] === gitFixtureOutput.first) {
        pending.gitOutputStage = 1;
        pending.diagnosticLines.push(number);
        diagnostics.push({ line: number, embeddedAfterTestStart: true, text: start[2], source: 'exact-original172-git-fixture' });
      }
      else if (diagnostic(start[2])) { pending.diagnosticLines.push(number); diagnostics.push({ line: number, embeddedAfterTestStart: true, text: start[2] }); }
      else issues.push(`Unrecognized test-start suffix at line ${number}.`);
    } else if (pending) {
      const status = line.match(terminal);
      if (pending.gitOutputStage === 1) {
        if (line === gitFixtureOutput.second) {
          pending.gitOutputStage = 2;
          pending.diagnosticLines.push(number);
          diagnostics.push({ line: number, embeddedAfterTestStart: false, text: line, source: 'exact-original172-git-fixture' });
        } else issues.push(`Missing or reordered exact Git continuation at line ${number}.`);
      } else if (pending.gitOutputStage === 2) {
        if (status && pending.diagnosticLines.length) finish(status, number);
        else issues.push(`Missing explicit status immediately after exact Git continuation at line ${number}.`);
      } else if (status && pending.diagnosticLines.length) finish(status, number);
      else if (diagnostic(line)) { pending.diagnosticLines.push(number); diagnostics.push({ line: number, embeddedAfterTestStart: false, text: line }); }
      else issues.push(`Unrecognized or ambiguous pending-test output at line ${number}.`);
    } else if (observations.length === selected.length && line === 'failures:') {
      if (!observations.some(row => row.status === 'FAILED')) issues.push(`Failure footer without an explicit failed outcome at line ${number}.`);
      footer = true; // Failed-test captured diagnostics are retained, never parsed as statuses.
    } else if (footer) {
      if (line.startsWith('running ') || line.startsWith('test ') || line.match(terminal)) issues.push(`Ambiguous harness token in failure footer at line ${number}.`);
    } else if (diagnostic(line)) {
      diagnostics.push({ line: number, embeddedAfterTestStart: false, unattributed: true, text: line });
    } else if (line !== '') issues.push(`Unexpected output outside a test at line ${number}.`);
  }
  if (pending) issues.push(`Missing terminal status for ${pending.name}.`);
  if (observations.length !== selected.length || seen.size !== expected.size || [...expected].some(name => !seen.has(name))) issues.push('Incomplete exact individual membership.');
  const counts = { passed: observations.filter(x => x.status === 'ok').length, failed: observations.filter(x => x.status === 'FAILED').length, ignored: observations.filter(x => x.status === 'ignored').length };
  const summary = summaries[0];
  if (summary && (summary.line <= begin || !['passed', 'failed', 'ignored'].every(key => counts[key] === summary[key]) || summary.measured !== 0 || summary.filtered !== 0 || (summary.outcome === 'ok') !== (counts.failed === 0))) issues.push('Summary does not match explicit individual outcomes.');
  return { accountingComplete: issues.length === 0, selected: selected.length, counts, observations, diagnostics, announcements, summaries, issues };
}


const cache = new Map();
const read = path => { const bytes = fs.readFileSync(resolve(root, path)); cache.set(path, { bytes: bytes.length, sha256: digest(bytes) }); return bytes; };
const json = path => JSON.parse(read(path));
const pinned = (path, sha) => { const bytes = read(path); assert(digest(bytes) === sha, `Changed pinned source: ${path}`); return bytes; };
function targetHeader(line) {
  let m = /^     Running (unittests )?(\S+) \(\/Users\/suryasriramduvvuri\/Library\/Caches\/CodeSwitchOS\/cargo-targets\/bb476ba44205babd5604df5f\/debug\/deps\/([^/]+)-[a-f0-9]+\)$/.exec(line);
  if (m) return { key: `${m[1] ? 'unit' : 'integration'}:${m[3]}:${m[2]}`, isDoc: false, raw: line };
  m = /^   Doc-tests ([A-Za-z0-9_]+)$/.exec(line);
  return m ? { key: `doc:${m[1]}`, isDoc: true, raw: line } : null;
}
function parseBlock(block) {
  const lines = block.lines, starts = block.isDoc ? docStart : unitStart;
  const selected = lines.flatMap(line => { const m = starts.exec(line); return m ? [m[1]] : []; });
  const accounting = accountCapturedTarget(Buffer.from(lines.join('\n')), selected, block.isDoc, block.key);
  const summaries = lines.flatMap((line, i) => summaryPattern.test(line) ? [i] : []);
  const end = summaries[0] ?? lines.length;
  const markers = lines.slice(0, end).flatMap((line, i) => line === 'failures:' ? [i] : []);
  const failed = accounting.observations.filter(row => row.status === 'FAILED').map(row => row.name).sort();
  const headers = lines.slice(0, end).flatMap(line => { const m = /^---- (.+) stdout ----$/.exec(line); return m ? [m[1]] : []; }).sort();
  if (failed.length) {
    const names = markers.length === 2 ? lines.slice(markers[1] + 1, end).filter(line => line.trim()).map(line => line.trim()).sort() : [];
    if (markers.length !== 2 || !equal(headers, failed) || !equal(names, failed)) accounting.issues.push('Failure captured blocks/final name footer differ from explicit FAILED outcomes.');
  } else if (markers.length || headers.length) accounting.issues.push('Failure footer without explicit failures.');
  accounting.accountingComplete = accounting.issues.length === 0;
  return { ...block, lines: undefined, selected, accounting, after: end < lines.length ? lines.slice(end + 1) : [] };
}
const report = { kind: 'native172 stateless final workspace accounting', status: 'incomplete', accountingComplete: false, qualificationAccepted: false, ownerSettlementVerified: false, targets: [], issues: [], limits: ['Non-native suite interpretation and actual outer/process settlement remain lead-owned.', 'Complete failed native accounting never accepts the candidate. Ignored cases remain unqualified.', 'No fresh --list is run: every target requires zero filters, unique explicit names and matching announcement/summary/footer. The50-target catalogue is retained157 with unchanged Cargo manifest and direct test-entrypoint paths in accepted171.'] };
try {
  assert(process.argv.length === 2, 'No options: this verifier is bound to original172 only.');
  // Read final original records FIRST. A live run with missing final artifacts cannot reach its log.
  const result = json(`${directory}/result.json`), checks = json(`${directory}/checks.json`);
  const before = json(`${directory}/source-before.json`), after = json(`${directory}/source-after.json`);
  const outer = json('target/completion172/outer-result.json'), command = JSON.parse(pinned(`${directory}/native.result.json`, '5c645bf73a3d187c2a35bb71d33bd05aaa1ae5970f4b128b4e2d896cf81faf25'));
  pinned('target/completion172/launch.mjs', 'ba6ec71c77dec0baa78eb2691d190172ec344e59719ad36c055a956cf5def522');
  pinned('scripts/qualification-run.mjs', '767116623839dae2ef20f4f1508e1ce3102e1092a302d3e23cd5eda53d26489d');
  pinned('scripts/release-evidence.mjs', 'b5b2372b0c3069a37cf2dc02000176903f66f90557f2fe1b4b3483dcd1c3c959');
  const accepted = JSON.parse(pinned('docs/verification/product-completion-20261008/integrated-native-attempt171/source-after.json', '4c01c3578821fc16d67fda9381332db6ffcb44a4e1025b935f6f574b2f2c86f7'));
  validateSnapshot(before); validateSnapshot(after); validateSnapshot(accepted); unchanged(before, after); unchanged(accepted, before);
  assert(result.schema === 1 && ['passed', 'failed'].includes(result.status) && result.sourceStable === true && typeof result.finishedAt === 'string' && result.checksPath === `${directory}/checks.json`, 'Original final result/source is unavailable.');
  assert(equal(outer.result, result), 'Original final wrapper does not bind the same final result.');
  assert(checks.filter(row => row.name === 'native').length === 1 && equal(checks.find(row => row.name === 'native'), command), 'Final checks do not bind the original native command.');
  const integrity = checks.find(row => row.name === 'Source identity remained unchanged');
  assert(integrity?.status === 'passed' && ['source-before.json', 'source-after.json'].every(name => integrity.evidence.some(e => e.path === `${directory}/${name}` && e.sha256 === cache.get(e.path)?.sha256)), 'Final source evidence digest differs.');
  assert(equal(command.command, expectedCommand) && [0, 101].includes(command.exitCode) && command.signal === null && command.interrupted === false && !command.spawnError && !command.processOutcomeUnknown && typeof command.finishedAt === 'string', 'Original native terminal outcome is missing, unknown, interrupted or wrong command.');
  pinned('crates/workspace/src/agent_copy.rs', '6cbf7aa0a5ce1361a74c69db0f366201a39e853788e507a5d5d345799fb32a35');
  const bytes = pinned(`${directory}/native.log`, 'e5d2742593a4d26ad106570d8fbbba5adcd601fe70edbed8b17ba68007e4c476');
  assert(command.evidence.length === 1 && command.evidence[0].path === `${directory}/native.log` && command.evidence[0].sha256 === digest(bytes), 'Native log digest differs from original terminal record.');
  assert(bytes.length > prelude.bytes && digest(bytes.subarray(0, prelude.bytes)) === prelude.sha256, 'Known original build prelude differs.');
  const lines = new TextDecoder('utf-8', { fatal: true }).decode(bytes.subarray(prelude.bytes)).split(/\r?\n/);
  const blocks = []; let current;
  for (const [index, line] of lines.entries()) {
    const header = targetHeader(line);
    if (header) { current = { ...header, startLine: index + 1, lines: [] }; blocks.push(current); }
    else { assert(current, 'Output before the first known target.'); current.lines.push(line); }
  }
  const keys = blocks.map(b => b.key);
  if (!equal(keys, expectedTargets.map(t => t.key))) report.issues.push('Target catalogue is missing, duplicated, reordered or unknown.');
  const aggregate = { summaries: 0, passed: 0, failed: 0, ignored: 0, failedSummaries: 0 };
  const reruns = [], finalNames = []; let finalCount = null;
  for (const block of blocks) {
    const parsed = parseBlock(block), expected = expectedTargets.find(t => t.key === block.key);
    const a = parsed.accounting;
    if (a.summaries.length === 1) { aggregate.summaries++; if (a.summaries[0].outcome === 'FAILED') aggregate.failedSummaries++; }
    for (const key of ['passed', 'failed', 'ignored']) aggregate[key] += a.counts[key];
    let rerunCount = 0;
    for (const line of parsed.after) {
      if (!line) continue;
      let m = /^error: (?:test|doctest) failed, to rerun pass `([^`]+)`$/.exec(line);
      if (m) { if (m[1] !== expected?.rerun || a.counts.failed === 0) a.issues.push('Unexpected per-target Cargo failure identity.'); reruns.push(m[1]); rerunCount++; continue; }
      m = /^error: (\d+) targets? failed:$/.exec(line);
      if (m && block === blocks.at(-1) && finalCount === null) { finalCount = Number(m[1]); continue; }
      m = /^    `([^`]+)`$/.exec(line);
      if (m && finalCount !== null && block === blocks.at(-1)) { finalNames.push(m[1]); continue; }
      a.issues.push(`Unrecognized post-target output: ${line}`);
    }
    if (rerunCount !== Number(a.counts.failed > 0)) a.issues.push('Missing or duplicate per-target Cargo failure trailer.');
    a.accountingComplete = a.issues.length === 0;
    const announced = a.announcements.length === 1 && Number.isSafeInteger(a.announcements[0].count) ? a.announcements[0].count : null;
    report.targets.push({ key: block.key, header: block.raw, startLineAfterPrelude: block.startLine, status: a.accountingComplete ? a.counts.failed ? 'failed' : 'passed' : 'incomplete', counts: { ...a.counts, incomplete: announced === null ? null : Math.max(0, announced - a.observations.length) }, observations: a.observations, diagnostics: a.diagnostics, summary: a.summaries, issues: a.issues });
  }
  const failedTargets = report.targets.filter(t => t.counts.failed > 0).map(t => expectedTargets.find(e => e.key === t.key)?.rerun).sort();
  if (!equal([...reruns].sort(), failedTargets) || (failedTargets.length ? finalCount !== failedTargets.length || !equal([...finalNames].sort(), failedTargets) : finalCount !== null || finalNames.length)) report.issues.push('Final Cargo failed-target list differs from explicit target failures.');
  if (command.exitCode !== (aggregate.failed ? 101 : 0) || command.status !== (aggregate.failed ? 'failed' : 'passed')) report.issues.push('Native command exit/status differs from explicit outcomes.');
  const nativeResults = { ...aggregate, valid: aggregate.summaries > 0 && aggregate.passed > 0 && aggregate.failed === 0 && aggregate.failedSummaries === 0 };
  if (!equal(command.nativeResults, nativeResults)) report.issues.push('Original aggregate disagrees with independently explicit outcomes.');
  const membershipKnown = expectedTargets.every(t => keys.includes(t.key)) && report.targets.every(t => t.counts.incomplete !== null);
  report.counts = { passed: aggregate.passed, failed: aggregate.failed, ignored: aggregate.ignored, incomplete: membershipKnown ? report.targets.reduce((n, t) => n + t.counts.incomplete, 0) : null };
  report.targetCounts = { passed: report.targets.filter(t => t.status === 'passed').length, failed: report.targets.filter(t => t.status === 'failed').length, incomplete: report.targets.filter(t => t.status === 'incomplete').length + expectedTargets.filter(t => !keys.includes(t.key)).length };
  report.command = { exitCode: command.exitCode, signal: command.signal, status: command.status, logBytes: bytes.length, logSha256: digest(bytes) };
  report.source = { sha256: before.sha256, identitySha256: before.identitySha256, entries: before.inputs.length, unchanged: true };
  report.originalQualificationStatus = result.status;
  for (const [path, meta] of cache) assert(digest(fs.readFileSync(resolve(root, path))) === meta.sha256, `Evidence changed during accounting: ${path}`);
  report.accountingComplete = report.issues.length === 0 && report.targets.length === expectedTargets.length && report.targets.every(t => t.status !== 'incomplete');
  report.status = report.accountingComplete ? aggregate.failed ? 'complete-failed' : 'complete-passed' : 'incomplete';
} catch (error) { report.issues.push(String(error.message ?? error)); }
report.inputs = Object.fromEntries(cache);
process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
process.exitCode = report.accountingComplete ? 0 : 1;
