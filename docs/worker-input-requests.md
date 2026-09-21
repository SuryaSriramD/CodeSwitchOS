# Typed worker input-request observations

This component recognizes the pinned Codex App Server `item/tool/requestUserInput`
request from the original managed worker session. It records a bounded encrypted
observation, requests Stop through the existing managed-owner path, and routes the
observation through the ordinary team inbox pump into a supervisor review trigger.
It sends no answer and creates no resumable request or replacement owner.

## Actual producer and original identity

The source declaration is pinned to Codex 0.153.4, commit
`3d2ee51ca2d5db578f328aa75e20aa22c0197c9a`, in the fixture provenance. The parser
requires the exact method, original live thread/turn, original request ID, item ID,
and bounded typed question fields. Duplicate JSON keys (including escaped names),
duplicate question IDs, unsupported fields, a request after Stop and mismatched
correlation fail closed. The parser preserves the ordinary profile's existing
serialized bytes, digest, approval policy and launch configuration.

A `SessionInputRequest` has no public constructor or deserializer. The provider
module alone constructs it after observing the actual session request. The
managed dispatcher verifies the original `TurnBinding`, requests Stop, and stages
an immutable `nativeDispatchObserved` command/event with kind
`workerInputRequested`. Before-commit and lost-ack recovery retry the same pending
observation on the original owner. The event is historical evidence; loading it
cannot recover a transport, input permit, live request or execution capability.

`serverRequest/resolved` only records that native cleared the original request.
It is never called an answer or proof of delivery. A request can be used by the
provider for clarification or app/MCP side-effect approval; there is no trusted
field that makes it safe for the supervisor to answer as the User. Question and
option text remains untrusted worker-origin content, not a higher-priority
instruction.

## Explicit bounds and content availability

The receive-only frame limit is 32 KiB, with at most eight retained outstanding
request identities per session, one to three questions, unique bounded IDs, at
most eight options per question, 256-byte headers/labels, 2048-byte question text
and 1024-byte option descriptions. Existing session frame, request-count and JSON
recursion limits remain. These are the supported observation profile's explicit
bounds, not a claim that every upstream request is supported. An out-of-profile
request fails closed and the existing transport/managed Stop path remains.

The durable safe view is at most 6000 serialized bytes so the complete event fits
inside existing scoped evidence retrieval. It retains original identity and
ordered content only when the existing known-pattern secret screen leaves them
unchanged. If the full question set exceeds the safe-view budget, its content is
`unavailableSize`; if recognizable sensitive content is present, it is
`unavailableSensitive`. Questions/options are then absent as a whole, rather than
clipped into a misleading partial choice. Safe original identity and the request
and identity digests remain. Sensitive identities are withheld with their exact
digest retained. This screen is not general secret detection.

The safe view explicitly says `untrustedData: true`, `responseAvailable: false`
and `answerSent: false`. `isSecret` and `isBlocking` are observed fields, not grants
or instructions. The deprecated native timeout is recorded without changing or
renewing the original worker deadline. No question-wait loop is added: the original
Stop, terminal/drain, pending-ack and reconciliation behavior remains in force.

## Scoped routing and legacy history

The existing inbox service authenticates the exact native immutable command,
event, original execution binding and current team/assignment/generation before
accepting the safe request payload. The ordinary continuous pump creates
`workerInputRequestedObserved` in the supervisor's ordered trigger stream. The
author and parent supervisor may retrieve the full safe source event through the
existing bounded `evidence.read`/context preview path; unrelated workers receive
normalized activity. Sensitive or oversized details stay explicitly unavailable.
No new broad data access, inference, dispatch or spending permission is created.

New scan receipts carry an optional `inputCoverage: requestObservationV1` marker.
Old native/dependency/check-only receipts omit that field and retain their exact
coverage strings and historical acknowledgment bytes. New classification does not
rewrite old triggers. Previously unsupported requests did not retain typed
content, so their old records are not reinterpreted or reconstructed as questions.
No question backfill producer is claimed; the already existing bounded dependency
backfill is unchanged. Restarted ordinary scans deduplicate existing original
native observations and trigger membership.

## Verification scope and remaining work

Source-authored tests use the real pinned session parser, the original managed
worker dispatcher with an explicitly synthetic child/watchdog fixture, encrypted
Store receipts, the actual inbox pump and scoped evidence reads. Cases cover
correlation/spoof/duplicate/bounds, full safe content, sensitive and oversized
unavailability, original Stop and no answer bytes, before-commit/lost-ack retries,
reopened history and unchanged old scan acknowledgments. TypeScript mutations are
labelled structural validator fixtures, not native producer evidence.

Verification completed with 140 distinct Rust cases, 44 exact frontend cases,
strict providers/orchestrator Clippy across all targets/features, whole-copy
formatting and TypeScript checking. The Rust cases ran once each: 51 provider
cases passed in the first attempt and the remaining 89 passed in the second.
The initial test compilation failed because one child test helper was private;
its only correction was `pub(super)` visibility. Strict checking then identified
an unused test import and an equivalent needless test-path borrow. Their exact
style-only corrections and all original failure logs are retained in the component
report. No production behavior, assertion, deadline, policy or helper was changed
to make the checks pass, and no passing functional cases were repeated.

Every attempt verified the same 945-file recursive input key set and its own
frozen bytes before and after execution. The explicit arm64 synthetic-test helper
was freshly built once and retained at a separate immutable path for all managed
fixtures; its mutable build-output path is historical provenance only. This
verification proves the tested synthetic producer and service paths. It does not
prove live provider qualification, answering, resumed execution or cleanup.

The later [explicit User answer component](worker-input-answers.md) supplies an
original-live-request owner, explicit answer authority, exact typed response and
guarded original transport/write receipt handling for a separate opt-in profile.
Its synthetic component checks are complete; the full live-provider answered-question
journey still requires native qualification. A separately admitted next-turn
instruction continues to require genuine predecessor reconciliation. The current
supervisor review/decision path can record scoped pending instructions under its
existing gates; it cannot answer the waiting request, impersonate the User, clear
Stop, release the writer or infer quiescence from terminal output. Public runtime
qualification remains required and unavailable where it was unavailable before.

The separately verified original-project inventory of native observations was
composed into this copy before these checks, with a symmetric clean three-way
merge and exact byte equality. Question observations use that existing atomic
attribution path. This slice adds no blob, physical-resource inference, profile
mutation, account access, live provider launch or protected native experiment.
