# Original worker context reads

An explicitly opted-in Codex worker can request `team.snapshot` and
`evidence.read` on its original admitted connection. This is a component-verified source
implementation. The profile remains unavailable for
production use until its existing native qualification, account, spending,
workspace and dependency requirements are satisfied. A synthetic fixture does
not satisfy those requirements.

## Original owner and current scope

`ManagedWorkerAdmission::submit_once_with_worker_reads` consumes the original
fresh dispatch permit through the existing managed submission. Its live reader
retains the authentic startup team seal, original recipient, admitted profile,
core generation and managed worker identity. There is no constructor from a
persisted dispatch, snapshot, UUID or earlier reply.

A fresh snapshot samples the newest at most 16 routed recipient positions and
reports its as-of bounds, omitted earlier positions, ingestion lag and coverage.
The reader honors original `UserExcluded` evidence. An opaque cursor pages
backward under its original captured bound; a new cursor-free request samples the
latest routed head. Evidence details require a previously written snapshot and
one of its exact handles. The reader reauthenticates the original source and
current scope, retaining the existing author/parent detail restrictions.

These are read-only observations containing untrusted worker-origin data.
Declared tasks and observed activity do not prove completion. Sampling and
writing a reply do not alter the startup context seal, recipient
Included/Accepted/Acknowledged prefixes, artifact consumption or required pins.
New peer activity does not invalidate an already prepared as-of response;
revoked authority or changed required dependency bindings prevents delivery.

## Retained delivery

The managed controller records bounded typed Started and Requested facts, then
retains one exact response capsule and original protocol frame. Its durable
`workerReadPrepared` observation includes the original call/RPC identity,
response-wrapper digest, exact wire digest, admitted profile and authenticated
source evidence. That immutable observation must authenticate before the
original frame is claimed and queued. The distinct queued observation must also
authenticate before every physical chunk write under the actual managed dispatch
guard.

The native command, event and record commit use the existing original-project
inventory producer. A persistence error requests real Stop and retains the
original pending observation and response resources. A lost acknowledgment
replays only the exact immutable commit; it never resamples or resends the reply.
No reply body is added to the peer inbox routing allowlist.

Only the exact full-frame `InputWritten` receipt, followed by its durable native
observation, activates the reader's snapshot handles and cursor. It retires the
active frame and lets the next original FIFO request prepare. The native tool's
Completed and Resolved notifications remain independent facts; completion is
not required to send the next already requested reply. Completed or resolved
queued calls forbid new bytes while retaining their original late receipt. A
never-queued resolved call cannot acquire a reply.

Each call retains one original monotonic deadline capped by remaining runner,
profile and inference-acknowledgment lifetime and by 60 seconds. Busy, polling,
persistence retries and other calls do not renew it. Every unfinished call is
checked even while the first reply is awaiting its receipt. Read, User answer
and approval preparation share the same bounded control lane. Priority advances
to the lane after an actual successful reply queue acquisition and stays fixed
through Busy/no-selection ticks; all lanes validate before the one physical write.

Stop, revocation, persistence uncertainty and an authentic terminal observation
latch the read controller closed. The original owner retains its durable Stop
obligation until its exact acknowledgment. Already observed late writes can be
recorded as history after Stop; they grant no renewed read or execution authority.
No result here proves provider acceptance, comprehension, descendant quiescence,
workspace reconciliation or writer release.

## Bounds and compatibility

The opt-in profile is digest-bound and separate from supervisor reads. It can
compose with the explicit worker-input-answer profile. An absent worker-read
profile preserves legacy serialized bytes and the existing preparation order.
The fixed protocol allows 32 calls, 1 KiB arguments, 64 KiB result JSON, a 128 KiB
encoded frame and a 1 MiB aggregate reply budget per turn. The reader also caps
aggregate result JSON at 1 MiB; wire escaping can reach the transport budget first. The reader retains at most
16 written snapshots and 256 evidence handles. The transport queues one original
control frame and preserves its exact write ranges and one-shot claim.

## Verification scope

The controller unit tests use genuine typed session events to exercise FIFO,
completion/resolution ordering, duplicate identity and retained deadlines. Its
immutable-proof tests use encrypted storage and inert synthetic records; they
create no owner or delivery authority. [Component verification](verification/worker-context-reads-component-20260918.json)
passed 120 distinct Rust cases: 38 provider, 8 managed reader, 3 reader units,
12 controller units, 3 connected owners, 5 existing managed owners, 15 original
answer owners, 29 transport cases and 7 approval owners. Strict provider,
orchestrator and desktop checks across all targets/features passed, followed by
workspace formatting. Native phases retained 503 unchanged inputs each.

The connected fixture proves actual same-child snapshot/detail delivery after
later peer publication, retained older cursor bounds and a fresh newer head,
with one StartTurn and unchanged startup delivery. Stop and before/lost-ACK
preparation failures produce no new replies or released writer. Queue tests
cover completion/receipt independence and fairness across occupied ticks.

Original compiler/test corrections, the fairness source finding, eight omitted
existing transport names and the final formatting-only module reorder are
preserved. The final 21 integrated paths match tested production bytes; no
functional result is counted twice. The helper and encrypted stores are real,
but the child, mount and native-profile evidence are synthetic. No live provider,
GUI journey, new qualification gate or production writer release is established.
The [current debug bundle](verification/worker-context-team-main-build-20260918.json) includes this component. Packaging adds no real-provider qualification; that journey remains pending.
