import test from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readFile } from 'node:fs/promises';
import { auditSamples, auditProvenance, optimizedArtifact, metrics } from './mixed-performance.mjs';

// Retained original debug observations exercise the same unchanged workload
// auditor. They are never relabeled as a current optimized acceptance run.
const evidence = new URL('../docs/verification/product-completion-20261006/mixed-performance-ca86eb3/fixture/', import.meta.url);
async function originalFile(name, expectedSha256) {
  const bytes = await readFile(new URL(name, evidence));
  assert.equal(createHash('sha256').update(bytes).digest('hex'), expectedSha256, 'Historical unit-fixture bytes changed');
  return bytes.toString('utf8');
}
const originalReport = JSON.parse(await originalFile('report.json', '4fdc0537df3ca02df4b603dbcf63c861b44095bfb8735dae77c079536d598ccc'));
const originalRows = (await originalFile('samples.jsonl', 'b486e294a337c66911ecabbf8566cec51edbd21a8eeff9e9dd5d94670d97eef8')).trimEnd().split('\n').map(JSON.parse);
const originalProvenance = JSON.parse(await originalFile('provenance.json', '1eb02bda4422421df493d3ae1cd34e690f6ca2c664a2f438376be50178a4acba'));
const original = () => ({ report: structuredClone(originalReport), rows: structuredClone(originalRows) });

test('auditor recomputes all 735 original rows without making a build qualification claim', () => {
  const { report, rows } = original();
  const audit = auditSamples(report, rows);
  assert.equal(audit.passed, true);
  assert.equal(audit.rows, 735);
  assert.deepEqual(audit.metrics.map(m => m.name), Object.keys(metrics));
  assert.ok(audit.limitations.some(text => text.includes('installed UI')));
});
test('missing, duplicate, erroneous, changed and reordered sample identities fail', () => {
  for (const mutate of [
    ({ rows }) => rows.pop(),
    ({ rows }) => { rows[1] = structuredClone(rows[0]); },
    ({ rows }) => { rows[0].warmup = false; },
    ({ rows }) => { rows[0].exactResultMatches = false; },
    ({ rows }) => { rows[0].error = 'lost original read'; },
    ({ rows }) => { rows[0].metric = 'invented'; },
    ({ rows }) => { [rows[5], rows[6]] = [rows[6], rows[5]]; },
    ({ rows }) => { rows[10].durationNs = NaN; },
    ({ rows }) => { rows[10].durationNs = -1; },
    ({ rows }) => { rows[10].serializedBytes++; },
    ({ report }) => { report.metrics[0].samplesNs[0]++; },
    ({ report }) => { report.metrics[0].p95Ns--; },
    ({ report }) => { report.metrics[0].thresholdNs++; },
    ({ report }) => { report.metrics[0].resultSha256 = ''; },
    ({ report }) => { report.metrics[1] = report.metrics[0]; },
  ]) { const data = original(); mutate(data); assert.throws(() => auditSamples(data.report, data.rows)); }
});
test('smaller workloads, relaxed budgets and unsupported gates never qualify', () => {
  for (const mutate of [
    r => { r.fixture.nativeActivityEvents = 9999; },
    r => { r.fixture.nativeBookkeepingRuns = 19; },
    r => { r.fixture.gitObjectIds[1] = r.fixture.gitObjectIds[0]; },
    r => { r.fixture.databaseBytes = 10 * 1024 ** 3; },
    r => { r.bounds.totalSeconds++; },
    r => { r.bounds.setupSeconds++; },
    r => { r.totalNs = 3600e9 + 1; },
    r => { r.seedNsIncludingValidation = 2700e9 + 1; },
    r => { r.measuredStateUnchanged = false; },
    r => { r.limitations.desktopSearchGateProven = true; },
    r => { r.search[0].returnedEvents--; },
    r => { r.search[0].eventIds[1] = r.search[0].eventIds[0]; },
    r => { r.search[1] = r.search[0]; },
  ]) { const { report, rows } = original(); mutate(report); assert.throws(() => auditSamples(report, rows)); }
});
test('strict threshold equality fails even when the process would exit successfully', () => {
  const { report, rows } = original();
  const metric = report.metrics[0];
  for (const row of rows.filter(r => r.metric === metric.name && !r.warmup)) row.durationNs = metric.thresholdNs;
  metric.samplesNs.fill(metric.thresholdNs); metric.p95Ns = metric.thresholdNs;
  assert.throws(() => auditSamples(report, rows));
  metric.strictlyBelowThreshold = false; report.thresholdsMet = false; report.status = 'thresholdExceeded';
  assert.equal(auditSamples(report, rows).passed, false);
});
test('artifact must be the exact optimized Cargo example with successful build evidence', () => {
  const root = '/synthetic/checkout';
  const artifact = { reason: 'compiler-artifact', manifest_path: `${root}/crates/orchestrator/Cargo.toml`, target: { name: 'mixed_project_performance', kind: ['example'], src_path: `${root}/crates/orchestrator/examples/mixed_project_performance.rs` }, profile: { opt_level: '3', debug_assertions: false }, executable: '/synthetic/target/release/examples/mixed_project_performance' };
  const log = a => `${JSON.stringify(a)}\n${JSON.stringify({ reason: 'build-finished', success: true })}\n`;
  assert.deepEqual(optimizedArtifact(log(artifact), root), artifact);
  for (const change of [a => { a.profile.opt_level = '0'; }, a => { a.profile.debug_assertions = true; }, a => { a.manifest_path = '/another/Cargo.toml'; }, a => { a.target.src_path = '/another/source.rs'; }, a => { a.executable = null; }]) {
    const value = structuredClone(artifact); change(value); assert.throws(() => optimizedArtifact(log(value), root));
  }
  assert.throws(() => optimizedArtifact(log(artifact) + log(artifact), root));
  assert.throws(() => optimizedArtifact(JSON.stringify(artifact), root));
});
test('runtime debug evidence cannot pass optimized identity and source checks', () => {
  const provenance = structuredClone(originalProvenance);
  const inputs = Object.entries(provenance.embeddedSelectedSourceSha256).map(([path, sha256]) => ({ path, sha256, kind: 'file' }));
  const host = { platform: 'darwin', architecture: 'arm64' };
  assert.throws(() => auditProvenance(provenance, { inputs }, provenance.executableSha256, host));
  // Synthetic controls of the validator only, not a rewritten evidence file.
  provenance.debugAssertions = false;
  auditProvenance(provenance, { inputs }, provenance.executableSha256, host);
  assert.throws(() => auditProvenance(provenance, { inputs }, provenance.executableSha256, { ...host, architecture: 'x64' }));
  assert.throws(() => auditProvenance(provenance, { inputs }, provenance.executableSha256, { ...host, platform: 'linux' }));
  assert.throws(() => auditProvenance(provenance, { inputs: inputs.slice(1) }, provenance.executableSha256, host));
  assert.throws(() => auditProvenance(provenance, { inputs }, 'a'.repeat(64), host));
  const old = provenance.embeddedSelectedSourceSha256['Cargo.lock'];
  delete provenance.embeddedSelectedSourceSha256['Cargo.lock'];
  provenance.embeddedSelectedSourceSha256['another-input'] = old;
  assert.throws(() => auditProvenance(provenance, { inputs: [...inputs, { path: 'another-input', kind: 'file', sha256: old }] }, provenance.executableSha256, host));
});
