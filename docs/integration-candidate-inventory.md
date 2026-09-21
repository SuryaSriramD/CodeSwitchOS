# Candidate publication ownership and expected bytes

Fresh integration candidates now record the expected encrypted merge object before
publishing it to the BlobStore. The retained candidate owner computes its original
bounded merge, saves a separate expected-publication record, writes the exact blob,
and commits the existing candidate record and project index. Each SQL transaction
includes its original-project inventory metadata. A stage is saved data, not a
published candidate or an execution owner.

## Original proof and publication

The existing candidate request, final record, command ID, events, index and receipt
serialization remain unchanged. Fresh writes retain the original core, current
project/selected plan, approved assignments, capture and artifact guards. The new
adapter additionally authenticates the current project's immutable source, the
original production-selection receipt/event, and the plan's original history.
Neither a current-shaped JSON projection nor a project ID alone proves ownership.

The expected-publication record contains the complete original candidate record,
including its exact request, input proofs, merge digest and `frozen_record` BlobRef.
Its separate key/command namespace does not enter published candidate discovery.
The stage's projection, command and event each retain that actual BlobRef. Only
an exact retained result with current original authority can finish the stage.
The same original Stop token remains sticky; a retry does not decode or merge again.

Blob writes/readback occur outside the Store dispatch gate. Before final commit,
the original owner rechecks current authority, authenticates the exact saved stage,
and reads the current authenticated project index under the same gate. The final
transaction attributes candidate projection/command/event plus the index companion
and index event atomically. The first three retain the exact frozen-record BlobRef;
the index records contain no invented resource references. An ordinary complete
publication therefore adds eight SQL records with six direct blob-reference edges.

Both stage and final writes use the existing metadata/resource limits. Candidate
records remain bounded to 32 KiB, expected-stage metadata to 32 KiB plus 128 bytes,
and frozen merge bytes to 16 MiB. This adds no Store schema, new storage bound,
filesystem authority or provider execution.

## Historical acknowledgment and inspection

The old exact final-receipt lookup still precedes fresh Stop, source and stage
checks, retaining its existing registered-core and authenticated-index checks.
It can acknowledge an already published original after Stop or later stage damage.
Exact legacy acknowledgments create neither a stage nor retroactive inventory.
A fresh successor has its own new attribution; old unknown ownership stays unknown.

`publication_inspection` is an exact-request, data-only reader. It authenticates
stage/history and the final index, checks the referenced encrypted object, and
rechecks SQL facts. It reports `intact`, `missing` or `unverifiable` bytes separately
from an optional published receipt. These reads are explicitly non-atomic. A missing
stage returns no staged-publication result, including for a legacy publication.
Malformed or rolled-back SQL evidence fails visibly. No inspection reconstructs an
owner, resumes publication, renews eligibility or authorizes Apply/check execution.
A fresh core may inspect an interrupted stage but cannot use it to recreate the
original prepared result.

## Sharing and ownership limits

Two distinct candidate IDs with exactly the same authenticated inputs can retain
one encrypted frozen object with twelve distinct reference edges. Project navigation
does not transfer those records or references to the selected project. Independent
project producers with equal file content do not generally produce equal frozen
bytes: merge records also bind capture digests, source roots and physical identities.
The component tests therefore use genuine same-project blob deduplication and two
real project inventories for separation. They do not fabricate a second project's
candidate to claim cross-project sharing. Generic cross-project resource sharing is
a separate Store-level contract.

The referenced bytes are the actual frozen merge metadata, not paths inferred to
be managed resources. Original checkout paths gain no deletion ownership. These
mappings do not prove complete project inventory, settled work, effect execution,
descendant quiescence or permission to erase anything. Legacy orphan blobs and a
complete physical-resource inventory remain separate work.

## Verification and limits

Eighteen passing encrypted service cases cover clean/conflict publication, exact
SQL rows and BlobRefs, stage-before-put, stage/final lost acknowledgment, Stop and
restart history, missing/corrupt blobs, actual inconsistent project originals,
selection-proof corruption views, real stale-guard refusal, stage mismatch,
identical-content candidate IDs, project navigation and competing distinct index
publications. Legacy tests restore the actual pre-candidate encrypted Store and
use the old commit shape; they do not produce a fresh mapping by assumption.

Negative-only test hooks replace the observed selection evidence or append a stale
guard after genuine preflight immediately before the actual inventoried commit.
They do not remove real guards or create positive authority. The stale-guard case
asserts unchanged SQL inventory and exact encrypted directory bytes before retry.
This is transaction refusal, not an injected failure after SQL rows were staged.
The authentic older-index test substitutes only an earlier observed head while
preserving later actual immutable commands/events; it is not a physical SQL rollback.

The passing regressions also retain existing candidate/inspection cases and the
shared project-authentication tests with authentic old active/catalog heads and
later immutable receipts. Current selection production has one immutable revision;
its negative receipt views are explicitly synthetic corruptions, not an invented
valid multi-revision selection lifecycle. Synthetic workspace backends are used;
no provider, GUI, credential service or native qualification runs.

Verification passed 56 distinct cases: 18 inventory cases, 24 existing candidate
cases, 10 inspection cases and four project-authentication regressions. The first
inventory run passed 17 cases and exposed a test expectation that incorrectly
looked for project A's blob in project B's resource list. Its focused retry then
exposed a second test expectation: a wrong-project read with an existing original
candidate event correctly returns an authentication error, rather than no record.
Both original failures are retained. The two test-only corrections preserve all
ownership and denial assertions; no production behavior changed. The corrected
case and 38 remaining regressions passed in the final continuation.

Strict orchestrator Clippy with all targets/features and whole-copy formatting
passed on the final Rust bytes. Every step retained its complete 941-file input
snapshot and original process/log evidence. The final documentation update records
these results only. See the [component report](verification/integration-candidate-inventory-component-20260918.json)
for exact named outcomes, source phases, original failures and review limits.
