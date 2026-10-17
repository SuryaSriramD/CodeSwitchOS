// Read-only, bounded process metadata observation. Never signals or launches fixtures.
import { spawnSync } from 'node:child_process';
import { readFileSync, realpathSync } from 'node:fs';
const root = '/Volumes/HD-B1/HD-Projects/CodeSwitchOS';
const evidence = `${root}/docs/verification/product-completion-20261008/diagnostic-native-attempt158`;
const faultsByCase = {
  'startup-batch': ['none'], 'startup-frame': ['output-children'],
  'startup-bookkeeping': ['none'], 'startup-stop': ['none'],
  'startup-revocation': ['none'], 'startup-cleanup': ['none'],
  'startup-drift': ['account', 'config'],
};
const [caseId, ...extra] = process.argv.slice(2);
if (extra.length || !Object.hasOwn(faultsByCase, caseId)) throw Error('Supply one planned startup case ID');
const plan = JSON.parse(readFileSync(`${evidence}/plan.json`, 'utf8'));
const child = JSON.parse(readFileSync(`${evidence}/${caseId}.child.json`, 'utf8'));
if (!Number.isSafeInteger(child.pid) || child.pid <= 1 || child.createdProcessGroupId !== child.pid) throw Error('Invalid original child record');
const expectedBinary = plan.executables.binary.path;
const canonicalPython = realpathSync('/usr/bin/python3');
const observedAt = new Date().toISOString();
const ps = spawnSync('/bin/ps', ['-ww', '-axo', 'pid=,ppid=,pgid=,args='], {
  encoding: 'utf8', timeout: 5000, maxBuffer: 8 * 1024 * 1024,
  stdio: ['ignore', 'pipe', 'pipe'],
});
if (ps.error || ps.status !== 0 || ps.signal) {
  process.stdout.write(`${JSON.stringify({ caseId, observedAt, status: 'observation-failed', exitCode: ps.status, signal: ps.signal, errorCode: ps.error?.code ?? null })}\n`);
  process.exit(2);
}
const rows = [];
let malformed = 0;
for (const line of ps.stdout.split(/\r?\n/)) {
  if (!line.trim()) continue;
  const m = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(.*)$/.exec(line);
  if (!m) { malformed++; continue; }
  rows.push({ pid: Number(m[1]), ppid: Number(m[2]), pgid: Number(m[3]), args: m[4] });
}
// Reject an ambiguous parse; never emit process command text, including on failure.
if (malformed) {
  process.stdout.write(`${JSON.stringify({ caseId, observedAt, status: 'observation-incomplete', malformedRows: malformed })}\n`);
  process.exit(2);
}
const test = rows.find(r => r.pid === child.pid);
const expectedTestName = plan.cases.find(c => c.id === caseId)?.name;
const originalTestMatches = !!test && test.args.startsWith(`${expectedBinary} ${expectedTestName} --exact --nocapture --test-threads=1`);
const descendantPids = new Set(originalTestMatches ? [child.pid] : []);
let changed;
do {
  changed = false;
  for (const r of rows) if (descendantPids.has(r.ppid) && !descendantPids.has(r.pid)) { descendantPids.add(r.pid); changed = true; }
} while (changed);
const metadata = (r, role, tempRoot = null) => ({ pid: r.pid, ppid: r.ppid, pgid: r.pgid, tempRoot, role });
const fixtureCandidates = [];
let markerOnlyCandidates = 0;
for (const r of rows) {
  if (!r.args.includes('joined-local-fixture')) continue;
  if (!r.args.includes('home,fault=sys.argv[1:]') || !r.args.includes(' -u -c ')) { markerOnlyCandidates++; continue; }
  const tail = /\s(\/[^\s]+\/project)\s+(none|output-children|account|config)\s*$/.exec(r.args);
  if (!tail) { markerOnlyCandidates++; continue; }
  const interpreterMatches = r.args.startsWith(`${canonicalPython} -u -c `) || r.args.startsWith('/usr/bin/python3 -u -c ');
  const expectedFault = faultsByCase[caseId].includes(tail[2]);
  // A matching marker is correlation only. A prior or concurrent fixture must not be adopted.
  const role = `${interpreterMatches ? 'exact-interpreter' : 'interpreter-unverified'} startup protocol fixture; ${expectedFault ? 'expected' : 'other'} fault ${tail[2]}; ${descendantPids.has(r.pid) ? 'observed descendant of original test' : 'ancestry not established'}; primary/foreign role unavailable`;
  fixtureCandidates.push(metadata(r, role, tail[1].slice(0, -'/project'.length)));
}
const groupMembers = rows.filter(r => r.pgid === child.createdProcessGroupId).map(r => metadata(r, r.pid === child.pid ? 'recorded test PID' : 'recorded test group member'));
const descendants = rows.filter(r => r.pid !== child.pid && descendantPids.has(r.pid)).map(r => metadata(r, 'observed test descendant; command omitted'));
process.stdout.write(`${JSON.stringify({
  schema: 1, caseId, observedAt, status: 'observed',
  originalTest: test ? { ...metadata(test, originalTestMatches ? 'matching original test executable/name/argv' : 'recorded PID now has different or unverified argv'), matches: originalTestMatches } : null,
  groupMembers, descendants, fixtureCandidates, markerOnlyCandidates,
  limits: [
    'Single read-only process-table observation, not a stable lifetime or universal descendant-settlement proof.',
    'No signals were sent. Matching script text or a numeric PID is never cleanup authority.',
    'Separately grouped/reparented fixtures are included by source markers, but unmarked escaped processes cannot be excluded.',
    'Any marker-only candidate or interpreter mismatch prevents a clean exact-fixture absence claim until reviewed.',
    'No process argv, inherited environment, file contents, keys, or credentials are emitted.',
  ],
}, null, 2)}\n`);
