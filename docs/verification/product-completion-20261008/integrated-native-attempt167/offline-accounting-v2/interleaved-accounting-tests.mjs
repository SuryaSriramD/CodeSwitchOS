import assert from 'node:assert/strict';
import fs from 'node:fs';
import { createHash } from 'node:crypto';
import { accountCapturedTarget, auditCompletedDirectory } from './interleaved-accounting-v2.mjs';

const results = [];
function check(name, fn) { fn(); results.push({ name, passed: true }); }
const names = ['case_a', 'case_b'];
const diagnostic = 'inventory ReadBudget bytes refused: prior_bytes=32154307 requested_bytes=4464076 byte_limit=33554432';
const summary = (passed = 2, failed = 0, ignored = 0, measured = 0, filtered = 0) => `test result: ${failed ? 'FAILED' : 'ok'}. ${passed} passed; ${failed} failed; ${ignored} ignored; ${measured} measured; ${filtered} filtered out; finished in 0.01s`;
const plain = `running 2 tests\ntest case_a ... ok\ntest case_b ... ok\n\n${summary()}\n`;
const parse = (text, selected = names) => accountCapturedTarget(Buffer.from(text), selected);
const refuse = text => assert.equal(parse(text).accountingComplete, false);
check('Plain explicit target outcomes', () => assert.equal(parse(plain).accountingComplete, true));
check('257 diagnostic rows followed by explicit terminal status', () => {
  const text = `running 2 tests\ntest case_a ... ${diagnostic}\n${(diagnostic + '\n').repeat(256)}ok\ntest case_b ... ok\n${summary()}\n`;
  const result = parse(text); assert.equal(result.accountingComplete, true); assert.equal(result.diagnostics.length, 257); assert.equal(result.observations[0].diagnosticLines.length, 257);
});
check('Explicit failure remains a failure with captured footer', () => {
  const result = parse(`running 2 tests\ntest case_a ... ${diagnostic}\nFAILED\ntest case_b ... ok\n\nfailures:\n---- case_a stdout ----\ncaptured panic\n\nfailures:\n    case_a\n${summary(1, 1)}\n`);
  assert.equal(result.accountingComplete, true); assert.equal(result.counts.failed, 1);
});
check('Existing ignored reason remains distinct', () => {
  const result = parse(`running 2 tests\ntest case_a ... ok\ntest case_b ... ignored, Existing private child entry\n${summary(1, 0, 1)}\n`);
  assert.equal(result.accountingComplete, true); assert.equal(result.observations[1].ignoredReason, 'Existing private child entry');
});
const invalid = [
  ['Unknown diagnostic', plain.replace('case_a ... ok', 'case_a ... unknown output\nok')],
  ['Diagnostic containing status word is not a status', plain.replace('case_a ... ok', `case_a ... ${diagnostic} ok\nok`)],
  ['Missing status before next named test', plain.replace('case_a ... ok', `case_a ... ${diagnostic}`)],
  ['Missing final pending status', plain.replace('case_b ... ok', `case_b ... ${diagnostic}`)],
  ['Duplicate standalone terminal status', plain.replace('case_a ... ok', `case_a ... ${diagnostic}\nok\nok`)],
  ['Duplicate test name', plain.replace('case_b', 'case_a')],
  ['Unexpected test name', plain.replace('case_b', 'foreign_case')],
  ['Missing expected member', plain.replace('test case_b ... ok\n', '')],
  ['Duplicate announcement', 'running 2 tests\n' + plain],
  ['Duplicate summary', plain + summary() + '\n'],
  ['Wrong announced count', plain.replace('running 2 tests', 'running 1 tests')],
  ['Wrong summary count', plain.replace(summary(), summary(1))],
  ['Measured outcome is not accepted', plain.replace(summary(), summary(2, 0, 0, 1))],
  ['Filtered target is not accepted', plain.replace(summary(), summary(2, 0, 0, 0, 1))],
  ['Failure footer without explicit failed outcome', plain.replace(summary(), `failures:\nunexpected failure text\n${summary()}`)],
  ['Outcome before target announcement', 'ok\n' + plain],
  ['Outcome after target summary', plain + 'ok\n'],
  ['Named outcome after target summary', plain + 'test extra_case ... ok\n'],
  ['Failure status conflicts with passing summary', plain.replace('case_a ... ok', 'case_a ... FAILED')],
  ['Unknown output between completed cases', plain.replace('test case_b', 'arbitrary raw output\ntest case_b')],
  ['Suffix on non-ignored status', plain.replace('case_a ... ok', 'case_a ... ok, unexpected')],
];
for (const [name, text] of invalid) check(name, () => refuse(text));
check('Empty expected list refuses', () => assert.equal(parse(plain, []).accountingComplete, false));
check('Duplicate expected names refuse', () => assert.equal(parse(plain, ['case_a', 'case_a']).accountingComplete, false));
for (const line of [
  'inventory ReadBudget expired: bytes=123 byte_limit_reached=false deadline_overrun=1.2µs',
  'project selection receipt budget refused: bytes=5 byte_limit_exceeded=true elapsed_micros=6',
  'project selection namespace budget refused: bytes=5 byte_limit_exceeded=false elapsed_micros=6',
  'project selection final live check refused: stopped_now=true deadline_elapsed_now=false',
  'project selection fixture failed: stage=prepare',
  'project selection fixture failed: stage=commit',
  'project selection fixture failed: stage=advance target_phase=true originals=1 physical_rows=2 complete=false interrupted=false deadline_elapsed=true',
  'project capacity fixture failed: zero_based_ordinal=3',
  'project selection storage failure: site=crates/orchestrator/src/projects.rs:1 variant=InvalidInput',
  'project selection database code: Some(DatabaseBusy)',
  'project selection I/O code: kind=Other os=Some(-1)',
]) check(`Source diagnostic grammar: ${line}`, () => assert.equal(parse(plain.replace('case_a ... ok', `case_a ... ${line}\nok`)).accountingComplete, true));

// Fully synthetic strings only. No directory or original evidence is read or
// written: the pure audit reader receives this closed, in-memory fixture map.
const hash = bytes => createHash('sha256').update(bytes).digest('hex');
const allNames = Array.from({ length: 2467 }, (_, i) => `case_${i}`);
const base = ['node', 'scripts/native.mjs', 'cargo', 'test', '-p', 'codeswitch-orchestrator', '--lib', '--offline', '--locked'];
function fixture() {
  const log = Buffer.from(`running 2467 tests\n${allNames.map((name, i) => `test ${name} ... ${i === 0 ? diagnostic + '\nok' : 'ok'}`).join('\n')}\n${summary(2467)}\n`);
  const listLog = Buffer.from(`${allNames.map(name => `${name}: test`).join('\n')}\n2467 tests, 0 benchmarks\n`);
  const row = (name, command, bytes) => ({ name, command, exitCode: 0, signal: null, interrupted: false, logBytes: bytes.length, logSha256: hash(bytes) });
  const list = row('list', [...base, '--', '--list'], listLog), command = row('orchestrator', [...base, '--', '--test-threads=1'], log);
  const source = { sha256: '2c18d180818ccf1bb9f3f4c5d4ee1266b05e386b4d2530976617c795725f2d1d', identitySha256: '47a6ecca2e5ed2fe288dc0cac4036e6faaa2813ae595b7a23eebb633621f86a7', inputs: [], git: {}, dependencies: {}, toolchain: {} };
  return { 'orchestrator.log': log, 'list.log': listLog, 'selected-tests.json': allNames, 'list.result.json': list, 'orchestrator.result.json': command, 'source-before.json': source, 'source-after.json': structuredClone(source), 'result.json': { status: 'failed-or-incomplete', fatalError: 'Missing, duplicate or unexpected test outcomes.', completeSelection: false, interrupted: false, sourceStable: true, outcomes: [list, command] } };
}
function audit(value) {
  const original = fs.readFileSync;
  fs.readFileSync = path => {
    assert.equal(typeof path, 'string'); assert.ok(path.startsWith('/synthetic-native167/'));
    const name = path.slice('/synthetic-native167/'.length); assert.ok(Object.hasOwn(value, name), `No fixture ${name}`);
    return Buffer.isBuffer(value[name]) ? value[name] : Buffer.from(JSON.stringify(value[name]));
  };
  try { return auditCompletedDirectory('/synthetic-native167'); } finally { fs.readFileSync = original; }
}
check('Completed synthetic audit preserves original refusal separately', () => {
  const result = audit(fixture()); assert.equal(result.accountingComplete, true); assert.equal(result.explicitTargetPass, true); assert.equal(result.originalRunnerStatus, 'failed-or-incomplete'); assert.equal(result.qualificationAccepted, false);
});
for (const [name, alter] of [
  ['Missing exit', f => { f['orchestrator.result.json'].exitCode = null; }],
  ['Negative exit', f => { f['orchestrator.result.json'].exitCode = -1; }],
  ['Signaled command', f => { f['orchestrator.result.json'].signal = 'SIGTERM'; }],
  ['Interrupted command', f => { f['orchestrator.result.json'].interrupted = true; }],
  ['Unknown process outcome', f => { f['orchestrator.result.json'].processOutcomeUnknown = true; }],
  ['Different original failure', f => { f['result.json'].fatalError = 'A real different failure'; }],
  ['Source drift', f => { f['source-after.json'].sha256 = 'changed'; }],
  ['Missing source stability', f => { f['result.json'].sourceStable = false; }],
  ['Bad log digest', f => { f['orchestrator.result.json'].logSha256 = 'changed'; }],
  ['Altered command', f => { f['orchestrator.result.json'].command.push('--ignored'); }],
  ['Final outcome list mismatch', f => { f['result.json'].outcomes = []; }],
  ['Interrupted final runner', f => { f['result.json'].interrupted = true; }],
]) check(`Audit refuses: ${name}`, () => { const f = fixture(); alter(f); const result = audit(f); assert.equal(result.accountingComplete, false); assert.equal(result.explicitTargetPass, false); });
check('Nonzero actual command exit never becomes target pass', () => {
  const f = fixture(); f['orchestrator.result.json'].exitCode = 101; const result = audit(f); assert.equal(result.explicitTargetPass, false); assert.equal(result.originalCommandExit, 101);
});
check('Missing final original artifact is an error', () => { const f = fixture(); delete f['result.json']; assert.throws(() => audit(f)); });
process.stdout.write(`${JSON.stringify({ kind: 'isolated string-only offline accounting checks', passed: results.length, failed: 0, cases: results, limits: 'No native/Cargo/browser/host/process commands, live artifact reads, filesystem fixture writes or active-runner changes.' }, null, 2)}\n`);
