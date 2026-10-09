import test from 'node:test';
import assert from 'node:assert/strict';
import { campaignPlan, validateCampaignSummary, validateOriginalPlan, originalFixturePath, validateTrialReceipt } from './crash-campaign.mjs';

const seed = 20261009;
function summary(domain) {
  const points = domain === 'claims' ? ['transaction_opened', 'event_staged', 'events_staged', 'projection_staged', 'before_commit', 'committed', 'ack_sent'] : ['intent', 'manifest', 'partial', 'last-chunk', 'authenticated', 'committed', 'ack_sent'];
  return { schemaVersion: 1, seed, trials: 7, passed: 7, coverage: Object.fromEntries(points.map(p => [p, 1])), results: points.map((point, trial) => {
    const id = `12345678-1234-4234-8234-${String(trial).padStart(12, '0')}`;
    const recoverable = trial >= 3;
    return { trial, point, ...(domain === 'claims' ? { originalRequest: id, priorClaims: 2, historicalRetries: 2 + Number(trial >= 5), recoveredOriginalEventCount: 1 } : { request: id, recoverable, coldReopens: 3, originalEvents: Number(recoverable), originalSha256: 'a'.repeat(64), recoveredReceiptSha256: recoverable ? 'b'.repeat(64) : null }), committedBeforeRecovery: trial >= 5, exitSignal: 9, receivedAcks: Number(point === 'ack_sent') };
  }) };
}
test('fixed campaign selection retains exact single-test and non-default counts', () => {
  const plan = campaignPlan(seed, 512);
  assert.equal(plan.length, 2);
  for (const entry of plan) {
    assert.ok(entry.command.includes('--exact'));
    assert.ok(entry.command.includes('--ignored'));
    assert.ok(entry.command.includes('--test-threads=1'));
    assert.equal(entry.trials, 512);
  }
  for (const [s, n] of [[-1, 7], [NaN, 7], [seed, 6], [seed, 1025], [seed, 7.2]]) assert.throws(() => campaignPlan(s, n));
});
test('copied native plans must name the exact original child, seed, bounds and capture schedule', () => {
  for (const name of ['claims', 'capture']) {
    const points = summary(name).results.map(r => r.point);
    const plan = { schemaVersion: 1, seed, trials: 7, points, childTest: name === 'claims' ? 'request_claims::tests::campaign::request_claim_crash_child' : 'crash_campaign::capture_crash_campaign_child', childBoundaryTimeoutSeconds: name === 'claims' ? 10 : 30, ...(name === 'capture' ? { schedule: points } : {}) };
    validateOriginalPlan(name, plan, seed, 7);
    for (const change of [p => { p.seed++; }, p => { p.childTest = 'another_test'; }, p => { p.childBoundaryTimeoutSeconds++; }, p => { p.points = p.points.slice(1); }]) {
      const value = structuredClone(plan); change(value); assert.throws(() => validateOriginalPlan(name, value, seed, 7));
    }
    if (name === 'capture') assert.throws(() => validateOriginalPlan(name, { ...plan, schedule: [] }, seed, 7));
  }
});
test('test-harness-prefixed evidence discovery never accepts absent or duplicate originals', () => {
  const path = '/var/folders/example/T/codeswitch-request-claims-20261009-a';
  const line = `test request_claims::tests::campaign::seeded_request_claim_crash_campaign ... Request-claim crash evidence: ${path}\n`;
  assert.equal(originalFixturePath('claims', line), path);
  assert.throws(() => originalFixturePath('claims', line + line));
  assert.throws(() => originalFixturePath('capture', line));
});
test('receipt coverage rejects inflated totals, wrong seeds, duplicate identities and missing boundaries', () => {
  for (const domain of ['claims', 'capture']) {
    assert.equal(validateCampaignSummary(domain, summary(domain), seed, 7).distinctRequests, 7);
    for (const change of [
      s => { s.passed = 1000; },
      s => { s.seed++; },
      s => { s.results[1][domain === 'claims' ? 'originalRequest' : 'request'] = s.results[0][domain === 'claims' ? 'originalRequest' : 'request']; },
      s => { s.results[0].point = 'unobserved'; },
      s => { s.coverage[s.results[0].point] = 2; },
      s => { s.results.pop(); },
      s => { s.results[0].exitSignal = 15; },
      s => { s.results[6].receivedAcks = 0; },
    ]) { const value = summary(domain); change(value); assert.throws(() => validateCampaignSummary(domain, value, seed, 7)); }
  }
});
test('cold recovery cannot be inferred from a process exit or repeated claimed totals', () => {
  for (const [domain, mutate] of [
    ['claims', s => { s.results[0].historicalRetries = 0; }],
    ['claims', s => { s.results[0].recoveredOriginalEventCount = 2; }],
    ['capture', s => { s.results[3].coldReopens = 0; }],
    ['capture', s => { s.results[3].recoveredReceiptSha256 = null; }],
    ['capture', s => { s.results[0].recoverable = true; }],
    ['capture', s => { s.results[6].committedBeforeRecovery = false; }],
  ]) { const value = summary(domain); mutate(value); assert.throws(() => validateCampaignSummary(domain, value, seed, 7)); }
});

test('native struct receipts match summary maps regardless of JSON object key order', () => {
  for (const domain of ['claims', 'capture']) {
    for (const original of summary(domain).results) {
      const sorted = Object.fromEntries(Object.entries(original).sort(([a], [b]) => a.localeCompare(b)));
      assert.notEqual(JSON.stringify(original), JSON.stringify(sorted));
      validateTrialReceipt(JSON.parse(JSON.stringify(original)), JSON.parse(JSON.stringify(sorted)));
    }
  }
});
test('receipt equality still rejects changed values, types, missing fields and unreported fields', () => {
  for (const domain of ['claims', 'capture']) {
    const original = summary(domain).results[0];
    for (const change of [
      v => { v.exitSignal = 15; },
      v => { v.exitSignal = '9'; },
      v => { delete v.exitSignal; },
      v => { v.unreported = true; },
      v => { v.receivedAcks = 1; },
      v => { v[domain === 'claims' ? 'originalRequest' : 'request'] = 'another'; },
    ]) {
      const altered = structuredClone(original); change(altered);
      assert.throws(() => validateTrialReceipt(altered, original));
      assert.throws(() => validateTrialReceipt(original, altered));
    }
  }
});
