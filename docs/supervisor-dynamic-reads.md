# Codex supervisor dynamic reads

This component connects the existing directed supervisor request to bounded,
authenticated reads on its original retained native owner. It adds no renderer
tool endpoint, execution grant, new model attempt or qualification producer.
Production eligibility still requires the exact existing qualification,
registration, account and spending checks. Synthetic tests are not eligibility
evidence.

## Pinned protocol

The dialect is pinned to the official `openai/codex` commit
`3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`, whose workspace version is `0.153.4`.
`crates/providers/tests/fixtures/codex-supervisor-reads-v1/provenance.json`
records the source URLs and hashes. `upstream-declarations.json` preserves the
exact declaration excerpts. These files were acquired statically; no runtime or
schema generator was invoked.

The pinned experimental `thread/start.dynamicTools` field accepts tagged
`function` definitions. The profile declares only:

| Wire function | Core read | Arguments |
| --- | --- | --- |
| `codeswitch_team_snapshot` | `team.snapshot` | Empty object |
| `codeswitch_evidence_read` | `evidence.read` | Exact positive `sequence` and lowercase 64-hex `updateId` |

The original session requires the genuine `item/started` dynamic item before
the exact `item/tool/call` server request. RPC request ID and item call ID stay
distinct. A reply is the pinned `contentItems: [{type: "inputText", text: ...}]`
and `success: true` result for that original RPC ID. Generic unsupported method
names and generic tool observations cannot substitute typed read events.

`SessionProfile::with_codex_supervisor_reads_v1` opts into the fixed definitions
and limits. It changes the exact serialized profile digest and enables the
experimental initialization capability. The absent option is omitted, preserving
legacy profile bytes and digests. It requires read-only Codex and a fresh thread;
resume and worker transport scope reject this mode. There is no automatic
fallback and no reuse of an old tool-free qualification for a changed profile.

## Original owner and durable delivery

`PreparedNativeSupervisorTurn::drive_once` is the production caller. It consumes
typed requests, calls its existing `LiveSupervisorReads`, prepares the response
on the original Codex session, persists `readPrepared` through its existing
immutable observation journal, then queues the original reply claim. The claim
is neither serializable nor reconstructible from history.

The held read owner authenticates the latest original team head and exact
sealed action context under its Store dispatch guard. Planning can read team
metadata; review can read only the original sealed evidence handles. Core
retrieval preserves source provenance, scope and redaction. Arguments cannot
choose a project, path, recipient, actor or query. Before/after read checks
discard a response if the observed authority changes.

The immutable reply intent records request/call/argument identity, exact frame
and response digests, byte count, profile digest and bounded source/read
observation. The original redacted payload is held by the reply frame; it is not
cloned into every journal record. A failed journal commit prevents queueing;
the existing original pending command handles an authentic lost ACK.

Requests may overlap. A bounded FIFO retains original request identities while
only one reply frame is active. An exact `InputWritten` receipt retires that
frame and permits the next request to be prepared. Per-call completion is an
independent fact: it can precede the receipt or arrive after other replies have
been written. A provider that defers all completion notifications until all
replies arrive therefore does not deadlock the FIFO. Final result acceptance
still requires every requested call to have exact input and matching completion.

Every reply chunk runs under the current `SupervisorAdmission` claimed guard,
including its exact qualification reference. The same original guard protects
read-owner revalidation, sticky Stop, binding/profile/frame validation and the
bounded write callback. An observe-only wait for late receipts also rechecks
that authority, Stop and the remaining original runtime budget. It never renews
a deadline or resubmits a reply.

The provider ledger distinguishes prepared, claimed and written replies. Queue
capacity and buffered observations are checked before claiming. Completion or
request resolution blocks future writes; already observed exact input receipts
can still become history. Stop, changed authority, protocol failure or uncertain
input retains the existing native owner and enters its existing fence/drain
path. EOF, tool completion and written bytes do not prove descendant quiescence.

## Bounds and result semantics

| Bound | Limit |
| --- | ---: |
| Dynamic calls per original action | 32 |
| Encoded tool arguments | 1 KiB |
| Serialized core read response | 64 KiB |
| Final escaped JSONL reply | 128 KiB |
| Aggregate reply wire bytes | 1 MiB |
| Original sealed evidence handles | 16 |
| Active reply frames | 1 |

The FIFO and per-call map share the fixed call bound. Result and escaped-wire
bounds are independent. Existing runtime, decoder, reducer-event and native
journal limits remain in place. These are delivery limits, not a monetary cost
cap or a statement that all context was delivered.

Read events consume the existing reducer budget but cannot set original context
Included/ProviderAccepted, produce agent output, mark a turn complete, approve a
plan or issue a decision. The existing genuine agent-message and successful-turn
requirements still apply, followed by the existing guarded proposal/decision
application path. Legacy worker callers explicitly reject the additive event.

## Verification status

Verified on 2026-09-17: 152 distinct selected Rust tests passed, including all
36 new cases, followed by strict all-target/all-feature Clippy for providers and
orchestrator and whole-workspace formatting checks. The 878 source/config/fixture
input hashes remained unchanged during each final-source run. Coverage includes
pinned/legacy bytes, duplicate-key and spoof rejection, overlapping requests,
exact original reply claims, escaped and aggregate limits, encrypted scoped read
owners, immutable intent faults/lost ACK, Stop/revocation/core replacement during
receipt waits, result-budget separation and actual pipes with temporary synthetic
provider/helper programs. Those programs use no provider installation,
credentials, model or network.

The component evidence preserves the initial test-feature compilation failure,
the duplicate-key parser failure and its correction, and two driver-only stops
for canonical test names and a missing fixture feature. The 16 provider passes
before the parser correction are historical; the final 152 come from corrected
source. The final documentation-only update is recorded separately from the
tested source hashes in `verification/supervisor-dynamic-reads-component-20260917.json`.

The encrypted wait fixture exercises the real read-owner checks under its
original Store guard; it does not manufacture the separately required qualified
`SupervisorAdmission`. The production caller supplies that guard. Fixture
transcripts are explicitly synthetic and do not qualify a runtime.

## Remaining work

This supplies reads within one explicitly directed action. It does not make a
runtime eligible, expand the original sealed evidence set mid-turn, create
missing dependency/check/question source producers, automatically deliver worker
instructions, implement Claude dynamic tools, or produce OS reconciliation.
Initial planning/live execution remain blocked whenever their existing genuine
qualification or original-owner prerequisites are unavailable.
