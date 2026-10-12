# Durable review queue source increment — 12 October 2026

This increment adds disabled-by-default project settings, exact native-evidence queueing, original request deduplication, bounded queue pages and original cancellation. It does not activate automatic inference, acquire a reviewer runtime, consume spending authority, evaluate a proposal or promote learning. All returned queue records explicitly have `executionAvailable: false`.

## Identities and ownership

The centrally reserved schema-9 keys are `learning.review.settings.v1.<project>`, `learning.review.quota.v1.<project>`, `learning.review.catalog.v1.<project>.head`, `learning.review.catalog.v1.<project>.page.<16-digit-page>`, `learning.review.job.v1.<original>` and `learning.review.evidence.v1.<project>.<digest>`. A new project's registration initializes only disabled settings, an empty quota and an empty catalogue head, in the same guarded transaction as its genuine project creation. Existing projects with missing state remain unavailable pending authenticated migration. Selecting a project never resets review state.

A queue original is a native version-8 UUID (RFC variant), derived from SHA-256 of the fixed `CodeSwitchOS/automatic-review/evidence-request/v1\0` domain, the project UUID bytes and the full exact evidence-manifest digest. The full project and digest remain in the protected original record, and every lookup compares them. The raw UUID is the original global command ID. It is a known-original deduplication locator, not an authenticated SMT negative proof, a runtime grant or a restored dispatch permit. Missing public originals with retained fixed protected/private witnesses fail closed.

Current records authenticate their exact original P/Q/private footprint; companions authenticate the inventory-selected original parent. Reads require the actual held Store dispatch guard, exact project ownership and bounded source allocation. Missing legacy records are reported as unavailable rather than interpreted as empty queue/quota eligibility. Job creation atomically commits the original job, exact evidence dedup locator, catalogue head and one page of at most 64 IDs. Reading one page loads only the corresponding exact jobs. Original cancellation is separately committed and repeatable by its original command; repeated enqueue observes the existing cancelled/queued original and does not create another attempt.

## Actual producer and evidence

After retaining an actual native process terminal observation (leader exit, launch not started or spawn failure), the native producer attempts to queue that exact receipt under saved opt-in. Disabled state returns before any evidence lookup. Enabled queueing re-authenticates the original native evidence, records the original source digest, applies the existing known-pattern redactor and freezes the exact redacted input/digest and omissions. The original native process receipt is preserved if this secondary producer fails; a generic diagnostic contains no source bytes.

The current post-commit producer does not yet close a crash between the original process commit and queue creation. A later authenticated catch-up/outbox producer must cover that boundary and the remaining supported evidence families. No unavailable shell transcript is synthesized. Provider messages retain their claim provenance.

## Remaining execution and UI gates

Queued work has zero attempts and consumes no inference quota. The persistent quota shape records a clock high-water and at most three reservations; its inspection treats unknown submissions as retained and never uses a rolled-back clock to free them. Positive reservation/dispatch is still unavailable. A genuine restricted reviewer qualification, typed global request-claim domain, shared spending admission, app-wide retained owner, foreground-priority boundary, one-attempt/120-second execution, typed proposal publication and native IPC/UI must be completed before activation. No caller boolean or deserialized historical receipt can supply these missing capabilities. The existing manually authored proposal, explicit evaluation and explicit promotion paths remain the only active learning workflow.

Eight focused regressions cover fresh disabled behavior, actual source dedup and cancellation/restart, 65 jobs spanning pages, source/protected-original damage, ambiguous missing settings, clock rollback/unknown quota inspection, settings reply recovery without changing newer policy, and the actual native process producer under both opt-in states. Source formatted and diff checked; native compilation and test execution are delegated to the integration lead's frozen validation batch. These are source/test additions, not passed installed or provider qualification.

## Retained native metadata controls

The desktop now admits settings, queue history and queued-job cancellation as a
separate LearningReview native activity family. Admission captures the exact
runtime, service, Core, blob store and real application lease with a nonblocking
runtime check. The original thread and one-use release latch are retained before
work starts. A queued worker cannot adopt replacement sources. Runtime → reply
slot → Store → nonblocking activity validation precedes the fixed metadata
operation; the same Store guard remains held through native reply publication.
No guard crosses an IPC await. Independent Stop does not acquire those locks.

A returned thread is not a settled owner. Status joins only that original
finished handle. Retirement additionally requires the offered native publication
UUID and consumed result; poison, partial custody and unknown owners remain
retained. Repeating an acknowledgment when every live map lacks that original
is a no-op, not proof of historical completion or unused identity. Settings and
cancellation still recover their original protected command receipts separately.
This metadata-only retirement does not prove global application quiescence.

Eight native desktop regressions cover original handle and receipt recovery,
join/publication consumption, independent Stop under actual locks, a real
Store-blocked worker, runtime/service/Core/blob/lease replacement, deletion and
capture fences, altered requests, poisoned publication, observer contention and
partial missing-owner refusal. One orchestrator regression exercises the fixed
one-use held-Store metadata submission. Rustfmt and source review were performed;
these new native tests have not yet been compiled or run centrally. The review
scheduler, quota reservation at dispatch, typed reviewer request-claim domain,
qualified restricted execution and proposal publication remain pending. No
provider invocation or new schema is introduced by these controls.

## Queue UI and frontend verification

The Learning proposals panel includes opt-in settings, a bounded 64-job queue
page with a frozen upper watermark, exact redacted evidence and omission
previews, cancellation of unattempted queued jobs, and original metadata request
inspection/Stop/recovery. A component remount or project switch retains the
original request and its project; a foreign or premature response is rejected.
Writes are not automatically retried. Explicit recovery resubmits the same
metadata identity and same durable command, never an inference attempt. The UI
requires exact joined publication acknowledgment before starting another
metadata request and reports that review inference is unavailable. No API for
positive reviewer dispatch is exposed.

On the isolated learning checkout, the following focused validation passed on
2026-10-12:

- `vitest run src/learning-review.test.tsx --maxWorkers=1`: 9/9 passed, 34.20 s.
- Desktop `tsc --noEmit -p apps/desktop/tsconfig.json`: passed after adding the
  typed omission-array guard.
- `git diff --check`: passed.

These results qualify the source-level UI increment only. They do not close
native compilation, installed journeys, automatic reviewer qualification,
shared spending admission or the global reviewer request-domain activation gate.


### Typed global identity reader preparation

The global UUID tree now decodes a distinct reviewer leaf without changing the
ordinary `leaf` serialization or hash domain. A historical `reviewQueue` UUID
must equal the original job UUID. A `reviewAttempt` UUID must differ and binds
that job, project, full manifest digest, selected settings/lifecycle revisions
and policy digest. Neither type contains chat conversation or writer ownership.

Positive reviewer lookup authenticates the exact original protected P/Q/private
footprint, not a current mutable job head. Ordinary claim preparation encountering
a reviewer leaf refuses with an identity conflict. Missing activation or membership
is only `Unavailable` in the reviewer reader. The bounded reverse tree transcript
records reviewer leaves explicitly; the old ordinary-only domain census refuses
rather than omitting them. These adapters currently retain an explicit ordinary
activation blocker for the new domain.

This is a reader checkpoint, not format activation. `request_claim_archive=2`
continues to fail Store open/restore validation. No reviewer claim issuer, quota
reservation, inference or schema migration is enabled by this commit. Next work
must authenticate the bounded namespace census/backfill and atomically publish
the first typed root, format transition and durable activation fence, then reserve
the distinct attempt with the job, quota and global scheduler in one guarded
transaction. A saved queue receipt, census counter or missing locator cannot do so.

Six source regressions cover unchanged ordinary encoding, real protected original
joins for both domains, exact identity substitution, missing original/Q/private
records, read budget refusal, and dormant/format2 rejection. Rustfmt and diff checks
pass; these tests have not run in the specialist checkout (native compilation is
owned by the integration lead).


### Native namespace coverage producer

A retained `ReviewerNamespaceCensus` now performs actual bounded coverage, with
one dense protected original or one physical row per step. It authenticates the
entire Q chain, P and private write footprints, including reviewer companions,
then reverses physical commands, inventory commits/records, projections, events,
outbox, search rows and resource references. Native anchor/private controls use
their exact internal recipe; prefixes cannot exempt a record. Ordinary mutable
projections require their exact original companion proof. Unknown review families,
missing witnesses and orphan rows refuse instead of producing empty membership.

The owner is tied to the actual Store instance and connection change stamp.
Unrelated writes or a failed read interrupt it; progress and digests have no
constructor that can recreate a completed owner. This is read-only and not cold
resume or execution authority. FreshStore-anchored histories can complete only
after all scans; LegacyUnproven baselines remain unavailable until their routing
membership adapter is implemented. The next importer must use every authenticated
historical write, including missing current heads, rather than surviving heads.

Six source regressions cover successful read-only coverage, changed/replaced
stores, reverse-surface damage, missing original/private evidence, unknown reviewer
families and forged private projections. Source review found no coverage blocker;
rustfmt/diff checks pass. Native tests remain unrun in this specialist checkout.

## Historical reviewer identity cutover and live queue writes

This source increment consumes the retained completed namespace census in bounded steps. It reads each exact protected original at the captured cut, including a retained queue birth whose mutable head is absent, and imports queue/attempt occupancy into the same global UUID tree. An original with missing or corrupt P/Q/private evidence is unavailable. A surviving orphan inventory row remains a census blocker. Historical imports return metadata only; they never produce a fresh inference claim.

The first typed leaf, its new authenticated root/event, the application-owned `learning.review.namespace.v1` control and request-claim format 2 update share one transaction. Partial imports are readable as partial history but block new ordinary negative/Fresh observations and complete domain/range census. Restart requires a new dense/reverse namespace census before continuing the original identity import. A version bit, saved cursor or completed-looking JSON is not an activation owner. Empty coverage without a first actual historical typed identity leaves format 1 intact. Legacy-unproven baseline routing remains unavailable pending its authenticated adapter.

The format-2 opening path authenticates the protected control and root. The supported-format mask is now `(1 << 1) | (1 << 2)`; root/header disagreement and downgrade refuse. Existing ordinary leaf serialization and hashes, and ordinary-only domain census commitment bytes, remain unchanged. Parent-owned keyed backup and release compatibility readers must be integrated with this source; backup/restore does not recreate the native census owner or any execution capability.

The actual queue producer now uses a fixed native Store publisher. After cutover a job birth, catalogue/dedup companions, protected original and global typed queue leaf publish atomically under the held Store gate. A private exact-fingerprint/root permit fences generic job writes and the reserved namespace control; it is storage transaction custody, not reviewer runtime qualification. Cancellation authenticates the exact current job and original queue leaf and cannot create an attempt. This closes the post-cutover unindexed enqueue gap. Per-project quota reservation, the distinct fresh ReviewAttempt publisher, scheduler and genuinely qualified restricted reviewer dispatch are still separate remaining implementation.

Eight new storage regression sources cover first/partial cutover, missing current head, cold partial recovery, protected-control damage/header downgrade, fixed queue birth/replay/cancellation and generic bypass, empty cut, rollback after domain apply before root persistence, and unchanged ordinary leaf encoding with cross-domain collision refusal. They have not been executed in this checkout; root owns the shared native validation batch. Rustfmt and `git diff --check` pass.

Scheduler bootstrap followup: the same completed native namespace census now records whether any protected scheduler write exists, independent of surviving heads. The first eligible cutover creates one application-owned empty scheduler companion and binds its exact origin in the protected namespace control. Subsequent control reads authenticate that exact companion's original P/Q/private recipe. Prior unbound scheduler evidence, including a missing current head with retained original, refuses initialization. The optional control field preserves earlier control bytes when absent. One additional regression source covers exact companion birth and both retained/missing-head refusal; native execution remains deferred to the root batch. This only establishes scheduler metadata origin; it does not reserve provider quota or dispatch.

### Atomic reviewer reservation (source increment)

The native storage reservation now authenticates the completed reviewer namespace,
current root, original queue/job, enabled settings, current Core/admission,
project quota and original global scheduler. One native random attempt UUID is
checked against the same global tree and exact retained command witnesses. The
transaction updates the job, project quota, global slot and shared admission
companion together with the typed attempt leaf/root. A cold or lost-response
lookup returns the original history only; it cannot reconstruct FreshReviewerClaim.
The optional job attempt field is omitted from earlier job bytes.

The clock comes from native SystemTime. Backward movement refuses reservation.
Three reservations in a rolling day are the limit; unknown submissions are never
recycled by elapsed time. An occupied global slot blocks another reviewer. A
storage reservation is bookkeeping, not restricted runtime qualification or an
outbound permit. The actual admission producer and genuine restricted runtime
remain separate gates; this increment adds no provider dispatch endpoint.

Focused source regressions cover atomic success/original replay after reopen,
competing jobs, stale or disabled settings/Core, missing scheduler, altered
admission bytes, transactional root-write failure, and rollback/unknown quota.
They are not reported as passed until the integration lead runs native tests.

### Shared admission producer and capacity

A distinct native LearningReview selection/role now reaches the atomic storage
reservation through current opt-in, project/Core/lifecycle, exact retained source,
account/runtime generation, subscription billing, finite shared budgets and signed
runtime policy checks. It requires a nonmissing genuine qualification reference,
full readiness and no enabled execution surfaces. This binary still lacks the
restricted runtime producer/transport qualification; the method refuses absent or
synthetic qualification and creates no inference endpoint. Its job history freezes
the actual admission selection/profile/policy/source binding. The 120-second
limit is retained in that binding; process deadline enforcement belongs to the
still-unqualified runtime execution increment.

The admission snapshot carries an optional aggregate by project/provider/original
account fingerprint. Empty aggregates preserve old serialized bytes. All existing
ordinary/helper/evaluation/worker capacity checks include these active and lifetime
counts. Account replacement cannot reattribute old charges, arithmetic overflow
refuses, and no automatic decrement/recycling method is provided. The original
attempt and quota remain in their separately authenticated records. Shared
inference census refuses active reviewer ownership instead of reporting idle.

All seven existing admission/profile publication paths now write explicit
inventory: shared primary/command/profile-index/Core companions are application
owned; inference events and supervisor-trigger companions carry their actual
project. Exact original legacy reads authenticate retained P/Q/private footprints
before returning history; retries do not retrofit inventory or issue permits.
Positive current admission reads authenticate both primary and reviewer-companion
origins. The pre-existing first-admission empty default is not a proof of legacy
namespace absence; reviewer reservation requires a positive current original.

Native regression additions cover actual disabled/unqualified producer refusal
with zero attempt/quota writes, ordinary admission/claim ownership, legacy original
readback after a new inventoried head, current/original corruption and lost public
locators, shared-account reconnect/replacement counting, overflow, omitted empty
serialization, and explicit census refusal. Native execution remains assigned to
the integration lead; this source increment does not claim those tests passed.

### Automatic metadata result observation

Normal queue reads, preference changes and queued-review cancellation now observe
their original native request for up to 10 seconds and 40 status reads, then
automatically acknowledge only a validated joined publication. Results remain
retained after acknowledgment. Stop is independent of a pending status reply; a
late original reply can still publish its exact result. Missing status, timeout,
malformed replies and failed acknowledgment keep explicit original recovery
controls. No automatic submission retry or inference request was added.

Validation: the focused UI suite passed 14 tests after local dependency-link
repair. The first run had nine passing owner/API tests and three render failures
(`useSyncExternalStore` saw a null dispatcher). Its stack showed the isolated
checkout's React with the root checkout's React DOM via the preexisting
`@testing-library` link. Only ignored local links were repaired to the matching
already-installed packages; no product assertion or deadline changed. The rerun
includes pending-to-joined acknowledgment, Stop during status observation, lost
submission reply without resubmission, delayed status beyond the observation
budget, unavailable original status, project switches and retained pagination.

### Explicit admission initialization

Admission reads no longer synthesize a revision-zero empty policy when the
current projection is absent. The actual startup worker, after native Core
startup and before service/resource publication, retains one initialization UUID
and advances storage's sealed exact-namespace census. Only completed protected
original and reverse physical coverage can publish the fixed application-owned
empty revision-one admission record and bootstrap companion. The record contains
no policy, profile, allowance, acknowledgment or attempt. A failed or lost reply
can recover only that exact authenticated original plus its matching current
positive head. Missing or corrupt history cannot trigger a replacement default.

Startup reports unavailable admission separately from readable workspace
history; renderer state cannot initialize or approve anything. Current startup
fixtures use the real census/publisher before producing unrelated historical
records. Native tests were added for incomplete coverage, Core/write drift,
missing heads, original readback, one-use finish, stopped startup and a lost
successful reply. They have not run in this checkout; native execution belongs
to the integration lead. The additive startup-status parser passed its 14-test
suite and full desktop TypeScript check passed.

This increment depends on the storage specialist's namespace producer. Its
FreshStore-anchored coverage supports exact previously unused namespaces;
LegacyUnproven baselines remain unavailable. A separate protected-latest read
contract is still required to reject an older valid admission head when a newer
public locator was deleted but its protected original survives. Authentication
of one original alone does not close that rollback boundary.
