# Retained dependency worker sessions

This component keeps an original dependent workspace session and a returned native
worker owner alive after execution is fenced. It supplies the retention boundary
needed for later reconciliation. It does not release a writer, observe descendant
quiescence, refresh a repository, admit another turn or change qualification.

## Actual caller and lifetime

The desktop `WorkerDispatch` uses a worker-specific queued callback. Ordinary
workspace owners pass no dependency-session control and continue through the
existing one-shot confirmation/approval driver. Legacy ordinary callbacks on a
dependent workspace also retain their one-shot behavior and original session
Stop token; only the explicit worker callback opts into the new retention loop. The dependency preparation owner
instead enters `scoped_dependency_session` inside its original
`with_dependency_owner` callback. Only that stack can create the opaque session
control, backed by a nonexecution borrow from the original completed consumption
owner. The real mount, app-lock duplicate, repository handles and immutable input
remain held throughout the callback.

The dependency worker uses `drive_worker_turn_retained`. It runs the same review,
User confirmation, admission and approval protocol, then hands back the original
prepared or submitted native owner on the same stack. The handback preserves the
exact review/confirmation request, original frame/transport, submission ambiguity
and uncommitted observation/context state. A before-commit failure and a lost ACK
cannot create a second frame, claim or process. There is no constructor from
history and no Clone/Deserialize or execution operation on the handback.

The ordinary public drive wrappers retain their one-shot drop behavior. The
shared submission/confirmation logic preserves existing receipt serialization
and command identity. No old job/input pointer, event or receipt is rewritten.

## Fencing, Stop and evidence

The dependency session has separate one-way controls for the session's User Stop
and its sole native attempt. Dependency invalidation already fences actual native
writes through existing admission guards. After the driver returns, the original
attempt is permanently fenced; its control cannot rearm the handback. Workspace
Stop cancels both controls and the original physical-operation token. A legacy
canceled owner remains recovery-only. No second callback is accepted.

The workspace publishes existing `ReconciliationRequired` with `live:true` while
resources remain held. Pending native acknowledgments are visible through the
existing pending/uncertainty display, with preparation retry disabled. Model
status no longer remains Running during inert retention. Registry publication
errors do not skip the retention wait. Direct Stop and status need no Runtime or
Store lock; history cannot drive the session.

After handback, settlement is observations-only: cancel/poll the same transport,
retain bounded private observations, and never retry SQL or queue input. The
three-second absolute settlement boundary starts at the original native fence
when one exists and cannot be reset by repeated polling/Stop. Existing runner
runtime/heartbeat/cleanup limits remain unchanged. Each retained observation buffer holds at most 512 events and reserves room
for the transport's full 256-event batch before polling. Partial batches can be
followed by later terminal batches. When room for a full batch is unavailable,
`settlement_available` becomes false and polling stops with all received facts
retained; terminal coverage may remain unknown. A received
terminal is separately reported as such; it never sets quiescence or execution
availability. All writer reservations remain held.

After bounded settlement the original resources remain inert until the session
receives Stop/shutdown. The callback then drops them using existing native cleanup
behavior. Drop and process exit provide no release, final-receipt or quiescence
guarantee. There is no physical cleanup/reopen or recovery from metadata.

## Exact scope boundary and remaining work

Native handback begins with the actual Ready owner returned by the existing
preparation API. Pre-Ready initialization failure still uses the existing native
preparation Drop path; only the original workspace/fence remains retained as
recovery-only. This component does not claim full initial-spawn/setup retention.
Unexpected callback panic is caught inside the workspace session so its original
physical owner remains held, but an unhandled callback-owned native resource may
already have unwound; no terminal proof is invented.

A genuine production stop/quiescence and action-effect reconciler, a narrow
old-writer observation/release fence, exact B checkpoint capture, A1/B/A2 merge,
new input generation and separately confirmed fresh execution remain open. The
retention borrow exposes neither a raw FD nor filesystem operations and cannot
bypass the existing stale-input execution check.

## Verification

The isolated component passed 134 distinct named Rust tests and nine compile-fail
examples, including all sixteen new test functions and both new lifetime examples.
Strict orchestrator and desktop Clippy covered all targets/features; whole-copy
formatting passed. All 392 recorded Rust, fixture, SQL, build/config and literal
include inputs remained unchanged within each executed attempt.

The initial compile failure is preserved: a fixture-only assignment needed a cfg
block, and two sibling-module tests needed existing public observations instead
of private fields. The next run passed all tests and docs; strict Clippy then
required a lexical scope in one new test instead of explicit drop of a borrow-only
token. That exact Stop-retention test passed again on final bytes, followed by
strict Clippy and formatting. A shortened final driver also had a preserved
pre-subprocess default-step error; its corrected driver completed normally.
This verification paragraph was updated after checks; all final Rust bytes retain
their executed hashes.

Coverage includes synthetic-runner retained completion, confirmation expiry,
before-commit/lost-ACK handback without SQL/input replay; borrowed-driver
completion/error/panic lifetime; actual synthetic mounted-owner retention after
invalidation/Stop; and desktop pending/status/Stop/app-lock scheduling. Affected
pre-Ready refusal and ordinary one-shot regressions passed. Fixtures used temporary
encrypted stores, synthetic mount/provider children and the existing private
runner. No installed provider, account, APFS, Keychain or user-project operation
was invoked. These component checks do not replace assembled-main verification
or establish a production quiescence proof.
