// Offline accounting only. Never imports, starts, stops or changes native work.
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { fileURLToPath } from 'node:url';

// Exact line grammars for the twelve reviewed failure-only source formats.
// Unknown output is not discarded or treated as a test outcome.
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
];
const diagnostic = line => diagnosticPatterns.some(pattern => pattern.test(line));
const terminal = /^(ok|FAILED|ignored)(?:, ([^\r\n]+))?$/;
const summaryPattern = /^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed; (\d+) ignored; (\d+) measured; (\d+) filtered out; finished in ([^\r\n]+)$/;
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const equal = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export function accountCapturedTarget(bytes, selected) {
  const lines = bytes.toString('utf8').split('\n').map(line => line.endsWith('\r') ? line.slice(0, -1) : line);
  const issues = [], observations = [], diagnostics = [], seen = new Set();
  const expected = new Set(selected);
  const announcements = lines.flatMap((line, index) => /^running (\d+) tests$/.test(line) ? [{ line: index + 1, count: +line.match(/\d+/)[0] }] : []);
  const summaries = lines.flatMap((line, index) => { const m = line.match(summaryPattern); return m ? [{ line: index + 1, outcome: m[1], passed: +m[2], failed: +m[3], ignored: +m[4], measured: +m[5], filtered: +m[6], duration: m[7] }] : []; });
  if (!selected.length || expected.size !== selected.length) issues.push('Expected membership is empty or duplicated.');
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
  if ([...lines.slice(0, Math.max(0, begin - 1)), ...lines.slice(end + 1)]
    .some(line => /^test [A-Za-z0-9_:]+ \.\.\. /.test(line) || terminal.test(line))) issues.push('Test outcome token outside the single announced target.');
  for (let at = begin; at < end; at++) {
    const line = lines[at], number = at + 1;
    const start = line.match(/^test ([A-Za-z0-9_:]+) \.\.\. (.*)$/);
    if (start) {
      if (footer || pending) issues.push(`New test before the previous terminal status or after footer at line ${number}.`);
      if (!expected.has(start[1]) || seen.has(start[1])) issues.push(`Unexpected or duplicate test name at line ${number}.`);
      seen.add(start[1]); pending = { name: start[1], startLine: number, diagnosticLines: [] };
      const status = start[2].match(terminal);
      if (status) finish(status, number);
      else if (diagnostic(start[2])) { pending.diagnosticLines.push(number); diagnostics.push({ line: number, embeddedAfterTestStart: true, text: start[2] }); }
      else issues.push(`Unrecognized test-start suffix at line ${number}.`);
    } else if (pending) {
      const status = line.match(terminal);
      if (status && pending.diagnosticLines.length) finish(status, number);
      else if (diagnostic(line)) { pending.diagnosticLines.push(number); diagnostics.push({ line: number, embeddedAfterTestStart: false, text: line }); }
      else issues.push(`Unrecognized or ambiguous pending-test output at line ${number}.`);
    } else if (observations.length === selected.length && line === 'failures:') {
      if (!observations.some(row => row.status === 'FAILED')) issues.push(`Failure footer without an explicit failed outcome at line ${number}.`);
      footer = true; // Failed-test captured diagnostics are retained, never parsed as statuses.
    } else if (footer) {
      if (line.startsWith('running ') || line.match(terminal)) issues.push(`Ambiguous harness token in failure footer at line ${number}.`);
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

// Reads only completed original artifacts. Output is a separate JSON report on
// stdout; original runner results are never overwritten or reclassified.
export function auditCompletedDirectory(directory) {
  const read = name => fs.readFileSync(`${directory}/${name}`);
  const parse = name => JSON.parse(read(name));
  const result = parse('result.json'), list = parse('list.result.json'), command = parse('orchestrator.result.json');
  const log = read('orchestrator.log'), listLog = read('list.log'), selected = parse('selected-tests.json');
  const accounting = accountCapturedTarget(log, selected), issues = [];
  const known = row => Number.isInteger(row.exitCode) && row.exitCode >= 0 && !row.signal && !row.interrupted && !row.spawnError && !row.processOutcomeUnknown;
  const base = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-orchestrator', '--lib', '--offline', '--locked'];
  if (!equal(list.command, [...base, '--', '--list']) || !equal(command.command, [...base, '--', '--test-threads=1'])) issues.push('Original commands differ.');
  if (!known(list) || list.exitCode !== 0 || !known(command)) issues.push('Actual command completion is missing or uncertain.');
  if (list.logBytes !== listLog.length || list.logSha256 !== digest(listLog) || command.logBytes !== log.length || command.logSha256 !== digest(log)) issues.push('Original log length/digest differs.');
  const listed = [...listLog.toString('utf8').matchAll(/^([^\r\n]+): test$/gm)].map(m => m[1]);
  const listCounts = [...listLog.toString('utf8').matchAll(/^(\d+) tests, (\d+) benchmarks$/gm)];
  if (!equal(listed, selected) || listCounts.length !== 1 || +listCounts[0][1] !== selected.length || +listCounts[0][2] !== 0 || selected.length !== 2467) issues.push('Retained fresh enumeration differs from the original exact target.');
  if (!equal(result.outcomes, [list, command]) || result.interrupted !== false || result.sourceStable !== true) issues.push('Original final command/source result is incomplete.');
  const expectedRefusal = result.status === 'failed-or-incomplete' && result.fatalError === 'Missing, duplicate or unexpected test outcomes.' && result.completeSelection === false;
  const originalPass = result.status === 'passed' && !result.fatalError && result.completeSelection === true;
  if (!expectedRefusal && !originalPass) issues.push('Original runner has a different failure; no accounting-only recovery allowed.');
  const before = parse('source-before.json'), after = parse('source-after.json');
  if (before.sha256 !== '2c18d180818ccf1bb9f3f4c5d4ee1266b05e386b4d2530976617c795725f2d1d' || before.identitySha256 !== '47a6ecca2e5ed2fe288dc0cac4036e6faaa2813ae595b7a23eebb633621f86a7' || !['sha256', 'identitySha256', 'inputs', 'git', 'dependencies', 'toolchain'].every(key => equal(before[key], after[key]))) issues.push('Final source/provenance differs.');
  const complete = accounting.accountingComplete && issues.length === 0;
  return { kind: 'native167 independent offline outcome accounting', originalRunnerStatus: result.status, originalRunnerError: result.fatalError ?? null, originalRunnerRetained: true, accountingComplete: complete, explicitTargetPass: complete && command.exitCode === 0 && accounting.counts.failed === 0 && accounting.summaries[0]?.outcome === 'ok', originalCommandExit: command.exitCode, logBytes: log.length, logSha256: digest(log), accounting, issues, qualificationAccepted: false, limitation: 'Independent accounting only. Lead must verify actual outer exit, retained runner refusal, source/log identities and separate native-owner settlement. No missing/ambiguous status is inferred; no native work is started or retried.' };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.length !== 3) throw Error('Use interleaved-accounting.mjs <completed-original-evidence-directory>.');
  const report = auditCompletedDirectory(process.argv[2]);
  process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
  process.exitCode = report.accountingComplete ? 0 : 1;
}
