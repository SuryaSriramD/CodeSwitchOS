# Integration-check authentication timing baseline

This follow-on adds opt-in `cfg(test)` diagnostics around the existing two-check
fixture. The instrumentation-only baseline and bounded history-reuse comparison have
passed their frozen verification plans.
The original selection component's first `Interrupted` result remains unexplained;
a later diagnostic-only pass did not establish its cause or fix stability.

`CODESWITCH_INTEGRATION_AUTH_TIMING=1` enables a thread-local collector in this
one fixture after workspace preparation and before check admission. All other
fixtures leave it disabled. It records monotonic elapsed nanoseconds for original
workspace binding, current definitions, selected-list validation, complete batch
ledger reads, execution snapshot checks, total current checks, actual runner poll,
total owner poll and gate acquisition during polling. Inter-poll gaps measure
from the previous observed poll return to the next entry, including ordinary
fixture scheduling; they are not direct measurements of helper heartbeat delivery.

The collector retains ten fixed phase aggregates, four authentication call
counters, fixed gate/current-result counters and at most 64 completed intervals.
Extra intervals increment a saturating dropped-sample count; aggregate counts,
totals and maxima continue. Intervals have their actual start offsets and current
pass ordinal, and are emitted in completion order. Nested intervals overlap and
must not be summed as independent work. Call counts identify selection original
receipt reads, selection candidate-source authentication, selected current check
resolution and the owner's separate current check resolution. They do not count
all lower-level SQL or artifact reads.

Gate results and current error categories describe the poll path only. No raw
error text, payload or authority is cached by the collector. It performs no file
IO, sleeping or callbacks inside a Store gate. The normal original owner, Stop,
policy, deadlines, result handling and `ExitZero` assertion are preserved.

The optional `CODESWITCH_INTEGRATION_SELECTION_WIRE` prefix creates an exclusive
`.auth-timing.json` after the fixture returns an actual record. The envelope
includes the bounded timing report and original record/authenticated receipt once.
On a panic in the existing drive loop, it exports the timing and actual retained
progress after stack unwinding, then resumes the original panic. Such an output
is labelled `fixturePanicked` and is not a terminal or quiescence claim. Existing
`.case-diagnostic.json` output is unchanged.

## Helper provenance and verification

The instrumentation-only driver cleaned the host dependency packages and explicit
arm64 helper target, built a fresh helper from source identical to the historical
selection run's runner/providers inputs, and retained an exclusive separate
executable copy for baseline and later comparison. The report records its actual
new hash. The old
shared target executable with hash `655cc73f…` has been replaced by a later build;
its historical report is preserved, but those original binary bytes are not
claimed to be retained.

The completed baseline plan ran only
`selected_full_list_survives_first_command_result_without_claiming_complete_validation`
with its original helper policy and assertions. There is no timing success
threshold or automatic retry. The reuse source passed separate source review and its frozen comparison/regression
plan under the exclusive verification lease. No runtime policy, qualification, provider, account or GUI work is involved.

## Observed baseline and bounded reuse

The instrumentation-only baseline passed its exact one case. Its three poll-path
current-authority checks took approximately 1.15–1.18 seconds; observed gaps between
polls were approximately 1.15 and 1.18 seconds, above the unchanged 1000ms heartbeat
contract. Gate waits were below 0.5ms. The actual result remained `ProcessExited`,
exit zero, with current inputs, an unchanged tree and Stop false. These are one
run's measurements, not a reproduced interruption or an established cause for the
original failure. The baseline retained helper SHA256 is
`1966c9771b469c9f3def3c1a0d3e3a76a0e15b924232af9a04cdf2df37a2c756`.

The verified source keeps private authenticated selection history and its
already-authenticated candidate together. Each `current_batch` creates a local
pass borrowing its caller's original held Store gate. It compares the full exact
binding, candidate digest, ordered pins and definitions against that authenticated
value, then performs all existing current project/selected-plan/team/dependency/
catalog checks. Only inert projection guards leave the pass. No value is saved in
an owner, pending mutation or cross-poll cache. Every later gate reauthenticates.

Selected owners resolve the current definitions once through that fresh pass;
legacy owners keep their independent current-definition loop. The historical
ledger entry still independently reads and authenticates original history.
Workspace proof and full ledger traversal are unchanged. Current-head absence
still contributes the revision-zero guard, and exact historical acknowledgments
remain before fresh eligibility. No public DTO, stored bytes, digest tuple, owner,
Stop, deadline, heartbeat or qualification contract changes.

Four additional passing cases compare the exact pre-reuse guard composition and
real encrypted service histories, assert reduced selection-module call counts,
reject changed candidate/binding/order/subsets, reject later head/plan changes,
and fence the same original owner when the catalog is disabled after reservation.
The comparison used the exact separate retained helper above. Timing
instrumentation and the original two-check assertions remain the same; no speed
threshold or stability-fix claim is introduced.

## Verified comparison and limits

The final source passed 50 exact cases: the original two-check comparison, 23
other selection cases (including four reuse cases), and 26 existing check cases.
Strict orchestrator Clippy with all targets/features and whole-copy formatting
also passed. Both the baseline and comparison retained all 902 input hashes,
and the same external helper inode/bytes remained unchanged. The baseline adds
one earlier test execution; there are 50 distinct cases and 51 passing executions.

In this pair, selected-validation call counts changed from 2 original/3 source/2
definition reads to 1/1/2. The full current pass still separately authenticates
historical batch history. The three measured poll current checks changed from
approximately 1.15–1.18 seconds to 1.063, 0.979 and 0.985 seconds. The comparison's
observed inter-poll gaps were 1.066 and 0.982 seconds; one remains above the
unchanged 1000ms heartbeat contract. These are single-run measurements with
nested/partly bounded interval collection, not a performance distribution or a
claim of reliable heartbeat delivery.

Both actual owners returned exit zero with current inputs, unchanged trees,
Stop false and one result for the full two-check selection. Both retained
reconciliation-required writer leases; no complete-list validation, release,
quiescence, final consent or qualification was produced. The earlier selection
component's Interrupted failure remains preserved and unexplained. This change
reduces repeated authentication within a gate; it does not establish or claim
to fix that original failure.
