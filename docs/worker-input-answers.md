# Explicit User answers on original worker requests

This component connects a genuine Codex `item/tool/requestUserInput` event to an
explicit User answer on the same live worker turn. It preserves the default
stop-only profile. The separate, fixed `codex_worker_input_answers_v1` profile
changes the serialized profile digest and requires the original admission to
match that profile. It does not create qualification evidence or change runtime,
account, spending, permission, workspace or writer policy.

## Original owner and immutable intent

The provider parser retains the original typed request and the original session
owner identity. Only a fresh opted-in session can inspect that request and mint
its sealed response token. The managed dispatcher keeps that token and the actual
transport on its original scoped thread. It never reconstructs either from a
stored observation. A bounded monotonic deadline is minted once, before request
persistence, from the original runner time, profile/acknowledgment expiry and any
shorter native auto-resolution timeout. It is never renewed by polling or retry.

The safe request is recorded as an immutable `workerInputAwaitingUser` native
observation, then in the encrypted input ledger with original admission and
native command/event provenance. Each explicit answer binds the original
request, complete ordered question identities, dispatch, current input-ledger
revision, original User command and exact canonical answer digest. The original
answer command is authenticated again when a later claim/queue projection is
read. A copied later projection cannot substitute for missing or mismatched
original User intent.

A durable claim precedes queueing. One original frame and typed provider claim
remain retained across definite backpressure. The current original admission,
request, Stop state, deadline, exact frame, answer digest and runner binding are
checked at every write boundary under the actual dispatch guard. Uncertain
persistence stops the owner; it does not leave an intent available for a later
unobserved send. Stop's ledger invalidation remains an explicit pending
persistence obligation until its exact acknowledgment is recovered. An authentic
process-terminal observation also latches that obligation, including an unexpected
exit with no native resolution, completion message or User Stop.

Only an exact full `InputWritten` transport receipt records a written reply.
Native `serverRequest/resolved` is a separate fact and does not prove writing,
acceptance, successful execution, completed checks or descendant quiescence.
An authentic late write receipt can update historical facts after Stop. It does
not restore permission to send another byte, release a writer or renew a budget.

## Supported content and desktop caller

The supported domain is one to three complete questions, at most eight retained
requests, and one to eight distinct answers per question. Each answer is at most
2048 UTF-8 bytes, contains no NUL and is not whitespace-only. The complete encoded
answer map is at most 8192 bytes. Fixed-choice answers must match original labels;
free text requires the original `isOther` setting or an absence of options.
Secret questions, duplicate option labels, known-pattern sensitive content and
incomplete/oversized safe views remain non-answerable. They follow the existing
`workerInputRequested` observation and Stop path with an empty answer ledger;
scoped observation history continues to explain content unavailability.

The native desktop registry exposes bounded inert status and retains exact User
commands on the original owner's queue. It has independent status and Stop
lanes. Input submission uses the input turn's ledger revision; general Stop uses
the independent worker-turn revision. Neither is a tool-approval revision.
There are at most sixteen retained turns, eight answer request rows per turn,
sixteen answer receipts per turn and an 8 MiB total serialized status bound.

Exact answer-history lookup runs before registry lookup. After an abandoned
await, completed owner or restart, repeating the exact original command can
recover its historical receipt without creating a frame or resending bytes.
A missing live registry entry does not invent a durable rejection or absence.
Request IDs preserve numeric identities as tagged decimal strings, including
values outside JavaScript's safe integer range. A dedicated camelCase view
binding leaves legacy provider binding serialization and digests unchanged.

Question and option content is untrusted worker-origin data. A supervisor receives
the same scoped observation/review trigger, with no ability to answer as the
User. Existing trigger coverage and exact historical acknowledgments stay
unchanged; trigger creation itself provides no answer or resume capability.

## Evidence and remaining dependencies

[Combined verification](verification/worker-input-answers-component-20260918.json)
passed 162 distinct Rust cases and 83 frontend cases, strict affected Rust checks,
workspace formatting and TypeScript. Original failed attempts and corrections
remain in the record. The exact verified source is integrated; the assembled
debug bundle now includes this component.
Encrypted-service tests exercise original admission/native/answer proofs and
project ownership. Managed-owner tests use only the existing synthetic helper;
these tests do not qualify a native provider or establish process quiescence.

Production use still requires existing authenticated native runtime qualification,
current account/profile registration, admission and spending consent, and the
original retained worker owner. No protected native experiment, permission-policy
change, provider launch, replacement owner or caller-asserted quiescence is part
of this component.
